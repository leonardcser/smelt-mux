//! Terminals that outlive whoever shows them. Each has a process of its own
//! that runs its program, and that anyone can attach to over a socket.
//!
//! A terminal has three files in a private directory: its record, a lock that
//! its process holds for as long as it lives, and the socket.

mod ansi;
mod foreground;
mod holder;
mod reads;

use std::fs::{self, File, TryLockError};
use std::hash::{BuildHasher, RandomState};
use std::io::{ErrorKind, Read as _, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Error, Result, bail};
use serde::{Deserialize, Serialize};
use smelt_pty::{Exit, remote};
use smelt_worktree::ProjectSnapshot;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::time::{sleep, timeout};

use crate::{installed, places};

pub use holder::run;
pub use reads::{Read, accept, share};

/// How long a terminal may take to start, or to answer.
const READY: Duration = Duration::from_secs(5);
/// How long one may take to end. Its program gets two seconds of it.
const END: Duration = Duration::from_secs(5);

/// Columns and rows.
pub type Size = (u16, u16);

/// What a terminal is, for everyone who lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub pid: u32,
    /// The directory it started in.
    pub cwd: String,
    /// The project of that directory, named like smelt does.
    pub project: String,
    /// Where the foreground process is now, when the OS can tell.
    #[serde(default)]
    pub foreground_cwd: Option<String>,
    /// Its name, if it was given one.
    pub name: Option<String>,
    /// The title its program set.
    #[serde(default)]
    pub title: String,
    /// The program and its arguments, or nothing for a shell.
    pub command: Vec<String>,
    /// The program in front, which whoever lists the terminals finds out.
    #[serde(default)]
    pub program: String,
    /// Its process, which they find out too.
    #[serde(default)]
    pub process: Option<u32>,
    pub created_at_ms: u64,
    /// How its program ended. A shell takes its terminal with it.
    #[serde(default)]
    pub exit: Option<Status>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Code(i32),
    Signal(i32),
    Failed(String),
    Lost,
}

impl From<Exit> for Status {
    fn from(exit: Exit) -> Self {
        match exit {
            Exit::Code(code) => Self::Code(code),
            Exit::Signal(signal) => Self::Signal(signal),
            Exit::Failed(error) => Self::Failed(error),
            Exit::Lost => Self::Lost,
        }
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code(code) => write!(f, "exit code {code}"),
            Self::Signal(signal) => write!(f, "signal {signal}"),
            Self::Failed(error) => f.write_str(error),
            Self::Lost => f.write_str("lost"),
        }
    }
}

/// What to run in a new terminal.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct Start {
    /// Directory to run in. Defaults to this one.
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
    /// Name to list it by.
    #[arg(long)]
    pub name: Option<String>,
    /// Its columns and rows until someone shows it.
    #[arg(long, num_args = 2, value_names = ["COLUMNS", "ROWS"], value_parser = clap::value_parser!(u16).range(1..))]
    pub size: Option<Vec<u16>>,
    /// Program to run instead of a shell. A single argument is a command line
    /// for the shell.
    #[arg(last = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

impl Start {
    pub fn shell(cwd: PathBuf, size: Option<Size>) -> Self {
        Self {
            cwd: Some(cwd),
            size: size.map(|(columns, rows)| vec![columns, rows]),
            ..Self::default()
        }
    }
}

/// What a program wants that shows a terminal. It asks in one line of JSON, gets
/// an [`Answer`] in another, and then the terminal talks.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// A new shell in this directory, with this many columns and rows.
    Start(PathBuf, Option<Size>),
    /// The one with this ID.
    Attach(String),
}

/// The ID of the terminal, or why there is none.
pub type Answer = Result<String, String>;

/// The files of one terminal.
struct Files {
    record: PathBuf,
    lock: PathBuf,
    socket: PathBuf,
    /// What its process prints, while it starts.
    log: PathBuf,
}

impl Files {
    fn of(id: &str) -> Result<Self> {
        Ok(Self::within(&directory()?, id))
    }

    fn within(directory: &Path, id: &str) -> Self {
        let file = |kind| directory.join(format!("{id}.{kind}"));
        Self {
            record: file("json"),
            lock: file("lock"),
            socket: file("sock"),
            log: file("log"),
        }
    }

    /// The record, if the terminal still lives. What a dead one left goes.
    fn read(&self) -> Result<Option<Record>> {
        let lock = match File::open(&self.lock) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            lock => lock?,
        };
        match lock.try_lock_shared() {
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error.into()),
            Ok(()) => {
                self.remove();
                return Ok(None);
            }
        }
        match fs::read(&self.record) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            record => serde_json::from_slice(&record?)
                .map(Some)
                .with_context(|| format!("cannot read terminal record {}", self.record.display())),
        }
    }

    /// Replaces the record at once, so nobody reads half of it.
    fn write(&self, record: &Record) -> Result<()> {
        let staged = self.record.with_extension("new");
        fs::write(&staged, serde_json::to_vec(record)?)?;
        Ok(fs::rename(staged, &self.record)?)
    }

    fn remove(&self) {
        for file in [&self.record, &self.socket, &self.log, &self.lock] {
            let _ = fs::remove_file(file);
        }
    }
}

