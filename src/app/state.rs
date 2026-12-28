//! What the app remembers: what is open and what its user has seen.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::space::{Key, Space};
use super::visits::Visits;
use crate::source::{Item, State as Doing};
use crate::terminal::state_dir;

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// The open projects, the one used last at the end.
    pub spaces: Vec<Space>,
    /// Open conversations, including those without a window.
    agents: BTreeMap<String, Agent>,
    marks: BTreeMap<String, Marks>,
    /// The agents that do not hide those they started.
    unfolded: BTreeSet<String>,
    /// What finished before the app was first used counts as seen.
    since_ms: u64,
    /// The width of the list.
    pub sidebar: u16,
    pub visits: Visits,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Agent {
    pub key: Key,
    pub item: Item,
}

/// What the user thinks of an agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Marks {
    seen_ms: u64,
    unread: bool,
    stashed: bool,
    /// Out of the way until it is done or needs its user. The time is that of
    /// the state it is in.
    parked_ms: Option<u64>,
    /// The user talked to one that another agent started.
    talked: bool,
}

/// The marks of some agents at one time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marked(Vec<(Key, Marks)>);

impl Marked {
    pub fn keys(&self) -> impl Iterator<Item = &Key> {
        self.0.iter().map(|(key, _)| key)
    }
}

/// How an agent stands to its user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// It finished something or asks something its user has not seen.
    pub unread: bool,
    pub stashed: bool,
    pub parked: bool,
}

/// What the user can give an agent, or take from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Read,
    /// Out of the way.
    Stashed,
    /// Out of the way until it is done.
    Parked,
}

impl Mark {
    pub fn suits(self, item: &Item) -> bool {
        match self {
            Self::Read => !item.state.is_under_way(),
            Self::Stashed => true,
            Self::Parked => item.state.is_under_way(),
        }
    }
}

impl Status {
    pub fn has(self, mark: Mark) -> bool {
        match mark {
            Mark::Read => !self.unread,
            Mark::Stashed => self.stashed,
            Mark::Parked => self.parked,
        }
    }

    /// The agent wants the user to look.
    pub fn calls(self) -> bool {
        self.unread && !self.stashed
    }
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            spaces: Vec::new(),
            agents: BTreeMap::new(),
            marks: BTreeMap::new(),
            unfolded: BTreeSet::new(),
            since_ms: now_ms(),
            sidebar: 48,
            visits: Visits::default(),
        }
    }
}

impl Saved {
    pub fn agents(&self) -> impl Iterator<Item = &Agent> {
        self.agents.values()
    }

    pub fn agent(&self, key: &Key) -> Option<&Agent> {
        self.agents.get(&name(key))
    }

    pub fn remember(&mut self, key: &Key, item: &Item) -> bool {
        let saved = Item {
            id: item.id.clone(),
            name: item.name.clone(),
            project: item.project.clone(),
            cwd: item.cwd.clone(),
            branch: item.branch.clone(),
            worktree: item.worktree.clone(),
            created_at_ms: item.created_at_ms,
            finished_at_ms: item.finished_at_ms,
            started_by: item.started_by.clone(),
            model: item.model.clone(),
            ..Item::default()
        };
        let agent = self.agents.entry(name(key)).or_insert_with(|| Agent {
            key: key.clone(),
            item: Item::default(),
        });
        if agent.item == saved {
            return false;
        }
        agent.item = saved;
        true
    }

    pub fn forget(&mut self, key: &Key) -> bool {
        if self.agents.remove(&name(key)).is_none() {
            return false;
        }
        for pane in self.spaces.iter_mut().flat_map(Space::panes_mut) {
            if pane.resume.as_ref() == Some(key) {
                pane.resume = None;
            }
        }
        true
    }

