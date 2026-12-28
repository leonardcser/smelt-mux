//! Goes from one tab of the list to another, and stays with what the user was at.

use std::time::Instant;

use super::rows::{Row, Tab};
use super::showing::REST;
use super::space::{Key, Project};
use super::{App, Screen};

/// What the user was at, in whichever tab.
#[derive(Clone, Debug)]
pub struct Spotted {
    /// What it shows. A whole project has none.
    key: Option<Key>,
    project: Project,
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

    /// The row at the cursor, as the list would show it now.
    pub fn current_row(&self) -> Option<Row> {
        match self.rows.get(self.cursor)? {
            row @ (Row::Window(key) | Row::Pane(key)) => {
                let (at, index) = self.window_at(key)?;
                let space = &self.saved.spaces[at];
                let window = &space.windows[index];
                Some(if space.folded {
                    Row::Space(space.project.clone())
                } else if matches!(row, Row::Pane(_)) && window.expanded && window.is_split() {
                    row.clone()
                } else {
                    Row::Window(window.focus.clone())
                })
            }
            row => Some(row.clone()),
        }
    }

    fn spot(&self, row: &Row) -> Option<Spotted> {
        let project = match row {
            Row::Agent(key) => Project::of(key, self.item(key)?),
            Row::Space(project) => project.clone(),
            Row::Window(key) | Row::Pane(key) => {
                self.saved.spaces[self.window_at(key)?.0].project.clone()
            }
            _ => return None,
        };
        let key = self.row_key(row);
        Some(Spotted {
            key: key.filter(|_| !matches!(row, Row::Space(_))),
            project,
        })
    }

    /// The row in this tab for what the user was at, or else for its project.
    fn find(&self, spotted: &Spotted) -> Option<Row> {
        let rows = self.stops();
        let project = &spotted.project;
        let front = || {
            let space = &self.saved.spaces[self.space_at(project)?];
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
        if let Some(pane) = rows
            .iter()
            .find(|row| matches!(row, Row::Pane(key) if Some(key) == spotted.key.as_ref()))
        {
            return Some(pane.clone());
        }
        let window = spotted.key.as_ref().and_then(|key| self.window(key));
        let shows = |row: &&Row| match row {
            Row::Window(key) => window.is_some_and(|window| window.focus == *key),
            _ => false,
        };
        let is_near = |row: &&Row| match row {
            Row::Space(it) => it == project,
            Row::Agent(key) => self.item(key).is_some_and(|item| project.has(key, item)),
            _ => false,
        };
        let row = rows
            .iter()
            .find(shows)
            .or_else(|| rows.iter().find(is_near));
        row.cloned()
    }
}
