//! The windows of the projects, and what is in front.

use std::collections::HashSet;

use super::life::Life;
use super::space::{Key, Pane, Project, Space, Window};
use super::{App, Screen};
use crate::source::Kind;

/// Where things are.
impl App {
    pub fn space_at(&self, project: &Project) -> Option<usize> {
        let mut spaces = self.saved.spaces.iter();
        spaces.position(|space| space.project == *project)
    }

    /// The window with the pane of `key`: its project, and its place there.
    pub fn window_at(&self, key: &Key) -> Option<(usize, usize)> {
        let mut spaces = self.saved.spaces.iter().enumerate();
        spaces.find_map(|(at, space)| Some((at, space.position(key)?)))
    }

    pub fn window(&self, key: &Key) -> Option<&Window> {
        let (space, window) = self.window_at(key)?;
        Some(&self.saved.spaces[space].windows[window])
    }

    /// The window that shows something, among those of its project.
    pub fn window_of(&self, key: &Key) -> Option<usize> {
        Some(self.window_at(key)?.1)
    }

    pub fn pane_mut(&mut self, key: &Key) -> Option<&mut Pane> {
        let mut panes = self.saved.spaces.iter_mut().flat_map(Space::panes_mut);
        panes.find(|pane| pane.key == *key)
    }

    pub fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.saved.spaces.iter().flat_map(Space::panes)
    }
}

/// How they come and change.
impl App {
    /// Gives every terminal a window, whoever started it.
    pub fn adopt(&mut self) {
        let shown: HashSet<_> = self.panes().map(|pane| &pane.key).collect();
        // One that comes gets its place when that is done, and until then it is not
        // known which of its source it is.
        let coming = self.lives.those(Life::comes);
        let may_come = |key: &Key| {
            let mut coming = coming.iter();
            coming.any(|it| (&it.machine, &it.source) == (&key.machine, &key.source))
        };
        let new = self.items.keys().filter(|key| {
            self.kind(key) == Some(Kind::Terminal)
                && !shown.contains(key)
                && !self.ends(key)
                && !may_come(key)
        });
        for key in new.cloned().collect::<Vec<_>>() {
            self.add_window(&key);
        }
    }

    /// Adds a window with `key` to its project, and returns where that is.
    pub fn add_window(&mut self, key: &Key) -> Option<usize> {
        let item = self.item(key)?;
        let pane = Pane {
            key: key.clone(),
            resume: None,
            cwd: item.cwd.clone(),
            name: item.label(),
        };
        Some(self.place(Project::of(key, item), pane, true))
    }

    /// Adds a window to a project, and returns where that is.
    pub fn place(&mut self, project: Project, window: impl Into<Window>, at_end: bool) -> usize {
        let window = window.into();
        let at = self.space_at(&project).unwrap_or_else(|| {
            // At the start, as the one at the end is in front.
            let pane = window.panes.find(&window.focus);
            let dir = pane.map_or("", |pane| &pane.cwd);
            let space = Space::new(project, dir);
            self.saved.spaces.insert(0, space);
            0
        });
        self.saved.spaces[at].add(window, at_end);
        self.unsaved = true;
        at
    }

    /// Shows `new` wherever `old` was.
    pub fn rename(&mut self, old: &Key, new: &Key) {
        for space in &mut self.saved.spaces {
            space.rename(old, new);
        }
        self.lives.rename(old, new);
        if self.items.contains_key(new) {
            self.lives.change(new, |life| life.expected = None);
        }
        self.unsaved = true;
    }
}

/// How the user goes to them.
impl App {
    pub fn show_front(&mut self) {
        self.typing = false;
        self.finder = None;
        self.reading = None;
        self.anchor = None;
        if !self.saved.spaces.is_empty() {
            self.screen = Screen::Front;
        }
    }

    /// Puts an open project in front.
    pub fn go(&mut self, space: usize) {
        if space < self.saved.spaces.len() {
            if self.screen != Screen::Front || space + 1 < self.saved.spaces.len() {
                self.count_visit(space);
            }
            let space = self.saved.spaces.remove(space);
            self.saved.spaces.push(space);
            self.unsaved = true;
            self.show_front();
        }
    }

    /// Puts an agent or a terminal in front, in a new window if it has none.
    pub fn open(&mut self, key: &Key) {
        let key = self.home(key).clone();
        if self.sleeping(&key) {
            self.last_focus = None;
        }
        if let Some(at) = self.turn_to(&key).or_else(|| self.add_window(&key)) {
            self.turn_to(&key);
            self.go(at);
        }
    }

    /// Focuses a pane in its project, and returns where that is.
    pub fn turn_to(&mut self, key: &Key) -> Option<usize> {
        let (at, window) = self.window_at(key)?;
        let space = &mut self.saved.spaces[at];
        space.select(window);
        space.windows[window].focus = key.clone();
        self.unsaved = true;
        Some(at)
    }
}
