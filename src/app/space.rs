//! The windows of a project and how each is split. A pane shows one agent or
//! terminal, which runs on without it, so all of this is only about looking.

use serde::{Deserialize, Serialize};
use smelt_term::layout::{Axis, SplitSize};
use smelt_term::{LayoutTree, PaintId, Split, SplitOptions};

use crate::source::Item;

/// An agent or a terminal, wherever it runs.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    pub machine: String,
    pub source: String,
    pub id: String,
}

/// A project on a machine.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Project {
    pub machine: String,
    #[serde(rename = "project")]
    pub name: String,
}

impl Project {
    /// The one that an agent or a terminal works in.
    pub fn of(key: &Key, item: &Item) -> Self {
        Self {
            machine: key.machine.clone(),
            name: item.project.clone(),
        }
    }

    pub fn has(&self, key: &Key, item: &Item) -> bool {
        self.machine == key.machine && self.name == item.project
    }
}

/// A project on a machine, and the windows that are open for it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Space {
    #[serde(flatten)]
    pub project: Project,
    /// Where new windows start.
    pub dir: String,
    #[serde(default)]
    pub windows: Vec<Window>,
    #[serde(default)]
    pub active: usize,
    #[serde(skip)]
    pub folded: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Window {
    /// The name its user gave it.
    #[serde(default)]
    pub name: Option<String>,
    pub panes: Node,
    pub focus: Key,
    /// The focused pane covers the others.
    #[serde(default)]
    pub zoomed: bool,
    #[serde(skip)]
    pub expanded: bool,
    /// Higher the later its user left it for another window of the project, and
    /// 0 before that.
    #[serde(default)]
    left: u64,
}

/// How a window is split.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(from = "Saved", into = "Saved")]
pub enum Node {
    Pane(Pane),
    Split(Split, Box<[Node; 2]>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pane {
    pub key: Key,
    /// The conversation to resume if the terminal is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Key>,
    /// Where it works, to bring it back there.
    pub cwd: String,
    /// What it was called last, for while it does not run.
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Horizontal,
            Self::Up | Self::Down => Axis::Vertical,
        }
    }

    /// Toward the second one of two panes.
    pub fn forward(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }
}

impl Space {
    pub fn new(project: Project, dir: &str) -> Self {
        Self {
            project,
            dir: dir.to_owned(),
            windows: Vec::new(),
            active: 0,
            folded: false,
        }
    }

    pub fn window(&self) -> Option<&Window> {
        self.windows.get(self.active)
    }

    pub fn window_mut(&mut self) -> Option<&mut Window> {
        self.windows.get_mut(self.active)
    }

    /// The window with the pane of `key`.
    pub fn position(&self, key: &Key) -> Option<usize> {
        let shows = |window: &Window| window.panes.find(key).is_some();
        self.windows.iter().position(shows)
    }

    pub fn select(&mut self, index: usize) {
        if index < self.windows.len() && index != self.active {
            let latest = self.windows.iter().map(|window| window.left).max();
            self.windows[self.active].left = latest.unwrap_or(0) + 1;
            self.active = index;
        }
    }

    /// The window that was active before.
    fn last(&self) -> Option<usize> {
        let others = self.windows.iter().enumerate();
        let left = others.filter(|(at, window)| *at != self.active && window.left > 0);
        left.max_by_key(|(_, window)| window.left).map(|(at, _)| at)
    }

    /// False when no other window was active before.
    pub fn select_last(&mut self) -> bool {
        let last = self.last();
        last.inspect(|at| self.select(*at)).is_some()
    }

    pub fn select_next(&mut self, forward: bool) {
        if let Some(count) = Some(self.windows.len()).filter(|count| *count > 0) {
            let step = if forward { 1 } else { count - 1 };
            self.select((self.active + step) % count);
        }
    }

    /// Adds a window after the active one, or at the end.
    pub fn add(&mut self, window: impl Into<Window>, at_end: bool) -> usize {
        let index = if at_end || self.windows.is_empty() {
            self.windows.len()
        } else {
            self.active + 1
        };
        self.insert(index, window.into());
        index
    }

    fn insert(&mut self, index: usize, window: Window) {
        if !self.windows.is_empty() && self.active >= index {
            self.active += 1;
        }
        // It may come from another project.
        self.windows.insert(index, Window { left: 0, ..window });
    }

    /// Moves the active window to `index`.
    pub fn move_to(&mut self, index: usize) {
        if self.active < self.windows.len() {
            let window = self.windows.remove(self.active);
            self.active = index.min(self.windows.len());
            self.windows.insert(self.active, window);
        }
    }

    /// Moves one window to another place. The same one stays active.
    pub fn shift(&mut self, from: usize, to: usize) {
        let window = self.windows.remove(from);
        self.windows.insert(to, window);
        self.active = match self.active {
            at if at == from => to,
            at if from < at && at <= to => at - 1,
            at if to <= at && at < from => at + 1,
            at => at,
        };
    }