/// Where smelt-mux keeps what it has to remember.
pub fn state_dir() -> Result<PathBuf> {
    own_dir("XDG_STATE_HOME", ".local/state")
}

/// Where smelt-mux keeps what it can get again.
pub fn cache_dir() -> Result<PathBuf> {
    own_dir("XDG_CACHE_HOME", ".cache")
}

/// The directory of smelt-mux in the one that `variable` names, or else in
/// `usual` in the home directory.
fn own_dir(variable: &str, usual: &str) -> Result<PathBuf> {
    let directory = std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|directory| directory.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(usual)))
        .context("no home directory")?;
    private(directory.join("smelt-mux"))
}

fn directory() -> Result<PathBuf> {
    private(state_dir()?.join("terminals"))
}

/// Whoever reaches a socket types as the user, so only the user may.
pub fn private(path: PathBuf) -> Result<PathBuf> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    Ok(path)
}

/// Starts a terminal and returns its ID once it can be attached to.
pub async fn start(start: Start) -> Result<String> {
    Fresh::new(&start)?.keep(None).await
}

/// A terminal that nobody knows of yet. It ends if it is dropped, and also if
/// this process does.
struct Fresh {
    id: String,
    files: Files,
    process: Child,
}

impl Fresh {
    fn new(start: &Start) -> Result<Self> {
        let id = format!("{:08x}", RandomState::new().hash_one(0) as u32);
        let files = Files::of(&id)?;
        let directory = places::directory(start.cwd.as_deref().unwrap_or(Path::new(".")))?;
        let mut command = Command::new(installed::path().map_err(Error::msg)?);
        command.args(["terminal", "run", &id]);
        if let Some(name) = &start.name {
            command.arg(format!("--name={name}"));
        }
        if let Some(size) = &start.size {
            command.arg("--size");
            command.args(size.iter().map(u16::to_string));
        }
        command.arg("--").args(&start.command);
        command
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(File::create(&files.log)?);
        smelt_control::detach(&mut command);
        let process = command.spawn()?;
        Ok(Self { id, files, process })
    }

    /// Lets it run on by itself, in `size` if it is to change. Returns its ID
    /// once it can be attached to.
    async fn keep(mut self, size: Option<Size>) -> Result<String> {
        let mut line = serde_json::to_vec(&size)?;
        line.push(b'\n');
        // If it is gone, its log says below why.
        let mut input = self.process.stdin.take().expect("piped");
        let _ = input.write_all(&line);
        let files = &self.files;
        let deadline = Instant::now() + READY;
        // It has its lock by then. Before, it would look like a dead one.
        while !files.record.exists() {
            let ended = self.process.try_wait()?.is_some();
            if ended || Instant::now() > deadline {
                let _ = self.process.kill();
                let printed = fs::read_to_string(&files.log).unwrap_or_default();
                files.remove();
                match printed.trim() {
                    "" => bail!("the terminal did not start"),
                    printed => bail!("{}", printed.trim_start_matches("Error: ")),
                }
            }
            sleep(Duration::from_millis(5)).await;
        }
        let _ = fs::remove_file(&files.log);
        Ok(self.id)
    }
}

/// A shell that has loaded the config of the user before anyone asks for it.
struct Warm {
    terminal: Fresh,
    place: Place,
}

/// What a prompt may tell of a directory. A shell that started when it was
/// another is not like a new one.
#[derive(PartialEq, Eq)]
struct Place {
    /// Another one may have the same path later.
    directory: (u64, u64),
    path: PathBuf,
    branch: String,
}

impl Place {
    fn of(path: &Path) -> Result<Self> {
        let path = places::directory(path)?;
        let metadata = path.metadata()?;
        let project = ProjectSnapshot::discover(&path, None).context;
        Ok(Self {
            directory: (metadata.dev(), metadata.ino()),
            path,
            branch: project.branch,
        })
    }
}

impl Warm {
    fn new(shell: Start) -> Result<Self> {
        let place = Place::of(shell.cwd.as_deref().unwrap_or(Path::new(".")))?;
        let terminal = Fresh::new(&shell)?;
        Ok(Self { terminal, place })
    }

    /// Its ID, if it is as good as a new one in `cwd`.
    async fn take(self, cwd: &Path, size: Option<Size>) -> Option<String> {
        if Place::of(cwd).ok()? != self.place {
            return None;
        }
        self.terminal.keep(size).await.ok()
    }
}

