//! Follows what the smelt-mux on a machine tells about it.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;
use tokio::time::sleep;

use crate::history::Sample;
use crate::load::Load;
use crate::machine::{Machine, last_line, retry_after};
use crate::report::{Builds, Line};
use crate::terminal::Record;

/// How long to wait before asking a machine again that did not answer.
const RETRY: Duration = Duration::from_secs(5);

/// The terminals of a machine, or why it cannot tell. Nothing until it did.
pub type Inventory = Option<Result<Vec<Record>, String>>;

/// Something about the machine itself.
pub enum About {
    /// How busy it is, its home directory and what is installed there.
    Now(Load, String, Builds),
    /// How busy it was, oldest first. Some of it may be known.
    Past(Vec<Sample>),
    /// Someone there wants to see a directory.
    Open(String),
    /// It cannot tell for now.
    Lost,
}

pub struct Monitor {
    machine: Machine,
    terminals: watch::Sender<Inventory>,
}

impl Monitor {
    pub fn new(machine: Machine) -> Self {
        Self {
            machine,
            terminals: watch::Sender::new(None),
        }
    }

    /// Hears of its terminals after every change.
    pub fn terminals(&self) -> watch::Receiver<Inventory> {
        self.terminals.subscribe()
    }

    /// Tells about the machine, for ever.
    pub async fn watch(&self, tell: impl Fn(About)) {
        loop {
            let error = self.follow(&tell).await;
            let pause = retry_after(&error, RETRY);
            tell(About::Lost);
            self.set_terminals(Err(error));
            sleep(pause).await;
        }
    }

    fn set_terminals(&self, terminals: Result<Vec<Record>, String>) {
        let terminals = Some(terminals);
        self.terminals.send_if_modified(|known| {
            let is_new = *known != terminals;
            *known = terminals;
            is_new
        });
    }

    /// Tells what the machine reports until it stops, and returns why it did.
    async fn follow(&self, tell: &impl Fn(About)) -> String {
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
                    tell(About::Now(report.load, report.home, report.builds));
                    self.set_terminals(Ok(report.terminals));
                }
                Ok(Line::Past(samples)) => tell(About::Past(samples)),
                Ok(Line::Open(place)) => tell(About::Open(place)),
                Err(_) => {}
            }
        }
        last_line(child.stderr.take()).await
    }
}
