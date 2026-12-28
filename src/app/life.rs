//! What goes on with agents and terminals that their sources do not tell: those
//! that come, those that go, and what waits for them.

use std::collections::BTreeMap;

use crossterm::event::Event;

use super::space::Key;
use super::start::{Beginning, Launch};
use super::typing::Upload;
use crate::source::{Item, Size};

/// Only those with whom something goes on.
#[derive(Default)]
pub struct Lives(BTreeMap<Key, Life>);

#[derive(Default)]
pub struct Life {
    phase: Phase,
    /// It is about to be gone, whatever its source still tells.
    pub stopping: Option<Stop>,
    /// Why it cannot show.
    pub failed: Option<String>,
    /// What the source of an agent that comes will likely tell. It is in the list
    /// from the start.
    pub expected: Option<Item>,
    /// In the project that seemed right, until its source tells which it is.
    pub guessed: bool,
    /// What was typed before it was ready for it.
    pub typed: Vec<Event>,
    pub upload: Option<Upload>,
}

/// How far it is on its way to run.
#[derive(Default)]
enum Phase {
    /// It runs or not, as its source tells.
    #[default]
    Settled,
    /// It has a place already, and does not run yet.
    Starting {
        beginning: Beginning,
        /// It starts once it is known in which size it shows.
        launch: Option<Launch>,
    },
    /// It failed to start, and still has its place.
    Unstarted(Beginning),
    Reviving,
    /// It runs, and its source did not tell yet.
    Fresh,
}

#[derive(Clone, Copy)]
pub struct Stop {
    /// The window it was in, among those of its project.
    pub window: Option<usize>,
}

impl Life {
    pub fn starts(&self) -> bool {
        matches!(self.phase, Phase::Starting { .. })
    }

    /// Whether its source tells of it only later.
    pub fn comes(&self) -> bool {
        self.starts() || matches!(self.phase, Phase::Reviving)
    }

    /// Whether nothing suggests that it runs, or soon will.
    pub fn is_asleep(&self) -> bool {
        matches!(self.phase, Phase::Settled | Phase::Unstarted(_))
            && self.expected.is_none()
            && self.stopping.is_none()
    }

    /// What starts now.
    pub fn beginning(&self) -> Option<&Beginning> {
        match &self.phase {
            Phase::Starting { beginning, .. } => Some(beginning),
            _ => None,
        }
    }

    fn is_idle(&self) -> bool {
        !self.is_busy() && self.failed.is_none() && self.expected.is_none() && !self.guessed
    }

    /// Whether something would be lost without the app.
    fn is_busy(&self) -> bool {
        !matches!(self.phase, Phase::Settled)
            || self.stopping.is_some()
            || !self.typed.is_empty()
            || self.upload.is_some()
    }
}

impl Lives {
    pub fn get(&self, key: &Key) -> Option<&Life> {
        self.0.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Key, &Life)> {
        self.0.iter()
    }

    /// The keys of those that are so.
    pub fn those(&self, are: impl Fn(&Life) -> bool) -> Vec<Key> {
        let those = self.iter().filter(|(_, life)| are(life));
        those.map(|(key, _)| key.clone()).collect()
    }

    pub fn change<T>(&mut self, key: &Key, change: impl FnOnce(&mut Life) -> T) -> T {
        let life = self.0.entry(key.clone()).or_default();
        let result = change(life);
        if life.is_idle() {
            self.0.remove(key);
        }
        result
    }

    fn change_all(&mut self, mut change: impl FnMut(&Key, &mut Life)) {
        self.0.retain(|key, life| {
            change(key, life);
            !life.is_idle()
        });
    }

    /// What waits for `old` waits for `new` now. The phase stays, as the answer to
    /// a start or a revival still comes for `old`.
    pub fn rename(&mut self, old: &Key, new: &Key) {
        if old == new {
            return;
        }
        let Life {
            stopping,
            expected,
            guessed,
            typed,
            upload,
            ..
        } = self.change(old, |life| {
            let phase = std::mem::take(&mut life.phase);
            std::mem::replace(
                life,
                Life {
                    phase,
                    ..Life::default()
                },
            )
        });
        self.change(new, |life| {
            life.stopping = stopping.or(life.stopping);
            life.expected = expected.or(life.expected.take());
            life.guessed |= guessed;
            life.typed.extend(typed);
            life.upload = upload.or(life.upload.take());
        });
    }