/// The terminals of this machine, oldest first.
pub fn list() -> Result<Vec<Record>> {
    let mut records = Vec::new();
    let directory = directory()?;
    for entry in fs::read_dir(&directory)? {
        let name = entry?.file_name();
        let Some(id) = Path::new(&name)
            .extension()
            .filter(|kind| *kind == "json")
            .and_then(|_| Path::new(&name).file_stem()?.to_str())
        else {
            continue;
        };
        if let Some(mut record) = Files::within(&directory, id).read()? {
            if let Some((process, name)) = foreground::program(record.pid) {
                (record.process, record.program) = (Some(process), name);
                record.foreground_cwd = foreground::cwd(process);
            }
            records.push(record);
        }
    }
    records.sort_by(|a, b| (a.created_at_ms, &a.id).cmp(&(b.created_at_ms, &b.id)));
    Ok(records)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn find(id: &str) -> Result<(Files, Record)> {
    if valid_id(id) {
        let files = Files::of(id)?;
        if let Some(record) = files.read()? {
            return Ok((files, record));
        }
    }
    bail!("no terminal {id}")
}

/// Ends the program of a terminal, and the terminal with it.
pub async fn stop(id: &str) -> Result<()> {
    let (files, record) = find(id)?;
    // SAFETY: only sends a signal. The process holds its lock, so the ID is its.
    if unsafe { libc::kill(record.pid as libc::pid_t, libc::SIGTERM) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let ended = async {
        while files.read()?.is_some() {
            sleep(Duration::from_millis(10)).await;
        }
        anyhow::Ok(())
    };
    timeout(END, ended).await.context("it does not end")?
}

async fn open(id: &str) -> Result<UnixStream> {
    let (files, _) = find(id)?;
    Ok(UnixStream::connect(files.socket).await?)
}

/// Does what the first line of standard input [asks](Ask) for, and then passes
/// on what the terminal says. Until that line comes it only waits, with a shell
/// at hand if it is told where one is likely to be asked for.
pub async fn attach(shell: Option<Start>) -> Result<()> {
    // Without one, a new shell starts when it is asked for.
    let warm = shell.and_then(|shell| Warm::new(shell).ok());
    let mut input = BufReader::new(tokio::io::stdin());
    let mut line = String::new();
    if input.read_line(&mut line).await? == 0 {
        return Ok(());
    }
    let ask = serde_json::from_str(&line)?;
    let opened = async {
        let id = match ask {
            Ask::Attach(id) => id,
            Ask::Start(cwd, size) => {
                let ready = match warm {
                    Some(warm) => warm.take(&cwd, size).await,
                    None => None,
                };
                match ready {
                    Some(id) => id,
                    None => start(Start::shell(cwd, size)).await?,
                }
            }
        };
        let stream = open(&id).await?;
        anyhow::Ok((id, stream))
    };
    let (answer, stream) = match opened.await {
        Ok((id, stream)) => (Answer::Ok(id), Some(stream)),
        Err(error) => (Answer::Err(format!("{error:#}")), None),
    };
    let mut output = tokio::io::stdout();
    let mut answer = serde_json::to_vec(&answer)?;
    answer.push(b'\n');
    output.write_all(&answer).await?;
    output.flush().await?;
    if let Some(mut stream) = stream {
        let mut stdio = tokio::io::join(input, output);
        tokio::io::copy_bidirectional(&mut stdio, &mut stream).await?;
    }
    Ok(())
}

pub async fn focus(id: String) -> Result<()> {
    find(&id)?;
    crate::open::focus(id).await
}

async fn text(id: &str, screen: bool, ansi: bool) -> Result<String> {
    let mut snapshot = timeout(READY, remote::snapshot(open(id).await?))
        .await
        .context("the terminal does not answer")??;
    if screen {
        snapshot.lines.drain(..snapshot.screen);
    }
    if ansi {
        Ok(ansi::text(&snapshot))
    } else {
        Ok(snapshot.text().trim_end().to_owned())
    }
}

pub async fn send(id: &str) -> Result<()> {
    const LIMIT: u64 = 1024 * 1024;
    let (files, record) = find(id)?;
    if let Some(exit) = record.exit {
        bail!("the program has ended: {exit}");
    }
    let mut bytes = Vec::new();
    std::io::stdin().take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        bail!("input exceeds 1 MiB");
    }
    let stream = UnixStream::connect(files.socket).await?;
    timeout(READY, remote::send(stream, &bytes))
        .await
        .context("timed out; input may have been delivered")?
        .context("input not confirmed")
}

pub async fn wait(id: &str, follow: bool) -> Result<i32> {
    let stream = open(id).await?;
    let exit = if follow {
        remote::follow(stream, tokio::io::stdout()).await?
    } else {
        remote::wait(stream).await?
    };
    match exit {
        Exit::Code(code) => Ok(code),
        Exit::Signal(signal) => Ok(128 + signal),
        Exit::Failed(error) => bail!("{error}"),
        Exit::Lost => bail!("lost connection to terminal {id}"),
    }
}
