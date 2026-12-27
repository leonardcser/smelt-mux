//! Goes from one tab of the list to another, and stays with what the user was at.

use std::time::Instant;

use super::rows::{Row, Tab};
use super::space::{Key, Space};
use super::{App, REST, Screen};

/// What the user was at, in whichever tab.
#[derive(Clone, Debug)]
pub struct Spotted {
    /// What it shows. A whole project has none.
    key: Option<Key>,
    machine: String,
    project: String,
}

impl App {
    pub fn show_list(&mut self, tab: Tab) {
        let stays = self.screen == Screen::List && self.tab == tab;
        self.leave();
        self.screen = Screen::List;
        self.tab = tab;
        self.typing = false;
        self.finder = None;
        self.reading = None;
        self.anchor = None;
        self.refresh();
        if !stays && tab != Tab::Usage {
            let places = [self.at.as_ref(), self.left.get(&tab)];
            let row = places.into_iter().flatten().find_map(|at| self.find(at));
            if let Some(row) = row {
                self.rest_on(Some(&row));
            }
            self.landed = self.rows.get(self.cursor).cloned();
        }
        // It is already in view, so its preview needs no rest.
        self.moved = Instant::now() - REST;
    }

    /// Remembers what is selected or in front.
    fn leave(&mut self) {
        let is_front = self.screen == Screen::Front;
        let row = self.selected_row().filter(|_| !is_front);
        let spotted = match &row {
            Some(row) => self.spot(row),
            None if is_front => self.target().zip(self.space()).map(|(key, space)| Spotted {
                key: Some(key),
                machine: space.machine.clone(),
                project: space.project.clone(),
            }),
            None => None,
        };
        let Some(spotted) = spotted else { return };
        if !is_front {
            self.left.insert(self.tab, spotted.clone());
        }
        // Who only passes through a tab goes on with what they came from.
        if is_front || row != self.landed {
            self.at = Some(spotted);
        }
    }

    /// The row at the cursor, wherever its window or project is by now.
    pub fn rested_row(&self) -> Option<Row> {
        let row = self.rows.get(self.cursor)?;
        let place = |spotted: &Spotted| {
            let mut spaces = self.saved.spaces.iter();
            match &spotted.key {
                Some(key) => {
                    let mut found = spaces.enumerate();
                    found.find_map(|(at, space)| Some(Row::Window(at, space.position(key)?)))
                }
                None => {
                    let is = |space: &Space| space.is(&spotted.machine, &spotted.project);
                    spaces.position(is).map(Row::Space)
                }
            }
        };
        match row {
            Row::Space(_) | Row::Window(..) => place(self.rested.as_ref()?),
            _ => Some(row.clone()),
        }
    }

    pub fn spot(&self, row: &Row) -> Option<Spotted> {
        let (key, machine, project) = match row {
            Row::Agent(key) => (self.row_key(row), &key.machine, &self.item(key)?.project),
            Row::Space(at) => {
                let space = &self.saved.spaces[*at];
                (None, &space.machine, &space.project)
            }
            Row::Window(at, _) => {
                let space = &self.saved.spaces[*at];
                (self.row_key(row), &space.machine, &space.project)
            }
            _ => return None,
        };
        Some(Spotted {
            key,
            machine: machine.clone(),
            project: project.clone(),
        })
    }

    /// The row in this tab for what the user was at, or else for its project.
    fn find(&self, spotted: &Spotted) -> Option<Row> {
        let rows = self.stops();
        let is_there = |space: &Space| space.is(&spotted.machine, &spotted.project);
        let front = || {
            let space = self.saved.spaces.iter().find(|space| is_there(space))?;
            Some(&space.window()?.focus)
        };
        if self.tab == Tab::Agents {
            // A project shows what is in front in it.
            let shown = spotted.key.as_ref().or_else(front);
            let agent = shown.map(|key| self.subject(key));
            // It may be folded away, and then shows.
            if let Some(agent) = agent.filter(|key| self.agents().any(|(it, _)| it == *key)) {
                return Some(Row::Agent(agent.clone()));
            }
        }
        let shows = |row: &&Row| {
            let Row::Window(space, window) = row else {
                return false;
            };
            let panes = self.saved.spaces[*space].windows[*window].panes.all();
            panes
                .iter()
                .any(|pane| Some(&pane.key) == spotted.key.as_ref())
        };
        let is_near = |row: &&Row| match row {
            Row::Space(at) => is_there(&self.saved.spaces[*at]),
            Row::Agent(key) => self.item(key).is_some_and(|item| {
                (&key.machine, &item.project) == (&spotted.machine, &spotted.project)
            }),
            _ => false,
        };
        let row = rows
            .iter()
            .find(shows)
            .or_else(|| rows.iter().find(is_near));
        row.cloned()
    }
}
