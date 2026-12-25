//! The terminals of a machine, as the smelt-mux there runs them.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use smelt_pty::Terminal;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::time::sleep;

use super::{Events, Item, Kind, Later, New, News, Size, Source, State};
use crate::machine::Machine;
use crate::report::Line;
use crate::terminal::{Answer, Ask, Record};

/// How long to wait before asking a machine again that did not answer.
const RETRY: Duration = Duration::from_secs(5);

/// How long to wait before replacing a warm shell that ended while it waited, so
/// one that cannot run is not started over and over.
const REPLACE: Duration = Duration::from_secs(10);

/// The name of one that has no other.
const SHELL: &str = "shell";

pub struct Terminals {
    machine: Machine,
    helpers: Helpers,
}

impl Source for Terminals {
    fn name(&self) -> &'static str {
        "terminal"
    }

    fn kind(&self) -> Kind {
        Kind::Terminal
    }

    fn unnamed(&self) -> &'static str {
        SHELL
    }

    fn watch(&self, tell: Box<dyn Fn(News) + Send + Sync>) -> Later<'_, ()> {
        Box::pin(async move {
            loop {
                let error = self.follow(&tell).await;
                self.helpers.dismiss();
                tell(News::Lost(error));
                sleep(RETRY).await;
            }
        })
    }

    fn show(&self, id: &str, events: Events) -> Result<Terminal, String> {
        let (here, there) = tokio::io::duplex(64 * 1024);
        let (helpers, ask) = (self.helpers.clone(), Ask::Attach(id.to_owned()));
        tokio::spawn(async move {
            // Without an answer the terminal here is lost, and tried again.
            let Ok((_, stream)) = helpers.ask(&ask).await else {
                return;
            };
            let (mut said, mut typed) = tokio::io::split(stream);
            let (mut input, mut output) = tokio::io::split(there);
            // Once one side is gone, the pipes close, which ends the helper.
            tokio::select! {
                _ = tokio::io::copy(&mut said, &mut output) => {}
                _ = tokio::io::copy(&mut input, &mut typed) => {}
            }
        });
        Ok(Terminal::attach(here, events))
    }

    fn prepare(&self, size: Size, cwd: Option<&str>, _: Events) {
        if let Some(cwd) = cwd {
            self.helpers.warm_up(cwd, size);
        }
    }

    fn start(
        &self,
        _key: Option<String>,
        cwd: &str,
        size: Option<Size>,
        events: Events,
    ) -> Later<'_, Result<New, String>> {
        let ask = Ask::Start(cwd.into(), size);
        Box::pin(async move {
            let (id, stream) = self.helpers.ask(&ask).await?;
            let terminal = Some(Terminal::attach(stream, events));
            Ok(New { id, terminal })
        })
    }

    /// Its program is gone, but there is a shell in the same directory.
    fn revive(&self, _id: &str, cwd: &str) -> Later<'_, Result<String, String>> {
        let ask = Ask::Start(cwd.into(), None);
        Box::pin(async move { Ok(self.helpers.ask(&ask).await?.0) })
    }

    fn stop(&self, id: &str, _now: bool) -> Later<'_, Result<(), String>> {
        let id = id.to_owned();
        Box::pin(async move { self.machine.ask(&["terminal", "stop", &id]).await.map(drop) })
    }
}

impl Terminals {
    pub fn new(machine: Machine) -> Self {
        let helpers = Helpers {
            machine: machine.clone(),
            spare: Arc::default(),
            warm: Arc::default(),
        };
        Self { machine, helpers }
    }

    /// Tells what the machine reports until it stops, and returns why it did.
    async fn follow(&self, tell: &(dyn Fn(News) + Send + Sync)) -> String {
        let mut command = match self.machine.command(&["watch"]) {
            Ok(command) => command,
            Err(error) => return error,
        };
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => return error.to_string(),
        };
        let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            // A login shell may print something first.
            match serde_json::from_str(&line) {
                Ok(Line::Report(report)) => {
                    self.helpers.prepare();
                    tell(News::Machine(report.load, report.home, report.builds));
                    let terminals = report.terminals.into_iter();
                    tell(News::Items(terminals.map(item).collect()));
                }
                Ok(Line::Past(samples)) => tell(News::Past(samples)),
                Ok(Line::Open(place)) => tell(News::Open(place)),
                Err(_) => {}
            }
        }
        last_line(child.stderr.take()).await
    }
}

/// The processes on the machine that each talk to one terminal. One more waits
/// there for the next, so that one opens without a new connection. Another has a
/// new shell ready.
#[derive(Clone)]
struct Helpers {
    machine: Machine,
    spare: Arc<Mutex<Option<Helper>>>,
    warm: Arc<Mutex<Option<Warm>>>,
}