    /// Puts the panes of `keys` in this order, each in the place of another. What
    /// else is there stays where it is, and the same window stays active.
    pub fn arrange(&mut self, keys: &[Key]) {
        let mut windows: Vec<usize> = Vec::new();
        for at in keys.iter().filter_map(|key| self.position(key)) {
            if !windows.contains(&at) {
                windows.push(at);
            }
        }
        for &at in &windows {
            self.windows[at].panes.arrange(keys);
        }
        let mut places = windows.clone();
        places.sort_unstable();
        let known = self.windows.clone();
        let active = self.active;
        for (from, to) in windows.into_iter().zip(places) {
            self.windows[to] = known[from].clone();
            if from == active {
                self.active = to;
            }
        }
    }

    pub fn close(&mut self, index: usize) {
        if index >= self.windows.len() {
            return;
        }
        if self.active == index {
            // Back to where one came from, like tmux.
            self.active = self.last().unwrap_or(index);
        }
        self.windows.remove(index);
        if self.active > index {
            self.active -= 1;
        }
        self.active = self.active.min(self.windows.len().saturating_sub(1));
    }

    /// Takes the pane of `key` out, with its window if it was the only one.
    pub fn remove(&mut self, key: &Key) {
        if let Some(index) = self.position(key)
            && !self.windows[index].remove(key)
        {
            self.close(index);
        }
    }

    /// Takes out the window of `key`, or only its pane if the window has others.
    pub fn take(&mut self, key: &Key) -> Option<Window> {
        let index = self.position(key)?;
        let window = &self.windows[index];
        let taken = match window.panes {
            Node::Pane(_) => window.clone(),
            Node::Split(..) => window.panes.find(key)?.clone().into(),
        };
        self.remove(key);
        Some(taken)
    }

    /// Gives the focused pane a window of its own.
    pub fn break_out(&mut self) {
        let Some(window) = self.window_mut() else {
            return;
        };
        let key = window.focus.clone();
        let pane = window.panes.find(&key).cloned();
        if let Some(pane) = pane.filter(|_| window.remove(&key)) {
            let index = self.add(pane, false);
            self.select(index);
        }
    }

    /// Shows `new` wherever `old` was.
    pub fn rename(&mut self, old: &Key, new: &Key) {
        for window in &mut self.windows {
            let panes = window.panes.all_mut().into_iter();
            for pane in panes.filter(|pane| pane.key == *old) {
                pane.key = new.clone();
                pane.resume = None;
            }
            if window.focus == *old {
                window.focus = new.clone();
            }
        }
    }

    pub fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.windows.iter().flat_map(|window| window.panes.all())
    }

    pub fn panes_mut(&mut self) -> impl Iterator<Item = &mut Pane> {
        let windows = self.windows.iter_mut();
        windows.flat_map(|window| window.panes.all_mut())
    }
}

impl From<Pane> for Window {
    fn from(pane: Pane) -> Self {
        Self {
            name: None,
            focus: pane.key.clone(),
            panes: Node::Pane(pane),
            zoomed: false,
            expanded: false,
            left: 0,
        }
    }
}

impl Window {
    pub fn is_split(&self) -> bool {
        matches!(self.panes, Node::Split(..))
    }

    /// Shows `pane` beside the focused one, and focuses it.
    pub fn split(&mut self, axis: Axis, pane: Pane) {
        let key = pane.key.clone();
        self.panes.replace(&self.focus, |node| {
            let children = Box::new([node, Node::Pane(pane)]);
            Node::Split(divide(axis, SplitSize::default()), children)
        });
        self.focus = key;
        self.zoomed = false;
    }

    /// False when it was the only pane, which stays.
    fn remove(&mut self, key: &Key) -> bool {
        if matches!(self.panes, Node::Pane(_)) {
            return false;
        }
        let next = self.next(key, false);
        self.panes.take_out(key);
        if self.focus == *key {
            self.focus = next;
        }
        self.zoomed = false;
        true
    }

    /// The pane after `key`, or before it.
    fn next(&self, key: &Key, forward: bool) -> Key {
        let panes = self.panes.all();
        let at = panes.iter().position(|pane| pane.key == *key).unwrap_or(0);
        let step = if forward { 1 } else { panes.len() - 1 };
        panes[(at + step) % panes.len()].key.clone()
    }

    pub fn focus_next(&mut self) {
        self.focus = self.next(&self.focus, true);
        self.zoomed = false;
    }

