//! What the user changes in the list, and how that is undone.

use super::rows::Row;
use super::space::{Key, Project};
use super::state::{Mark, Marked, Saved};
use super::{App, Item};
use crate::source::State;

/// Something to undo or to do again.
pub enum Change {
    /// What the user thought of some agents before.
    Marks(Marked),
    /// What was stopped, as it was.
    Stopped(Key, Box<Item>),
    /// What was asleep when it was closed.
    Dropped(Key, Box<Item>),
}

impl Change {
    /// What it would bring back.
    pub fn closed(&self) -> Option<&Key> {
        match self {
            Self::Stopped(key, _) | Self::Dropped(key, _) => Some(key),
            Self::Marks(_) => None,
        }
    }
}

impl App {
    /// Gives the selected agents a mark, or takes it away once all have it. The
    /// cursor stays where it is when they go out of the way, and goes along when
    /// they come back.
    pub fn toggle(&mut self, mark: Mark) {
        let current = self.rows.get(self.cursor).cloned();
        let rows = self.selected_rows();
        let agents = rows.iter().filter_map(Row::agent);
        let agents = agents.filter_map(|key| Some((key, self.item(key)?)));
        let agents: Vec<_> = agents.filter(|(_, item)| mark.suits(item)).collect();
        let has = |(key, item): &(&Key, &Item)| self.saved.status(key, item).has(mark);
        let on = !agents.iter().all(has);
        let keys: Vec<_> = agents.into_iter().map(|(key, _)| key.clone()).collect();
        // Those that the marked ones started go along with them.
        let next = self.after_removal(|key| keys.contains(key) || self.is_below(key, &keys));
        let first = keys.first().cloned().map(Row::Agent);
        self.mark_all(keys, |saved, key, item| saved.set(key, item, mark, on));
        self.anchor = None;
        let moved = current.is_some_and(|row| self.section_of(&row) != self.section);
        if on && moved {
            if let Some(row) = next.or(first) {
                self.select(&row);
            }
        } else if !on
            && mark != Mark::Read
            && let Some(row) = first
        {
            self.select(&row);
        }
        self.refresh();
    }

    pub fn mark_all(&mut self, keys: Vec<Key>, change: impl Fn(&mut Saved, &Key, &Item)) {
        let before = self.saved.marked(&keys);
        for key in &keys {
            if let Some(item) = self.item(key).cloned() {
                change(&mut self.saved, key, &item);
            }
        }
        if self.saved.marked(&keys) != before {
            self.done.push(Change::Marks(before));
            self.undone.clear();
            self.unsaved = true;
        }
    }

    pub fn undo(&mut self) {
        match self.done.pop() {
            None => self.message = Some("nothing to undo".into()),
            Some(Change::Stopped(key, item)) => {
                self.bring_back(&key, *item);
                self.refresh();
            }
            Some(Change::Dropped(key, item)) => {
                self.unsaved |= self.saved.remember(&key, &item);
                self.refresh();
            }
            Some(Change::Marks(before)) => {
                let after = self.put_back(before);
                self.undone.push(after);
            }
        }
    }

    /// Runs again what ended as `item`.
    pub fn bring_back(&mut self, key: &Key, item: Item) {
        let cwd = item.cwd.clone();
        if self.is_agent(key) {
            let item = Item {
                state: State::Idle,
                background: false,
                process: None,
                ..item
            };
            self.lives.change(key, |life| life.expected = Some(item));
        }
        self.revive(key, cwd);
    }

    /// Does again what was undone.
    pub fn redo(&mut self) {
        match self.undone.pop() {
            None => self.message = Some("nothing to redo".into()),
            Some(after) => {
                let before = self.put_back(after);
                self.done.push(Change::Marks(before));
            }
        }
    }

    /// Returns the marks that these replace, and selects one of their agents.
    fn put_back(&mut self, marks: Marked) -> Marked {
        let first = marks.keys().next().cloned().map(Row::Agent);
        let replaced = self.saved.put_back(marks);
        self.unsaved = true;
        self.anchor = None;
        self.refresh();
        if let Some(row) = first.filter(|row| self.stops().contains(row)) {
            self.select(&row);
        }
        replaced
    }

    /// Moves the selected agents or windows by one within their project.
    pub fn move_rows(&mut self, down: bool) {
        let (cursor, anchor) = (self.cursor, self.anchor);
        let other = anchor.unwrap_or(cursor);
        let (first, last) = (cursor.min(other), cursor.max(other));
        // The row on that side goes to the other one.
        let (from, to) = match down {
            true => (last + 1, first),
            false => (first.wrapping_sub(1), last),
        };
        let rows = [cursor, other].map(|at| self.rows.get(at).cloned());
        if let [Some(Row::Agent(cursor)), Some(Row::Agent(other))] = &rows {
            self.move_agents([cursor, other], down);
            self.refresh();
            // They stay selected, to move them on.
            let [cursor, other] = rows.map(|row| {
                let mut rows = self.rows.iter();
                rows.position(|it| Some(it) == row.as_ref())
            });
            self.cursor = cursor.unwrap_or(self.cursor);
            self.anchor = anchor.and(other);
            return;
        }
        let window = |row| match self.rows.get(row)? {
            Row::Window(key) => self.window_at(key),
            _ => None,
        };
        if let (Some((space, from)), Some((same, to))) = (window(from), window(to))
            && space == same
        {
            self.saved.spaces[space].shift(from, to);
            self.unsaved = true;
            self.refresh();
            let step = if down { 1 } else { -1 };
            self.cursor = cursor.saturating_add_signed(step);
            self.anchor = anchor.map(|anchor| anchor.saturating_add_signed(step));
        }
    }

    /// Moves the agents from one of `ends` to the other by one, with their windows
    /// and what they started. An agent that another one started stays with it.
    /// Those that have no window come last, so the ones above get one.
    fn move_agents(&mut self, ends: [&Key; 2], down: bool) {
        let Some(start) = self
            .rows
            .iter()
            .position(|row| row.agent() == Some(ends[0]))
        else {
            return;
        };
        let above = self.rows[..start].iter().rev().map_while(Row::agent);
        let start = start - above.count();
        let tops = self.rows[start..].iter().map_while(Row::agent);
        let tops = tops.filter(|key| self.parent(key).is_none());
        let mut group: Vec<_> = tops.cloned().collect();
        let [Some(cursor), Some(other)] = ends.map(|end| group.iter().position(|key| key == end))
        else {
            return;
        };
        let (first, last) = (cursor.min(other), cursor.max(other));
        // The one on that side goes to the other one.
        let (from, to) = match down {
            true => (last + 1, first),
            false => (first.wrapping_sub(1), last),
        };
        if from >= group.len() {
            return;
        }
        let moved = group.remove(from);
        group.insert(to, moved);

        let is_open = |key: &Key| self.window_of(self.home(key)).is_some();
        let last_open = group.iter().rposition(is_open).unwrap_or(0);
        group.truncate(last_open.max(from.min(to)) + 1);
        for key in &group {
            if self.window_of(self.home(key)).is_none() {
                self.add_window(key);
            }
        }
        let homes: Vec<_> = group.iter().map(|key| self.home(key).clone()).collect();
        let project = self
            .item(&group[0])
            .map(|item| Project::of(&group[0], item));
        let mut spaces = self.saved.spaces.iter_mut();
        let space = spaces.find(|space| Some(&space.project) == project.as_ref());
        if let Some(space) = space {
            space.arrange(&homes);
            self.unsaved = true;
        }
    }
}
