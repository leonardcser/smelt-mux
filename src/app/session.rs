//! What shows an agent. It is a pane of its own, or the terminal that someone
//! typed `smelt` in. Such a terminal and its agent are one thing.

use super::keys::Checkout;
use super::space::{Key, Pane};
use super::{App, Space, Station};
use crate::source::Kind;

impl App {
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

    /// Notices the previews whose user went to another session. The pane goes with
    /// them, unless that session has one already.
    pub fn follow(&mut self) {
        let panes = self.panes().filter_map(|pane| {
            let address = self.views.get(&pane.key)?.terminal().session()?;
            let machine = &self.station(&pane.key.machine)?.machine;
            if address == machine.address(&pane.key.id) {
                return None;
            }
            let mut stations = self.stations.iter();
            let (machine, id) = stations.find_map(|station| named(station, &address))?;
            let new = Key {
                machine,
                id,
                ..pane.key.clone()
            };
            Some((pane.key.clone(), new))
        });
        for (old, new) in panes.collect::<Vec<_>>() {
            self.go_along(&old, &new);
        }
    }

    fn go_along(&mut self, old: &Key, new: &Key) {
        let home = self.home(new).clone();
        if self.window_of(&home).is_some() {
            self.turn_to(&home);
            self.drop_pane(old);
        } else {
            self.views.rename(old, new);
            self.rename(old, new);
            let known = self.items.get(new);
            let known = known.map(|item| (item.cwd.clone(), item.label()));
            let unnamed = self.feed(new).map_or("", |feed| feed.source.unnamed());
            if let Some(pane) = self.pane_mut(new) {
                let cwd = pane.cwd.clone();
                (pane.cwd, pane.name) = known.unwrap_or((cwd, unnamed.to_owned()));
            }
            if !self.items.contains_key(new) {
                self.fresh.insert(new.clone());
                let pane = self.panes().find(|pane| pane.key == *new);
                if let Some(Pane { cwd, name, .. }) = pane.cloned() {
                    self.expect(new, &cwd, Checkout::Selected, name);
                }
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