    /// Swaps the focused pane with the one after it, or before it.
    pub fn swap(&mut self, forward: bool) {
        let (focus, other) = (self.focus.clone(), self.next(&self.focus, forward));
        let mut panes = self.panes.all_mut();
        let at = |key: &Key| panes.iter().position(|pane| pane.key == *key);
        if let (Some(a), Some(b)) = (at(&focus), at(&other))
            && a != b
        {
            let first = panes[a].clone();
            *panes[a] = panes[b].clone();
            *panes[b] = first;
        }
    }

    /// The panes to show, whose places [`Self::layout`] numbers in this order.
    pub fn shown(&self) -> Vec<&Pane> {
        let panes = self.panes.all().into_iter();
        panes
            .filter(|pane| !self.zoomed || pane.key == self.focus)
            .collect()
    }

    /// The panes as leaves, numbered from `first`.
    pub fn layout(&self, first: u64) -> LayoutTree {
        if self.zoomed {
            return LayoutTree::leaf(PaintId(first));
        }
        self.panes.layout(&mut { first })
    }
}

impl Node {
    pub fn all(&self) -> Vec<&Pane> {
        match self {
            Self::Pane(pane) => vec![pane],
            Self::Split(_, children) => children.iter().flat_map(Self::all).collect(),
        }
    }

    pub fn all_mut(&mut self) -> Vec<&mut Pane> {
        match self {
            Self::Pane(pane) => vec![pane],
            Self::Split(_, children) => children.iter_mut().flat_map(Self::all_mut).collect(),
        }
    }

    pub fn find(&self, key: &Key) -> Option<&Pane> {
        self.all().into_iter().find(|pane| pane.key == *key)
    }

    fn replace(&mut self, key: &Key, with: impl FnOnce(Node) -> Node) {
        match self {
            Self::Pane(_) => {
                let node = std::mem::replace(self, Self::empty());
                *self = with(node);
            }
            Self::Split(_, children) => {
                let child = children.iter_mut().find(|child| child.find(key).is_some());
                if let Some(child) = child {
                    child.replace(key, with);
                }
            }
        }
    }

    /// Stands in for a node while it moves.
    fn empty() -> Self {
        Self::Pane(Pane {
            resume: None,
            key: Key {
                machine: String::new(),
                source: String::new(),
                id: String::new(),
            },
            cwd: String::new(),
            name: String::new(),
        })
    }

    /// Puts the panes of `keys` in this order, each in the place of another.
    fn arrange(&mut self, keys: &[Key]) {
        let known = keys.iter().filter_map(|key| self.find(key).cloned());
        let mut known = known.collect::<Vec<_>>().into_iter();
        for pane in self.all_mut() {
            if keys.contains(&pane.key)
                && let Some(next) = known.next()
            {
                *pane = next;
            }
        }
    }

    fn take_out(&mut self, key: &Key) {
        let Self::Split(_, children) = self else {
            return;
        };
        let is = |node: &Node| matches!(node, Self::Pane(pane) if pane.key == *key);
        if let Some(gone) = children.iter().position(is) {
            let kept = std::mem::replace(&mut children[1 - gone], Self::empty());
            *self = kept;
            return;
        }
        for child in children.iter_mut() {
            child.take_out(key);
        }
    }

    pub fn layout(&self, next: &mut u64) -> LayoutTree {
        match self {
            Self::Pane(_) => {
                let leaf = LayoutTree::leaf(PaintId(*next));
                *next += 1;
                leaf
            }
            Self::Split(split, children) => {
                let first = children[0].layout(next);
                LayoutTree::split(split.clone(), first, children[1].layout(next))
            }
        }
    }
}

fn divide(axis: Axis, size: SplitSize) -> Split {
    let options = SplitOptions {
        size,
        minimum: [2, 2],
        ..SplitOptions::default()
    };
    Split::new(axis, options)
}

/// A [`Node`] in the state file.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Saved {
    Pane(Pane),
    /// Side by side, or one above the other. The first one gets this part of a
    /// thousand.
    Beside(u16, Box<[Saved; 2]>),
    Above(u16, Box<[Saved; 2]>),
}

const WHOLE: u16 = 1000;

impl From<Saved> for Node {
    fn from(saved: Saved) -> Self {
        let (axis, part, children) = match saved {
            Saved::Pane(pane) => return Self::Pane(pane),
            Saved::Beside(part, children) => (Axis::Horizontal, part, children),
            Saved::Above(part, children) => (Axis::Vertical, part, children),
        };
        let size = SplitSize::ratio(part, WHOLE).unwrap_or_default();
        Self::Split(divide(axis, size), Box::new(children.map(Self::from)))
    }
}