    pub fn load() -> Result<Self> {
        let path = path()?;
        match std::fs::read(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            text => serde_json::from_slice(&text?).with_context(|| path.display().to_string()),
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = path()?;
        let staged = path.with_extension("new");
        std::fs::write(&staged, serde_json::to_vec_pretty(self)?)?;
        Ok(std::fs::rename(staged, path)?)
    }

    /// Closes the panes of some, with the windows and projects that leaves
    /// empty.
    pub fn close_panes(&mut self, closes: impl Fn(&Key) -> bool) {
        for space in &mut self.spaces {
            let keys = space.panes().map(|pane| pane.key.clone());
            let gone: Vec<_> = keys.filter(|key| closes(key)).collect();
            gone.iter().for_each(|key| space.remove(key));
        }
        self.spaces.retain(|space| !space.windows.is_empty());
    }

    pub fn status(&self, key: &Key, item: &Item) -> Status {
        let marks = self.marks.get(&name(key)).copied().unwrap_or_default();
        let under_way = item.state.is_under_way();
        let news = news_ms(item).is_some_and(|at| at > marks.seen_ms.max(self.since_ms));
        Status {
            unread: !under_way && (news || marks.unread),
            stashed: marks.stashed,
            parked: under_way && marks.parked_ms == Some(item.since_ms),
        }
    }

    /// Returns whether this is new.
    pub fn see(&mut self, key: &Key, item: &Item) -> bool {
        if !self.status(key, item).unread {
            return false;
        }
        self.mark(key, |marks| {
            marks.unread = false;
            marks.seen_ms = news_ms(item).unwrap_or(marks.seen_ms);
        });
        true
    }

    /// What an agent finished is seen by the one that started it, unless the user
    /// talked to it. Returns whether this is new.
    pub fn leave_to_starter(&mut self, key: &Key, item: &Item) -> bool {
        let marks = self.marks.get(&name(key)).copied().unwrap_or_default();
        let finished = item.finished_at_ms.unwrap_or(0);
        let is_new = !marks.talked && finished > marks.seen_ms.max(self.since_ms);
        if is_new {
            self.mark(key, |marks| marks.seen_ms = finished);
        }
        is_new
    }

    /// Returns whether this is new.
    pub fn talk(&mut self, key: &Key) -> bool {
        let is_new = !self.marks.get(&name(key)).is_some_and(|it| it.talked);
        if is_new {
            self.mark(key, |marks| marks.talked = true);
        }
        is_new
    }

    pub fn is_folded(&self, key: &Key) -> bool {
        !self.unfolded.contains(&name(key))
    }

    pub fn set_folded(&mut self, key: &Key, folded: bool) {
        match folded {
            true => self.unfolded.remove(&name(key)),
            false => self.unfolded.insert(name(key)),
        };
    }

    pub fn set(&mut self, key: &Key, item: &Item, mark: Mark, on: bool) {
        match (mark, on) {
            (Mark::Read, true) => drop(self.see(key, item)),
            (Mark::Read, false) => self.mark(key, |marks| marks.unread = true),
            (Mark::Stashed, _) => self.mark(key, |marks| {
                marks.stashed = on;
                marks.parked_ms = None;
            }),
            (Mark::Parked, _) => {
                self.mark(key, |marks| marks.parked_ms = on.then_some(item.since_ms));
            }
        }
    }

    /// Keeps a parked one parked as it goes from working to waiting and back.
    /// Returns whether that changed anything.
    pub fn stay_parked(&mut self, key: &Key, before: &Item, now: &Item) -> bool {
        let stays = before.since_ms != now.since_ms
            && now.state.is_under_way()
            && self.status(key, before).parked;
        if stays {
            self.mark(key, |marks| marks.parked_ms = Some(now.since_ms));
        }
        stays
    }

    pub fn marked(&self, keys: &[Key]) -> Marked {
        let marks = keys.iter().map(|key| {
            let marks = self.marks.get(&name(key)).copied().unwrap_or_default();
            (key.clone(), marks)
        });
        Marked(marks.collect())
    }

    /// Returns the marks that these replace.
    pub fn put_back(&mut self, marked: Marked) -> Marked {
        let keys: Vec<_> = marked.keys().cloned().collect();
        let replaced = self.marked(&keys);
        for (key, marks) in marked.0 {
            self.mark(&key, |known| *known = marks);
        }
        replaced
    }

    fn mark(&mut self, key: &Key, change: impl FnOnce(&mut Marks)) {
        change(self.marks.entry(name(key)).or_default());
    }

    /// Forgets the agents of a source that are gone.
    pub fn keep(&mut self, machine: &str, source: &str, lives: impl Fn(&str) -> bool) {
        let prefix = format!("{machine} {source} ");
        let stays = |name: &String| {
            self.agents.contains_key(name) || name.strip_prefix(&prefix).is_none_or(&lives)
        };
        self.marks.retain(|name, _| stays(name));
        self.unfolded.retain(stays);
    }
}

fn name(key: &Key) -> String {
    format!("{} {} {}", key.machine, key.source, key.id)
}

/// When the agent last did something its user should see.
fn news_ms(item: &Item) -> Option<u64> {
    let asked = (item.state == Doing::NeedsYou).then_some(item.since_ms);
    item.finished_at_ms.max(asked)
}

fn path() -> Result<PathBuf> {
    Ok(state_dir()?.join("state.json"))
}

pub fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_is_unread_until_seen_and_parked_until_done() {
        let mut saved = Saved {
            since_ms: 100,
            ..Saved::default()
        };
        let key = Key {
            machine: "m".into(),
            source: "smelt".into(),
            id: "a".into(),
        };
        let item = |state, since_ms, finished_at_ms| Item {
            id: "a".into(),
            state,
            since_ms,
            finished_at_ms,
            ..Item::default()
        };
        let old = item(Doing::Idle, 90, Some(90));
        assert!(!saved.status(&key, &old).unread);

        let working = item(Doing::Working, 200, Some(90));
        saved.set(&key, &working, Mark::Parked, true);
        assert!(saved.status(&key, &working).parked);
        let waiting = item(Doing::Waiting, 250, Some(250));
        assert!(saved.stay_parked(&key, &working, &waiting));
        assert!(saved.status(&key, &waiting).parked);
        assert!(!saved.status(&key, &waiting).unread);
        let done = item(Doing::Idle, 300, Some(300));
        assert!(!saved.stay_parked(&key, &waiting, &done));
        assert!(!saved.status(&key, &done).parked);
        assert!(saved.status(&key, &done).unread);
        assert!(saved.see(&key, &done));
        assert!(!saved.status(&key, &done).unread);

        let asks = item(Doing::NeedsYou, 400, Some(300));
        assert!(saved.status(&key, &asks).unread);
        saved.see(&key, &asks);
        assert!(!saved.status(&key, &asks).unread);

        saved.set(&key, &done, Mark::Read, false);
        assert!(saved.status(&key, &done).unread);
        saved.keep("m", "smelt", |_| false);
        assert!(saved.marks.is_empty());
    }
}
