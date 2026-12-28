//! What shows an agent. It is a pane of its own, or the terminal that someone
//! typed `smelt` in. Such a terminal and its agent are one thing.

use super::rows::Row;
use super::space::Key;
use super::{App, Item, Space, Station};
use crate::config::Checkout;
use crate::source::Kind;

impl App {
    /// A pane alone has enough information to list its agent before its first report.
    pub fn restore_agents(&mut self) {
        let missing = self
            .saved
            .spaces
            .iter()
            .flat_map(|space| space.panes().map(move |pane| (pane, &space.project)))
            .filter(|(pane, _)| self.is_agent(&pane.key) && self.saved.agent(&pane.key).is_none());
        let agents = missing.map(|(pane, project)| {
            (
                pane.key.clone(),
                Item {
                    id: pane.key.id.clone(),
                    name: pane.name.clone(),
                    cwd: pane.cwd.clone(),
                    project: project.clone(),
                    ..Item::default()
                },
            )
        });
        for (key, item) in agents.collect::<Vec<_>>() {
            self.unsaved |= self.saved.remember(&key, &item);
        }
        self.find_starters();
        self.refresh();
    }

    /// Only the terminal inventory can confirm that a saved shell is gone.
    /// Its conversation takes over the pane without moving the split or focus.
    pub fn restore_hosts(&mut self, machine: &str) {
        let missing = self
            .panes()
            .filter(|pane| pane.key.machine == machine && !self.items.contains_key(&pane.key));
        let hosts = missing.filter_map(|pane| Some((pane.key.clone(), pane.resume.clone()?)));
        for (terminal, agent) in hosts.collect::<Vec<_>>() {
            if self.window_of(&agent).is_some() || self.homes.contains_key(&agent) {
                self.drop_pane(&terminal);
            } else {
                self.rename(&terminal, &agent);
            }
        }
    }

    /// What to show to see `key`: the terminal that an agent runs in, or itself.
    pub fn home<'a>(&'a self, key: &'a Key) -> &'a Key {
        self.homes.get(key).unwrap_or(key)
    }

    /// What one sees in the pane of `key`: the agent that a terminal shows, or
    /// itself.
    pub fn subject<'a>(&'a self, key: &'a Key) -> &'a Key {
        let mut homes = self.homes.iter();
        let shown = homes.find(|(_, home)| *home == key);
        shown.map_or(key, |(agent, _)| agent)
    }

    /// Finds the terminals that show agents. An agent that has one needs no pane
    /// of its own.
    pub fn link(&mut self) {
        let mut homes = Vec::new();
        for (key, item) in self.items.iter().filter(|(key, _)| self.is_agent(key)) {
            let mut terminals = self.items.iter().filter(|(other, terminal)| {
                other.machine == key.machine
                    && terminal.process == item.process
                    && self.kind(other) == Some(Kind::Terminal)
            });
            let home = item.process.and_then(|_| terminals.next());
            homes.extend(home.map(|(home, _)| (key.clone(), home.clone())));
        }
        self.homes = homes.into_iter().collect();
        for (agent, home) in self.homes.clone() {
            if self.window_of(&agent).is_none() || self.window_of(&home).is_none() {
                continue;
            }
            let is_focus = |space: &Space| space.window().is_some_and(|it| it.focus == agent);
            if self.saved.spaces.iter().any(is_focus) {
                self.turn_to(&home);
            }
            self.drop_pane(&agent);
        }
    }

    /// Notices the previews whose user went to another session. What shows them
    /// goes along: the pane, unless that session has one already, and the
    /// selection in the list.
    pub fn follow(&mut self) {
        let moved = self.views.iter().filter_map(|view| {
            let address = view.terminal().session()?;
            let machine = &self.station(&view.key.machine)?.machine;
            if address == machine.address(&view.key.id) {
                return None;
            }
            let mut stations = self.stations.iter();
            let (machine, id) = stations.find_map(|station| named(station, &address))?;
            let new = Key {
                machine,
                id,
                ..view.key.clone()
            };
            Some((view.key.clone(), new))
        });
        for (old, new) in moved.collect::<Vec<_>>() {
            self.go_along(&old, &new);
        }
    }

    fn go_along(&mut self, old: &Key, new: &Key) {
        // A session switch replaces the old conversation unless it still runs.
        self.unsaved |= self.saved.forget(old);
        // The user goes on typing there.
        if let Some(row) = self.rows.get_mut(self.cursor)
            && row.agent() == Some(old)
        {
            *row = Row::Agent(new.clone());
        }
        let home = self.home(new).clone();
        if self.window_of(&home).is_some() {
            if self.window_of(old).is_some() {
                self.turn_to(&home);
            }
            self.drop_pane(old);
        } else {
            let cwd = self.cwd(old).unwrap_or_default().to_owned();
            self.views.rename(old, new);
            self.rename(old, new);
            let known = self.items.get(new);
            let known = known.map(|item| (item.cwd.clone(), item.label()));
            let unnamed = self.feed(new).map_or("", |feed| feed.source.unnamed());
            let (cwd, name) = known.unwrap_or((cwd, unnamed.to_owned()));
            if let Some(pane) = self.pane_mut(new) {
                (pane.cwd, pane.name) = (cwd.clone(), name.clone());
            }
            if !self.items.contains_key(new) {
                self.fresh.insert(new.clone());
                self.expect(new, &cwd, Checkout::Selected, name);
            }
            // It may be one of another project.
            self.guessed.insert(new.clone());
            self.correct_guess(new);
        }
        // Nobody misses a session in which nothing was said. The dialog that led
        // away from it may still be open there.
        if self.items.get(old).is_some_and(|item| item.unused) {
            self.stop(old, true);
        }
        self.refresh();
    }
}

/// The machine and the ID of the session at `address`, if it is one of `station`.
fn named(station: &Station, address: &str) -> Option<(String, String)> {
    let id = address.strip_prefix(&station.machine.address(""))?;
    let is_there = !id.is_empty() && !id.contains('/');
    is_there.then(|| (station.machine.name.clone(), id.to_owned()))
}
