//! The smelt sessions of a machine.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use smelt_control::Start;
use smelt_control::public_status::{PublicReason, PublicState, PublicStatus};
use smelt_pty::{Command, Terminal};
use tokio::time::{Instant, sleep, timeout_at};

use super::{Events, Item, Kind, Later, New, News, Plan, Size, Source, State};
use crate::machine::Machine;

/// How long to wait before asking a machine again that did not answer.
const RETRY: Duration = Duration::from_secs(3);

/// How long a session may be gone while it restarts.
const RESTART: Duration = Duration::from_secs(2);

/// How long to wait before replacing a preview that ended while it waited, so
/// one that cannot run is not started over and over.
const REPLACE: Duration = Duration::from_secs(10);

/// The name of a session until it has one.
const NEW: &str = "new-session";

pub struct Smelt {
    machine: Machine,
    spare: Mutex<Option<Spare>>,
}

/// A preview of the session that starts next. It has loaded the config of the
/// user and connected to the machine.
struct Spare {
    plan: Plan,
    since: Instant,
}

impl Source for Smelt {
    fn name(&self) -> &'static str {
        "smelt"
    }

    fn kind(&self) -> Kind {
        Kind::Agent
    }

    fn watch(&self, tell: Box<dyn Fn(News) + Send + Sync>) -> Later<'_, ()> {
        Box::pin(async move {
            let mut watch = self.machine.host.watch();
            let mut running = Running::default();
            loop {
                let changed = match running.next_end() {
                    Some(end) => timeout_at(end, watch.changed()).await.ok(),
                    None => Some(watch.changed().await),
                };
                match changed {
                    Some(Ok(inventory)) => {
                        let sessions = inventory.sessions.iter();
                        let sessions = sessions.map(|status| (item(status), status.report.ending));
                        tell(News::Items(running.now(sessions, Instant::now())));
                    }
                    // One that vanished did not come back.
                    None => tell(News::Items(running.without_gone(Instant::now()))),
                    Some(Err(error)) => {
                        running = Running::default();
                        tell(News::Lost(error.to_string()));
                        sleep(RETRY).await;
                        // It says how things are now, changed or not.
                        watch = self.machine.host.watch();
                    }
                }
            }
        })
    }

    /// The smelt of this machine draws a session of any other, so only what
    /// changes in it crosses the network.
    fn show(&self, id: &str, events: Events) -> Result<Terminal, String> {
        Ok(self.preview("--resume", id, events))
    }

    fn prepare(&self, (width, height): Size, events: Events) {
        let mut spare = self.spare.lock().unwrap_or_else(PoisonError::into_inner);
        let waits =
            |spare: &Spare| spare.plan.terminal.is_running() || spare.since.elapsed() < REPLACE;
        if !spare.as_ref().is_some_and(waits) {
            *spare = Some(Spare {
                plan: self.new_plan(events),
                since: Instant::now(),
            });
        }
        if let Some(spare) = &*spare {
            spare.plan.terminal.resize(width, height);
        }
    }

    fn plan(&self, events: Events) -> Option<Plan> {
        let mut spare = self.spare.lock().unwrap_or_else(PoisonError::into_inner);
        let spare = spare.take().map(|spare| spare.plan);
        let ready = spare.filter(|plan| plan.terminal.is_running());
        Some(ready.unwrap_or_else(|| self.new_plan(events)))
    }

    fn start(
        &self,
        key: Option<String>,
        cwd: &str,
        _: Option<Size>,
        _: Events,
    ) -> Later<'_, Result<New, String>> {
        let start = Start {
            key,
            cwd: Some(PathBuf::from(cwd)),
            ..Start::default()
        };
        Box::pin(async move {
            let id = self.run(start).await?;
            Ok(New {
                id,
                name: NEW.into(),
                terminal: None,
            })
        })
    }

    fn revive(&self, id: &str, _cwd: &str) -> Later<'_, Result<String, String>> {
        Box::pin(self.run(Start {
            resume: Some(id.to_owned()),
            ..Start::default()
        }))
    }

    fn stop(&self, id: &str, now: bool) -> Later<'_, Result<(), String>> {
        let session = self.machine.host.session(id);
        Box::pin(async move {
            let stopped = match now {
                true => session.stop_now().await,
                false => session.stop().await,
            };
            stopped.map(drop).map_err(|error| error.to_string())
        })
    }
}

/// The sessions that run. One that ends says so before it is gone, and one that
/// restarts does not, so that one still counts for a while.
#[derive(Default)]
struct Running(BTreeMap<String, (Item, Option<Instant>)>);

