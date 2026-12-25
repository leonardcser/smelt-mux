//! What the app remembers: what is open and what its user has seen.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::space::{Key, Space};
use crate::source::{Item, State as Doing};
use crate::terminal::state_dir;

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// The open projects, the one used last at the end.
    pub spaces: Vec<Space>,
    marks: BTreeMap<String, Marks>,
    /// What finished before the app was first used counts as seen.
    since_ms: u64,
    /// The width of the list.
    pub sidebar: u16,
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
    /// Where the user put it, as if it were created at this time.
    place_ms: Option<u64>,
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
    /// Orders the agents of a project.
    pub place_ms: u64,
}

impl Status {
    /// The agent wants the user to look.
    pub fn calls(self) -> bool {
        self.unread && !self.stashed
    }
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            spaces: Vec::new(),
            marks: BTreeMap::new(),
            since_ms: now_ms(),
            sidebar: 48,
        }
    }
}

impl Saved {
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
            place_ms: marks.place_ms.unwrap_or(item.created_at_ms),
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

    pub fn toggle_read(&mut self, key: &Key, item: &Item) {
        if !self.see(key, item) {
            self.mark(key, |marks| marks.unread = true);
        }
    }

    pub fn toggle_stash(&mut self, key: &Key) {
        self.mark(key, |marks| marks.stashed = !marks.stashed);
    }

    /// Only one that is under way can be parked.
    pub fn toggle_park(&mut self, key: &Key, item: &Item) {
        let parked = self.status(key, item).parked;
        let since = (item.state.is_under_way() && !parked).then_some(item.since_ms);
        self.mark(key, |marks| marks.parked_ms = since);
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

    /// Puts the agents of a project in this order.
    pub fn arrange(&mut self, keys: &[Key], items: &BTreeMap<Key, Item>) {
        let places = keys.iter().filter_map(|key| {
            let item = items.get(key)?;
            Some(self.status(key, item).place_ms)
        });
        let mut places: Vec<_> = places.collect();
        places.sort_unstable();
        let mut last = None;
        for (key, place) in keys.iter().zip(places) {
            // No two are at the same place.
            let place = last.map_or(place, |last: u64| place.max(last + 1));
            last = Some(place);
            self.mark(key, |marks| marks.place_ms = Some(place));
        }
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
        self.marks
            .retain(|name, _| match name.strip_prefix(&prefix) {
                Some(id) => lives(id),
                None => true,
            });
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
            name: String::new(),
            project: String::new(),
            cwd: String::new(),
            branch: String::new(),
            worktree: String::new(),
            state,
            since_ms,
            created_at_ms: 0,
            finished_at_ms,
            watched: false,
            background: false,
            stays: false,
        };
        let old = item(Doing::Idle, 90, Some(90));
        assert!(!saved.status(&key, &old).unread);

        let working = item(Doing::Working, 200, Some(90));
        saved.toggle_park(&key, &working);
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

        saved.toggle_read(&key, &done);
        assert!(saved.status(&key, &done).unread);
        saved.keep("m", "smelt", |_| false);
        assert!(saved.marks.is_empty());
    }
}
