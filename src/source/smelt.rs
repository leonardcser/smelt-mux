//! The smelt sessions of a machine.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::time::Duration;

use smelt_control::public_status::{PublicReason, PublicState, PublicStatus};
use smelt_control::{ControlError, SavedSession, SessionError, Start};
use smelt_pty::{Command, Terminal};
use tokio::time::{Instant, sleep, timeout_at};

use super::ready::{Ready, Waits};
use super::{Events, Item, Kind, Later, Model, New, News, Past, Plan, Size, Source, State};
use crate::machine::{Machine, OFFLINE, reason, retry_after};

/// How long to wait before asking a machine again that did not answer.
const RETRY: Duration = Duration::from_secs(3);

/// How long a session may be gone while it restarts.
const RESTART: Duration = Duration::from_secs(2);

/// The name of a session until it has one.
const NEW: &str = "new-session";

pub struct Smelt {
    machine: Machine,
    /// A preview of the session that starts next. It has loaded the config of the
    /// user and connected to the machine.
    spare: Ready<Plan>,
}

impl Waits for Plan {
    fn runs(&mut self) -> bool {
        self.terminal.is_running()
    }
}

impl Source for Smelt {
    fn name(&self) -> &'static str {
        "smelt"
    }

    fn kind(&self) -> Kind {
        Kind::Agent
    }

    fn unnamed(&self) -> &'static str {
        NEW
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
                        let error = match error {
                            // It fell silent, so nothing says why.
                            SessionError::Control(ControlError::Disconnected)
                                if !self.machine.here =>
                            {
                                OFFLINE.into()
                            }
                            error => reason(error),
                        };
                        let pause = retry_after(&error, RETRY);
                        tell(News::Lost(error));
                        sleep(pause).await;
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

    fn prepare(&self, (width, height): Size, _: Option<&str>, events: Events) {
        self.spare.prepare(|_| true, || Some(self.new_plan(events)));
        self.spare.look(|plan| plan.terminal.resize(width, height));
    }

    fn plan(&self, events: Events) -> Option<Plan> {
        let ready = self.spare.take(|_| true);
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
            Ok(New { id, terminal: None })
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
            stopped.map(drop).map_err(reason)
        })
    }

    fn past(&self) -> Later<'_, Result<Vec<Past>, String>> {
        Box::pin(async move {
            let saved = self.machine.host.saved(None).await.map_err(reason)?;
            Ok(saved.into_iter().map(past).collect())
        })
    }

    fn search(&self, text: &str) -> Later<'_, Result<Vec<String>, String>> {
        let text = text.to_owned();
        Box::pin(async move {
            let found = self.machine.host.search(&text).await.map_err(reason)?;
            Ok(found.into_iter().map(|found| found.session).collect())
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
            spare: Ready::new(Duration::MAX),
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
        }
    }

    async fn run(&self, start: Start) -> Result<String, String> {
        let started = self.machine.host.start(start).await;
        let session = started.map_err(reason)?.session;
        Ok(session.session().to_owned())
    }
}

fn past(saved: SavedSession) -> Past {
    // Until a session has a title, its first message says what it is about.
    let is_named = |title: &String| !title.eq_ignore_ascii_case("untitled");
    let title = saved.title.filter(is_named).or(saved.subtitle);
    let title = title
        .as_deref()
        .and_then(|title| title.trim().lines().next());
    let title = title
        .filter(|title| !title.is_empty())
        .unwrap_or("untitled");
    Past {
        title: title.to_owned(),
        ended_at_ms: saved.ended.map_or(saved.updated_at_ms, |end| end.at_ms),
        item: Item {
            id: saved.id,
            name: saved.slug.unwrap_or_else(|| title.to_owned()),
            project: saved.project.map_or_else(String::new, |it| it.name),
            cwd: saved.cwd.unwrap_or_default(),
            worktree: saved.worktree.unwrap_or_default(),
            created_at_ms: saved.created_at_ms,
            started_by: saved.started_by,
            ..Item::default()
        },
    }
}

fn item(status: &PublicStatus) -> Item {
    let report = &status.report;
    let (session, activity) = (&report.session, &report.activity);
    let model = session.resolved_model.as_ref().or(session.model.as_ref());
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
            _ => activity.last_finished_at_ms,
        },
        watched: report.focused,
        background: report.running_procs > 0,
        locked: report.control.is_none(),
        stays: false,
        process: report.window,
        started_by: session.started_by.clone(),
        model: model.map(|name| Model {
            name: name.clone(),
            effort: session.reasoning.clone().unwrap_or_default(),
        }),
        unused: activity.history_count == 0 && activity.queued == 0 && activity.turn.is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_that_restarts_stays_and_one_that_ends_goes() {
        let session = |id: &str| Item {
            id: id.into(),
            ..Item::default()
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
