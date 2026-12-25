//! The terminals of a machine, as the smelt-mux there runs them.

use std::process::Stdio;
use std::time::Duration;

use smelt_pty::Terminal;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::time::sleep;

use super::{Events, Item, Kind, Later, News, Source, State};
use crate::machine::Machine;
use crate::report::Line;
use crate::terminal::Record;

/// How long to wait before asking a machine again that did not answer.
const RETRY: Duration = Duration::from_secs(5);

pub struct Terminals(pub Machine);

impl Source for Terminals {
    fn name(&self) -> &'static str {
        "terminal"
    }

    fn kind(&self) -> Kind {
        Kind::Terminal
    }

    fn watch(&self, tell: Box<dyn Fn(News) + Send + Sync>) -> Later<'_, ()> {
        Box::pin(async move {
            loop {
                let error = self.follow(&tell).await;
                tell(News::Lost(error));
                sleep(RETRY).await;
            }
        })
    }

    fn show(&self, id: &str, events: Events) -> Result<Terminal, String> {
        let mut command = self.0.command(&["terminal", "connect", id])?;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| error.to_string())?;
        let input = child.stdin.take().expect("piped");
        let output = child.stdout.take().expect("piped");
        // The runtime reaps it once the terminal closes the pipes.
        tokio::spawn(async move { child.wait().await });
        Ok(Terminal::attach(tokio::io::join(output, input), events))
    }

    fn start(&self, cwd: &str) -> Later<'_, Result<String, String>> {
        let cwd = format!("--cwd={cwd}");
        Box::pin(async move {
            let printed = self.0.ask(&["terminal", "start", &cwd]).await?;
            // A login shell may print something first.
            let id = printed.trim().lines().last();
            id.map(str::to_owned).ok_or_else(|| "it has no ID".into())
        })
    }

    /// Its program is gone, but there is a shell in the same directory.
    fn revive(&self, _id: &str, cwd: &str) -> Later<'_, Result<String, String>> {
        self.start(cwd)
    }

    fn stop(&self, id: &str, _now: bool) -> Later<'_, Result<(), String>> {
        let id = id.to_owned();
        Box::pin(async move { self.0.ask(&["terminal", "stop", &id]).await.map(drop) })
    }
}

impl Terminals {
    /// Tells what the machine reports until it stops, and returns why it did.
    async fn follow(&self, tell: &(dyn Fn(News) + Send + Sync)) -> String {
        let mut command = match self.0.command(&["watch"]) {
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
                    tell(News::Machine(report.load, report.home));
                    let terminals = report.terminals.into_iter();
                    tell(News::Items(terminals.map(item).collect()));
                }
                Ok(Line::Past(samples)) => tell(News::Past(samples)),
                Ok(Line::Open(place)) => tell(News::Open(place)),
                Err(_) => {}
            }
        }
        let mut printed = String::new();
        let errors = child.stderr.take().expect("piped");
        let _ = errors.take(4096).read_to_string(&mut printed).await;
        match printed.trim().lines().last() {
            Some(reason) => reason.to_owned(),
            None => "the connection ended".into(),
        }
    }
}

fn item(record: Record) -> Item {
    let line = record.command.join(" ");
    let name = [record.name.unwrap_or_default(), record.title, line]
        .into_iter()
        .find(|name| !name.is_empty());
    Item {
        id: record.id,
        name: name.unwrap_or_else(|| "shell".into()),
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
    }
}