/// One with a shell that has loaded the config of the user in `cwd`.
struct Warm {
    cwd: PathBuf,
    since: Instant,
    helper: Helper,
}

struct Helper {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Helpers {
    fn spare(&self) -> MutexGuard<'_, Option<Helper>> {
        self.spare.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets one wait, unless one does.
    fn prepare(&self) {
        let mut spare = self.spare();
        if !spare.as_mut().is_some_and(Helper::runs) {
            *spare = Helper::spawn(&self.machine, &[]).ok();
        }
    }

    fn warm(&self) -> MutexGuard<'_, Option<Warm>> {
        self.warm.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has a shell ready in `cwd`, and in no other directory.
    fn warm_up(&self, cwd: &str, (columns, rows): Size) {
        let mut warm = self.warm();
        let is_ready = |warm: &mut Warm| {
            let is_recent = warm.since.elapsed() < REPLACE;
            warm.cwd == Path::new(cwd) && (is_recent || warm.helper.runs())
        };
        if warm.as_mut().is_some_and(is_ready) {
            return;
        }
        let (columns, rows) = (columns.to_string(), rows.to_string());
        let shell = ["--shell", cwd, "--size", &columns, &rows];
        let helper = Helper::spawn(&self.machine, &shell);
        *warm = helper.ok().map(|helper| Warm {
            cwd: cwd.into(),
            since: Instant::now(),
            helper,
        });
    }

    fn dismiss(&self) {
        *self.spare() = None;
        *self.warm() = None;
    }

    /// The best one for `ask` that waits.
    fn take(&self, ask: &Ask) -> Option<Helper> {
        let warm = match ask {
            Ask::Start(cwd, _) => self.warm().take_if(|warm| warm.cwd == *cwd),
            Ask::Attach(_) => None,
        };
        let warm = warm.map(|warm| warm.helper);
        let ready = warm.and_then(|mut helper| helper.runs().then_some(helper));
        ready.or_else(|| self.spare().take_if(Helper::runs))
    }

    /// The ID of the terminal, and the stream it talks over.
    async fn ask(
        &self,
        ask: &Ask,
    ) -> Result<(String, impl AsyncRead + AsyncWrite + Unpin + Send + use<>), String> {
        let mut helper = match self.take(ask) {
            Some(helper) => helper,
            None => Helper::spawn(&self.machine, &[])?,
        };
        let id = helper.ask(ask).await?;
        self.prepare();
        let Helper {
            mut child,
            input,
            output,
        } = helper;
        // The runtime reaps it once the terminal closes the pipes.
        tokio::spawn(async move { child.wait().await });
        Ok((id, tokio::io::join(output, input)))
    }
}

impl Helper {
    fn spawn(machine: &Machine, options: &[&str]) -> Result<Self, String> {
        let mut command = machine.command(&[&["terminal", "attach"], options].concat())?;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            input: child.stdin.take().expect("piped"),
            output: BufReader::new(child.stdout.take().expect("piped")),
            child,
        })
    }

    fn runs(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    async fn ask(&mut self, ask: &Ask) -> Answer {
        let mut line = serde_json::to_string(ask).map_err(|error| error.to_string())?;
        line.push('\n');
        // If it is gone, it says below why.
        let _ = self.input.write_all(line.as_bytes()).await;
        loop {
            line.clear();
            match self.output.read_line(&mut line).await {
                Ok(0) | Err(_) => return Err(self.last_words().await),
                Ok(_) => {}
            }
            // A login shell may print something first.
            if let Ok(answer) = serde_json::from_str(&line) {
                return answer;
            }
        }
    }

    async fn last_words(&mut self) -> String {
        last_line(self.child.stderr.take()).await
    }
}

/// Why a program ended, as it says itself.
async fn last_line(errors: Option<ChildStderr>) -> String {
    let mut printed = String::new();
    if let Some(errors) = errors {
        let _ = errors.take(4096).read_to_string(&mut printed).await;
    }
    match printed.trim().lines().last() {
        Some(reason) => reason.trim_start_matches("Error: ").to_owned(),
        None => "the connection ended".into(),
    }
}

fn item(record: Record) -> Item {
    let line = record.command.join(" ");
    let name = [record.name.unwrap_or_default(), record.program, line]
        .into_iter()
        .find(|name| !name.is_empty());
    Item {
        id: record.id,
        name: name.unwrap_or_else(|| SHELL.into()),
        project: record.project,
        cwd: record.cwd,
        branch: String::new(),
        worktree: String::new(),
        state: record.exit.map_or(State::Idle, State::Ended),
        since_ms: record.created_at_ms,
        created_at_ms: record.created_at_ms,
        finished_at_ms: None,
        watched: false,
        background: false,
        stays: !record.command.is_empty(),
    }
}
