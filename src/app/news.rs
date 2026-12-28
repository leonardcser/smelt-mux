//! What the machines and their sources tell.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::changes::Change;
use super::space::{Key, Space};
use super::{App, Link};
use crate::history::KEPT_MS;
use crate::monitor::About;
use crate::open::Request;
use crate::source::{Item, Kind, News};

impl App {
    pub fn hear(&mut self, machine: usize, about: About) {
        let station = &mut self.stations[machine];
        match about {
            About::Now(load, home, builds) => {
                (station.load, station.home) = (Some(load), home);
                station.builds = Some(builds);
                if let Some((at, path)) = self.awaited.take_if(|(at, _)| *at == machine) {
                    self.open_directory(at, path);
                }
            }
            About::Past(samples) => {
                let past = &mut station.past;
                let last_ms = past.last().map_or(0, |sample| sample.at_ms);
                past.extend(samples.iter().filter(|sample| sample.at_ms > last_ms));
                let end_ms = past.last().map_or(0, |sample| sample.at_ms);
                past.retain(|sample| sample.at_ms + KEPT_MS >= end_ms);
            }
            About::Request(Request::Open(place)) => {
                self.pending_focus = None;
                self.open_place(machine, &place);
            }
            About::Request(Request::Focus(id)) => {
                let key = Key {
                    machine: station.machine.name.clone(),
                    source: "terminal".into(),
                    id,
                };
                self.awaited = None;
                self.pending_focus = None;
                if self.items.contains_key(&key) {
                    self.open(&key);
                } else {
                    self.pending_focus = Some(key);
                }
            }
            About::Latency(ms) => station.latency_ms = ms,
            About::Lost => {
                station.load = None;
                station.latency_ms = None;
            }
        }
    }

    pub fn learn(&mut self, machine: usize, feed: usize, news: News) {
        let station = &mut self.stations[machine];
        let items = match news {
            News::Lost(error) => {
                station.feeds[feed].link = Link::Down(error);
                return;
            }
            News::Items(items) => items,
        };
        let name = station.machine.name.clone();
        let source = station.feeds[feed].source.name();
        let terminals = station.feeds[feed].source.kind() == Kind::Terminal;
        let was = std::mem::replace(&mut station.feeds[feed].link, Link::Up);
        let is_ours = |key: &Key| key.machine == name && key.source == source;
        // Read session switches and shell exits before removing their views.
        self.follow();
        self.drop_ended();

        let told: BTreeMap<Key, Item> = items
            .into_iter()
            .map(|item| {
                let key = Key {
                    machine: name.clone(),
                    source: source.to_owned(),
                    id: item.id.clone(),
                };
                (key, item)
            })
            .collect();
        let gone = self.items.keys().filter(|key| is_ours(key));
        let gone = gone.filter(|key| !told.contains_key(key));
        for key in gone.cloned().collect::<Vec<_>>() {
            self.drop_gone(&key);
        }
        // The first that a source tells has all that run.
        let is_all = |key: &Key| was != Link::Up && is_ours(key);
        self.lives.told(|key| told.contains_key(key), is_all);
        for (key, item) in &told {
            self.compare(key, item);
        }
        let panes: HashSet<_> = self.panes().map(|pane| pane.key.clone()).collect();
        let expected = self.lives.those(|life| life.expected.is_some());
        self.saved.keep(&name, source, |id| {
            let is = |key: &Key| is_ours(key) && key.id == id;
            let stopped = self.done.iter().filter_map(Change::closed);
            let mut known = told.keys().chain(&panes).chain(stopped);
            known.any(is) || expected.iter().any(is)
        });
        let before = |key| self.items.get(key).map(|item| &item.project);
        let moved = told.iter().filter(|(key, item)| {
            self.is_agent(key) && before(key).is_none_or(|before| *before != item.project)
        });
        let moved: Vec<_> = moved.map(|(key, _)| key.clone()).collect();
        self.items.extend(told);
        for key in &moved {
            self.move_to_project(key);
        }
        for key in &self.lives.those(|life| life.guessed) {
            self.correct_guess(key);
        }
        self.adopt();
        self.link();
        if terminals {
            self.restore_hosts(&name);
        }
        self.find_starters();
        self.update_panes();
        self.refresh();
        if let Some(key) = self.pending_focus.take_if(|key| is_ours(key))
            && self.items.contains_key(&key)
        {
            self.open(&key);
        }
    }

    fn drop_gone(&mut self, key: &Key) {
        self.items.remove(key);
        self.lives.change(key, |life| life.stopping = None);
        // An empty inventory during shutdown is not a request to close.
        if !self.lives.is_reviving(key) {
            self.lives.change(key, |life| life.failed = None);
            self.drop_view(key);
        }
    }

    /// Remembers what is new in `item`.
    fn compare(&mut self, key: &Key, item: &Item) {
        let before = self.items.get(key);
        if before.is_none() {
            self.lives.change(key, |life| life.failed = None);
        }
        if self.is_agent(key) && !item.unused && !self.ends(key) && before != Some(item) {
            self.unsaved |= self.saved.remember(key, item);
        }
        if let Some(before) = before {
            self.unsaved |= self.saved.stay_parked(key, before, item);
            // A different foreground process confirms the terminal moved on.
            let processes = before.process.zip(item.process);
            if self.kind(key) == Some(Kind::Terminal)
                && processes.is_some_and(|(old, new)| old != new)
                && let Some(pane) = self.pane_mut(key)
            {
                self.unsaved |= pane.resume.take().is_some();
            }
        }
        if item.watched {
            self.unsaved |= self.saved.see(key, item);
        }
    }

    /// Keep the last confirmed conversation if the agent feed disappears first.
    pub fn update_panes(&mut self) {
        let shown: HashMap<_, _> = self
            .homes
            .iter()
            .map(|(agent, home)| (home, agent))
            .collect();
        for pane in self.saved.spaces.iter_mut().flat_map(Space::panes_mut) {
            let subject = shown.get(&pane.key).copied().unwrap_or(&pane.key);
            let Some(item) = self.items.get(subject) else {
                continue;
            };
            if subject != &pane.key
                && !item.unused
                && !self.lives.is_stopping(subject)
                && pane.resume.as_ref() != Some(subject)
            {
                pane.resume = Some(subject.clone());
                self.unsaved = true;
            }
            let name = item.label();
            if pane.name != name {
                pane.name = name;
                self.unsaved = true;
            }
            if !item.cwd.is_empty() && pane.cwd != item.cwd {
                pane.cwd.clone_from(&item.cwd);
                self.unsaved = true;
            }
        }
    }
}
