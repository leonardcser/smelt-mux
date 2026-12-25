//! The terminals that show agents and terminals in this process. The last few
//! stay connected, so going back to one shows it at once.

use std::time::{Duration, Instant};

use smelt_pty::{Exit, Terminal};

use super::space::Key;

/// How many stay connected.
const MOST: usize = 12;
/// How long one may stay blank before it shows as it is.
const BLANK: Duration = Duration::from_secs(1);
/// How long to wait before connecting again.
const RETRY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Views {
    /// The one used last is at the end.
    views: Vec<View>,
}

pub struct View {
    pub key: Key,
    terminal: Terminal,
    /// What it showed before the connection was lost, until it draws again.
    before: Option<Terminal>,
    drawn: bool,
    opened: Instant,
}

/// What became of the program that shows something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    Runs,
    /// The connection to it ended, and it is time to try again.
    Lost,
    /// It ended by itself, and why if it said so.
    Ended(Option<String>),
}

impl View {
    /// What to draw. Nothing until there is something to see.
    pub fn screen(&self) -> Option<&Terminal> {
        if self.drawn {
            return Some(&self.terminal);
        }
        self.before.as_ref()
    }

    pub fn terminal(&self) -> &Terminal {
        &self.terminal
    }

    pub fn fate(&self) -> Fate {
        match self.terminal.exit() {
            None => Fate::Runs,
            Some(Exit::Lost) if self.opened.elapsed() < RETRY => Fate::Runs,
            Some(Exit::Lost) => Fate::Lost,
            Some(Exit::Failed(error)) => Fate::Ended(Some(error)),
            Some(_) => Fate::Ended(None),
        }
    }
}

impl Views {
    pub fn get(&self, key: &Key) -> Option<&View> {
        self.views.iter().find(|view| view.key == *key)
    }

    /// Marks one as the one used last. False when there is none.
    pub fn touch(&mut self, key: &Key) -> bool {
        let at = self.views.iter().position(|view| view.key == *key);
        let view = at.map(|at| self.views.remove(at));
        let found = view.is_some();
        self.views.extend(view);
        found
    }

    /// Shows `terminal` for `key` from now on. What it showed so far stays in
    /// view until the new one has drawn.
    pub fn insert(&mut self, key: Key, terminal: Terminal) {
        let before = self.remove(&key).map(|old| match old.drawn {
            true => old.terminal,
            false => old.before.unwrap_or(old.terminal),
        });
        self.views.push(View {
            key,
            terminal,
            before,
            drawn: false,
            opened: Instant::now(),
        });
    }

    /// Disconnects the ones used longest ago, but none that is visible.
    pub fn trim(&mut self, visible: &[Key]) {
        let mut extra = self.views.len().saturating_sub(MOST);
        self.views.retain(|view| {
            let gone = extra > 0 && !visible.contains(&view.key);
            extra -= usize::from(gone);
            !gone
        });
    }

    pub fn remove(&mut self, key: &Key) -> Option<View> {
        let at = self.views.iter().position(|view| view.key == *key)?;
        Some(self.views.remove(at))
    }

    /// Notices the ones that have drawn. Returns whether any did for the first
    /// time, and whether some still have not.
    pub fn update(&mut self) -> (bool, bool) {
        let (mut changed, mut waiting) = (false, false);
        for view in self.views.iter_mut().filter(|view| !view.drawn) {
            view.drawn = view.opened.elapsed() > BLANK && view.terminal.is_running()
                || !view.terminal.snapshot().text().trim().is_empty();
            if view.drawn {
                view.before = None;
            }
            changed |= view.drawn;
            waiting |= !view.drawn;
        }
        (changed, waiting)
    }

    /// Tells the program that shows `key` that it has the focus, and the others
    /// that they do not.
    pub fn focus(&self, key: Option<&Key>) {
        for view in &self.views {
            view.terminal.focus(Some(&view.key) == key);
        }
    }
}