impl From<Node> for Saved {
    fn from(node: Node) -> Self {
        match node {
            Node::Pane(pane) => Self::Pane(pane),
            Node::Split(split, children) => {
                let part = split.preferred_size().resolve(WHOLE);
                let children = Box::new(children.map(Self::from));
                match split.axis() {
                    Axis::Horizontal => Self::Beside(part, children),
                    Axis::Vertical => Self::Above(part, children),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space() -> Space {
        let project = Project {
            machine: "m".into(),
            name: "p".into(),
        };
        Space::new(project, "/")
    }

    fn key(id: &str) -> Key {
        Key {
            machine: "m".into(),
            source: "s".into(),
            id: id.into(),
        }
    }

    fn pane(id: &str) -> Pane {
        Pane {
            key: key(id),
            resume: None,
            cwd: "/".into(),
            name: String::new(),
        }
    }

    /// The panes of each window, the focused one in capitals and the active
    /// window marked.
    fn show(space: &Space) -> String {
        let window = |(index, window): (usize, &Window)| {
            let panes = window.panes.all().into_iter().map(|pane| {
                if pane.key == window.focus {
                    pane.key.id.to_uppercase()
                } else {
                    pane.key.id.clone()
                }
            });
            let mark = if index == space.active { "*" } else { "" };
            panes.collect::<String>() + mark
        };
        let windows: Vec<_> = space.windows.iter().enumerate().map(window).collect();
        windows.join(" ")
    }

    #[test]
    fn windows_open_close_and_move_like_in_tmux() {
        let mut space = space();
        for id in ["a", "b", "c"] {
            let index = space.add(pane(id), true);
            space.select(index);
        }
        assert_eq!(show(&space), "A B C*");
        space.select(0);
        let index = space.add(pane("d"), false);
        space.select(index);
        assert_eq!(show(&space), "A D* B C");
        space.select_last();
        assert_eq!(show(&space), "A* D B C");
        space.select_next(false);
        assert_eq!(show(&space), "A D B C*");
        space.move_to(1);
        assert_eq!(show(&space), "A C* D B");
        space.select(3);
        space.close(0);
        assert_eq!(show(&space), "C D B*");
        space.remove(&key("b"));
        assert_eq!(show(&space), "C* D");
        space.close(0);
        space.close(0);
        assert_eq!(show(&space), "");
    }

    #[test]
    fn the_last_window_is_known_whatever_moves_or_closes() {
        let mut space = space();
        for id in ["a", "b", "c", "d"] {
            space.add(pane(id), true);
        }
        assert!(!space.select_last());
        for index in [1, 3, 2] {
            space.select(index);
        }
        assert_eq!(show(&space), "A B C* D");
        space.move_to(0);
        assert!(space.select_last());
        assert_eq!(show(&space), "C A B D*");
        space.shift(0, 2);
        space.add(pane("e"), false);
        space.remove(&key("a"));
        space.select_last();
        assert_eq!(show(&space), "B C* D E");
        space.remove(&key("c"));
        assert_eq!(show(&space), "B D* E");
        space.select_last();
        assert_eq!(show(&space), "B* D E");
        space.remove(&key("d"));
        assert_eq!(show(&space), "B* E");
        assert!(!space.select_last());
    }

    #[test]
    fn panes_split_swap_and_leave() {
        let mut space = space();
        space.add(pane("a"), true);
        let window = space.window_mut().unwrap();
        window.split(Axis::Horizontal, pane("b"));
        window.split(Axis::Vertical, pane("c"));
        window.focus = key("a");
        window.swap(false);
        assert_eq!(show(&space), "cbA*");
        let window = space.window_mut().unwrap();
        window.focus_next();
        window.zoomed = true;
        assert_eq!(window.shown().len(), 1);
        assert_eq!(show(&space), "Cba*");
        space.break_out();
        assert_eq!(show(&space), "bA C*");
        space.remove(&key("a"));
        space.remove(&key("c"));
        assert_eq!(show(&space), "B*");
    }

    #[test]
    fn panes_are_arranged_around_the_others() {
        let mut space = space();
        for id in ["a", "b", "c", "d"] {
            space.add(pane(id), true);
        }
        space.windows[2].split(Axis::Horizontal, pane("e"));
        space.select(3);
        assert_eq!(show(&space), "A B cE D*");
        space.arrange(&["d", "e", "c", "a"].map(key));
        assert_eq!(show(&space), "D* B Ec A");
    }

    #[test]
    fn a_window_is_saved_with_its_splits() {
        let mut space = space();
        space.add(pane("a"), true);
        let window = space.window_mut().unwrap();
        window.split(Axis::Horizontal, pane("b"));
        window.split(Axis::Vertical, pane("c"));
        if let Node::Split(split, _) = &window.panes {
            split.set_preferred_size(SplitSize::ratio(60, 200).unwrap());
        }
        let saved = serde_json::to_value(&space).unwrap();
        let read: Space = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), saved);
        assert_eq!(saved["windows"][0]["panes"]["beside"][0], 300);
        assert_eq!(show(&read), "abC*");
    }
}
