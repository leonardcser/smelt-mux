//! Follows what the smelt-mux on a machine tells about it.

use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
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
    /// Round trip in milliseconds, or no reply yet.
    Latency(Option<u64>),
    Request(crate::open::Request),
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
        let mut input = child.stdin.take().expect("piped");
        let mut timer = tokio::time::interval(Duration::from_secs(5));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut ready = false;
        let mut sent = None;
        loop {
            let line = tokio::select! {
                line = lines.next_line() => match line {
                    Ok(Some(line)) => line,
                    _ => break,
                },
                _ = timer.tick(), if ready => {
                    // Older watchers ignore pings. Keep at most one outstanding.
                    if sent.is_none() {
                        sent = Some(Instant::now());
                        if let Err(error) = input.write_all(b"?").await {
                            return error.to_string();
                        }
                    } else {
                        ready = false;
                        tell(About::Latency(None));
                    }
                    continue;
                }
            };
            // A login shell may print something first.
            match serde_json::from_str(&line) {
                Ok(Line::Report(report)) => {
                    if sent.is_none() {
                        ready = !self.machine.here;
                    }
                    tell(About::Now(report.load, report.home, report.builds));
                    self.set_terminals(Ok(report.terminals));
                }
                Ok(Line::Past(samples)) => tell(About::Past(samples)),
                Ok(Line::Request(request)) => tell(About::Request(request)),
                Ok(Line::Pong) => {
                    if let Some(start) = sent.take() {
                        ready = true;
                        tell(About::Latency(Some(start.elapsed().as_millis() as u64)));
                    }
                }
                Err(error) if line.trim_start().starts_with('{') => {
                    return format!("invalid smelt-mux watch report: {error}");
                }
                Err(_) => {}
            }
        }
        last_line(child.stderr.take()).await
    }
}
