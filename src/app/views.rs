//! The terminals that show agents and terminals in this process. The last few
//! stay connected, so going back to one shows it at once.

use std::time::{Duration, Instant};

use smelt_pty::{Exit, Terminal};

use super::space::Key;

/// How many stay connected. With the app itself, these are as many as `sshd`
/// allows over one connection.
pub const MOST: usize = 9;
/// How long one may stay blank before it shows as it is.
const BLANK: Duration = Duration::from_secs(1);
/// How long to wait before connecting again.
const RETRY: Duration = Duration::from_secs(1);
/// How long a program may take to draw for a new size before the screen shows
/// it as it is.
const REDRAW: Duration = Duration::from_millis(100);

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
    /// When it got a size that it has not drawn for yet.
    resized: Option<Instant>,
}

/// What became of the program that shows something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    Runs,
    /// The connection to it ended, and it is time to try again.
    Lost,
    /// It ended by itself.
    Ended(Exit),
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

    /// Whether the program has yet to show something.
    pub fn is_blank(&self) -> bool {
        !self.drawn && self.terminal.is_running()
    }

    /// Whether it will soon draw for its new size, so what it shows until then
    /// is not worth a look.
    fn is_adapting(&self) -> bool {
        let resized = self.resized.filter(|at| at.elapsed() < REDRAW);
        self.drawn && resized.is_some()
    }

    pub fn fate(&self) -> Fate {
        match self.terminal.exit() {
            None => Fate::Runs,
            Some(Exit::Lost) if self.opened.elapsed() < RETRY => Fate::Runs,
            Some(Exit::Lost) => Fate::Lost,
            Some(exit) => Fate::Ended(exit),
        }
    }
}

impl Views {
    pub fn get(&self, key: &Key) -> Option<&View> {
        self.views.iter().find(|view| view.key == *key)
    }

    /// The ones whose program ended, and how.
    pub fn ended(&self) -> impl Iterator<Item = (&Key, Exit)> {
        self.views.iter().filter_map(|view| match view.fate() {
            Fate::Ended(exit) => Some((&view.key, exit)),
            _ => None,
        })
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
            resized: None,
        });
    }

    /// Gives the program that shows `key` its size. It starts with the first.
    /// Returns whether it is about to draw for it.
    pub fn resize(&mut self, key: &Key, (width, height): (u16, u16)) -> bool {
        let Some(view) = self.views.iter_mut().find(|view| view.key == *key) else {
            return false;
        };
        view.terminal.resize(width, height);
        // One that never draws for its size only holds up the first frame.
        view.resized = match view.terminal.awaits_redraw() {
            true => view.resized.or_else(|| Some(Instant::now())),
            false => None,
        };
        view.is_adapting()
    }

    /// Disconnects the ones used longest ago, but none of `kept`.
    pub fn trim(&mut self, kept: &[Key]) {
        let mut extra = self.views.len().saturating_sub(MOST);
        self.views.retain(|view| {
            let gone = extra > 0 && !kept.contains(&view.key);
            extra -= usize::from(gone);
            !gone
        });
    }

    pub fn remove(&mut self, key: &Key) -> Option<View> {
        let at = self.views.iter().position(|view| view.key == *key)?;
        Some(self.views.remove(at))
    }

    /// Notices the ones that have drawn. Returns whether some still have not.
    pub fn update(&mut self) -> bool {
        let mut waiting = false;
        for view in self.views.iter_mut().filter(|view| !view.drawn) {
            view.drawn = view.opened.elapsed() > BLANK && view.terminal.is_running()
                || !view.terminal.snapshot().text().trim().is_empty();
            if view.drawn {
                view.before = None;
            }
            waiting |= !view.drawn && view.terminal.is_running();
        }
        waiting
    }

    /// Tells the program that shows `key` that it has the focus, and the others
    /// that they do not.
    pub fn focus(&self, key: Option<&Key>) {
        for view in &self.views {
            view.terminal.focus(Some(&view.key) == key);
        }
    }
}