impl Running {
    /// `sessions` is what runs now, and whether each is about to end.
    fn now(&mut self, sessions: impl Iterator<Item = (Item, bool)>, now: Instant) -> Vec<Item> {
        for (_, gone) in self.0.values_mut() {
            gone.get_or_insert(now + RESTART);
        }
        for (item, ending) in sessions {
            match ending {
                true => self.0.remove(&item.id),
                false => self.0.insert(item.id.clone(), (item, None)),
            };
        }
        self.without_gone(now)
    }

    /// When the next one that is gone counts as ended.
    fn next_end(&self) -> Option<Instant> {
        self.0.values().filter_map(|(_, gone)| *gone).min()
    }

    fn without_gone(&mut self, now: Instant) -> Vec<Item> {
        self.0.retain(|_, (_, gone)| gone.is_none_or(|at| at > now));
        self.0.values().map(|(item, _)| item.clone()).collect()
    }
}

impl Smelt {
    pub fn new(machine: Machine) -> Self {
        Self {
            machine,
            spare: Mutex::default(),
        }
    }

    fn preview(&self, flag: &str, id: &str, events: Events) -> Terminal {
        let command = Command {
            program: "smelt".into(),
            args: vec!["--preview".into(), flag.into(), self.machine.address(id)],
            ..Command::default()
        };
        Terminal::spawn(command, events)
    }

    /// A session with a new key, which already says what its ID will be, and a
    /// preview that waits for it.
    fn new_plan(&self, events: Events) -> Plan {
        let random = || RandomState::new().hash_one(0);
        let key = format!("{:016x}{:016x}", random(), random());
        let start = Start {
            key: Some(key.clone()),
            ..Start::default()
        };
        let id = start.keyed_session().expect("it has a key");
        Plan {
            terminal: self.preview("--session-id", &id, events),
            id,
            key,
            name: NEW.into(),
        }
    }

    async fn run(&self, start: Start) -> Result<String, String> {
        let started = self.machine.host.start(start).await;
        let session = started.map_err(|error| error.to_string())?.session;
        Ok(session.session().to_owned())
    }
}

fn item(status: &PublicStatus) -> Item {
    let report = &status.report;
    let session = &report.session;
    Item {
        id: session.id.clone(),
        name: session.slug.clone().unwrap_or_else(|| NEW.into()),
        project: report.workspace.project.clone(),
        cwd: report.workspace.cwd.clone(),
        branch: report.workspace.branch.clone(),
        worktree: report.workspace.worktree.clone(),
        state: match (report.state, report.reason) {
            (PublicState::Busy, _) => State::Working,
            (PublicState::Waiting, _) => State::Waiting,
            // Whether the user has seen it is not for the session to say: it
            // does not know the previews.
            (PublicState::NeedsAttention, Some(PublicReason::TurnComplete)) => State::Idle,
            (PublicState::NeedsAttention, _) => State::NeedsYou,
            (PublicState::Completed, _) => State::Completed,
            (PublicState::Idle, _) => State::Idle,
        },
        since_ms: status.state_since_ms,
        created_at_ms: session.created_at_ms,
        finished_at_ms: match report.reason {
            Some(PublicReason::Interrupted) => None,
            _ => report.activity.last_finished_at_ms,
        },
        watched: report.focused,
        background: report.running_procs > 0,
        stays: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_that_restarts_stays_and_one_that_ends_goes() {
        let session = |id: &str| Item {
            id: id.into(),
            name: String::new(),
            project: String::new(),
            cwd: String::new(),
            branch: String::new(),
            worktree: String::new(),
            state: State::Idle,
            since_ms: 0,
            created_at_ms: 0,
            finished_at_ms: None,
            watched: false,
            background: false,
            stays: false,
        };
        let start = Instant::now();
        let mut running = Running::default();
        let mut now = |sessions: &[(&str, bool)], at: Duration| {
            let sessions = sessions.iter().map(|(id, ending)| (session(id), *ending));
            let items = running.now(sessions, start + at);
            let ids = items.into_iter().map(|item| item.id).collect::<String>();
            (ids, running.next_end().map(|end| end - start))
        };
        let second = Duration::from_secs(1);
        let both = [("a", false), ("b", false)];
        assert_eq!(now(&both, Duration::ZERO), ("ab".into(), None));
        assert_eq!(
            now(&[("b", true)], second),
            ("a".into(), Some(second + RESTART))
        );
        assert_eq!(now(&both, 2 * second), ("ab".into(), None));
        assert_eq!(now(&both[1..], 3 * second).0, "ab");
        assert_eq!(now(&both[1..], 3 * second + RESTART), ("b".into(), None));
    }
}
