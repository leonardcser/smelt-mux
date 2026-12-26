//! What the user changes in the list, and how that is undone.

use super::rows::Row;
use super::space::Key;
use super::state::{Marked, Saved};
use super::{App, Item};

/// Something to undo or to do again.
pub enum Change {
    /// What the user thought of some agents before.
    Marks(Marked),
    /// Where something worked that was stopped.
    Stopped(Key, String),
}

impl App {
    /// Changes what the user thinks of the selected agents.
    pub fn mark(&mut self, change: impl Fn(&mut Saved, &Key, &Item)) {
        let current = self.rows.get(self.cursor).cloned();
        let end = self.anchor.unwrap_or(self.cursor).max(self.cursor);
        let (above, below) = self.rows.split_at((end + 1).min(self.rows.len()));
        let above = above.iter().enumerate().rev();
        let above = above.filter(|(at, _)| !self.is_selected(*at));
        let mut others = below.iter().chain(above.map(|(_, row)| row));
        let rows = self.selected_rows();
        let keys: Vec<_> = rows.iter().filter_map(Row::agent).cloned().collect();
        // Those that the marked ones started go along with them.
        let goes_along = |row: &&Row| row.agent().is_some_and(|key| self.is_below(key, &keys));
        let next = others.find(|row| row.is_selectable() && !goes_along(row));
        let next = next.cloned();
        self.mark_all(keys, change);
        self.anchor = None;
        // The cursor stays in its section when the agent leaves it.
        if current.is_some_and(|row| self.section_of(&row) != self.section)
            && let Some(next) = next
        {
            self.select(&next);
        }
        self.refresh();
    }

    pub fn mark_all(&mut self, keys: Vec<Key>, change: impl Fn(&mut Saved, &Key, &Item)) {
        let before = self.saved.marked(&keys);
        for key in &keys {
            if let Some(item) = self.items.get(key) {
                change(&mut self.saved, key, item);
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
            Some(Change::Stopped(key, cwd)) => self.revive(&key, cwd),
            Some(Change::Marks(before)) => {
                let after = self.put_back(before);
                self.undone.push(after);
            }
        }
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
        if let (Some(Row::Window(space, from)), Some(Row::Window(same, to))) =
            (self.rows.get(from).cloned(), self.rows.get(to).cloned())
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
        let project = self.items.get(&group[0]).map(|item| &item.project);
        let mut spaces = self.saved.spaces.iter_mut();
        let space = spaces
            .find(|space| project.is_some_and(|project| space.is(&group[0].machine, project)));
        if let Some(space) = space {
            space.arrange(&homes);
            self.unsaved = true;
        }
    }
}