    /// It starts at the next [`Self::launch`].
    pub fn begin(&mut self, key: &Key, beginning: Beginning, launch: Launch) {
        self.change(key, |life| {
            life.failed = None;
            life.phase = Phase::Starting {
                beginning,
                launch: Some(launch),
            };
        });
    }

    /// Starts those that were to begin, each in its size if that is known.
    pub fn launch(&mut self, size: impl Fn(&Key) -> Option<Size>) {
        self.change_all(|key, life| {
            if let Phase::Starting { launch, .. } = &mut life.phase
                && let Some(launch) = launch.take()
            {
                launch(size(key));
            }
        });
    }

    /// It did not start, and keeps its place to try again.
    pub fn not_started(&mut self, key: &Key, error: String) {
        self.change(key, |life| {
            (life.expected, life.failed) = (None, Some(error));
            life.phase = match std::mem::take(&mut life.phase) {
                Phase::Starting { beginning, .. } => Phase::Unstarted(beginning),
                phase => phase,
            };
        });
    }

    /// What did not start.
    pub fn unstarted(&self, key: &Key) -> Option<&Beginning> {
        match &self.get(key)?.phase {
            Phase::Unstarted(beginning) => Some(beginning),
            _ => None,
        }
    }

    pub fn revive(&mut self, key: &Key) {
        self.change(key, |life| {
            (life.phase, life.stopping) = (Phase::Reviving, None);
        });
    }

    /// The answer to its start or revival is there.
    pub fn settle(&mut self, key: &Key) {
        self.change(key, |life| life.phase = Phase::Settled);
    }

    /// It runs, and its source did not tell yet.
    pub fn runs(&mut self, key: &Key) {
        self.change(key, |life| {
            if !life.comes() {
                life.phase = Phase::Fresh;
            }
        });
    }

    /// Nothing comes of it.
    pub fn did_not_come(&mut self, key: &Key) {
        self.change(key, |life| {
            (life.phase, life.expected, life.stopping) = (Phase::Settled, None, None);
        });
    }

    /// Its pane is closed. What starts or stops goes on.
    pub fn close(&mut self, key: &Key) {
        self.change(key, |life| {
            (life.failed, life.expected, life.guessed) = (None, None, false);
            if matches!(life.phase, Phase::Unstarted(_)) {
                life.phase = Phase::Settled;
            }
        });
    }

    /// It ended before its source told of it, which will never say that it is gone.
    pub fn forget(&mut self, key: &Key) {
        self.change(key, |life| {
            life.stopping = None;
            if matches!(life.phase, Phase::Fresh) {
                life.phase = Phase::Settled;
            }
        });
    }

    /// Sources told of some. `is_all` says for which of the others that means that
    /// they do not run.
    pub fn told(&mut self, is_told: impl Fn(&Key) -> bool, is_all: impl Fn(&Key) -> bool) {
        self.change_all(|key, life| {
            let is_told = is_told(key);
            if is_told && matches!(life.phase, Phase::Fresh) {
                life.phase = Phase::Settled;
            }
            // What the source tells of one that comes back may be from before.
            if !life.comes() && (is_told || is_all(key)) {
                life.expected = None;
            }
        });
    }

    pub fn is_busy(&self) -> bool {
        self.0.values().any(Life::is_busy)
    }

    pub fn starts(&self, key: &Key) -> bool {
        self.get(key).is_some_and(Life::starts)
    }

    pub fn is_reviving(&self, key: &Key) -> bool {
        self.get(key)
            .is_some_and(|life| matches!(life.phase, Phase::Reviving))
    }

    pub fn is_fresh(&self, key: &Key) -> bool {
        self.get(key)
            .is_some_and(|life| matches!(life.phase, Phase::Fresh))
    }

    pub fn is_stopping(&self, key: &Key) -> bool {
        self.get(key).is_some_and(|life| life.stopping.is_some())
    }

    pub fn failure(&self, key: &Key) -> Option<&str> {
        self.get(key)?.failed.as_deref()
    }

    pub fn expected(&self, key: &Key) -> Option<&Item> {
        self.get(key)?.expected.as_ref()
    }
}
