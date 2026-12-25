//! Starts agents and terminals. One shows from the first moment, under a key of
//! its own until its source knows it.

use std::sync::Arc;

use crossterm::event::Event;

use super::keys::Checkout;
use super::space::{Direction, Key, Pane, Space};
use super::{App, Msg};
use crate::places;
use crate::source::{Kind, New, Size};

/// Starts the ID of one that has none yet.
const STARTING: &str = "starting-";

/// Starts something in its size, if that is known.
pub type Launch = Box<dyn FnOnce(Option<Size>) + Send>;

/// Where something that starts shows.
#[derive(Clone, Debug)]
pub enum Spot {
    Beside(Key, Direction),
    Window {
        project: String,
        at_end: bool,
    },
    /// In a window of the project it is in.
    Own,
}

impl App {
    /// Starts something of `kind` in a directory, or in the main checkout of
    /// the repository there, and shows it.
    pub fn start(
        &mut self,
        kind: Kind,
        machine: &str,
        (cwd, checkout): (String, Checkout),
        spot: Spot,
    ) {
        let Some(station) = self.station(machine) else {
            self.message = Some(format!("{machine} is not in the config"));
            return;
        };
        let mut feeds = station.feeds.iter();
        let Some(feed) = feeds.find(|feed| feed.source.kind() == kind) else {
            return;
        };
        let source = Arc::clone(&feed.source);
        let there = station.machine.clone();
        self.started_count += 1;
        let key = Key {
            machine: machine.to_owned(),
            source: source.name().to_owned(),
            id: format!("{STARTING}{}", self.started_count),
        };
        self.starting.insert(key.clone());
        self.place_new(&key, &cwd, spot);
        self.open(&key);
        self.refresh();

        let (tell, events) = (self.tell.clone(), Box::new(self.events()));
        let named = key.clone();
        let launch = move |size| {
            tokio::spawn(async move {
                let start = async {
                    let cwd = match checkout {
                        Checkout::Selected => cwd,
                        Checkout::Main => places::main_checkout_of(&there, &cwd).await?,
                    };
                    Ok((source.start(&cwd, size, events).await?, cwd))
                };
                let result = start.await;
                let _ = tell.send(Msg::Started(key, result));
            });
        };
        self.launches.insert(named, Box::new(launch));
    }

    /// Starts what has a place now, in its size if it is in view.
    pub fn launch(&mut self, shown: &[(Key, Size)]) {
        for (key, launch) in self.launches.drain() {
            let size = shown.iter().find(|(shown, _)| *shown == key);
            launch(size.map(|(_, size)| *size));
        }
    }

    fn place_new(&mut self, key: &Key, cwd: &str, spot: Spot) {
        let pane = Pane {
            key: key.clone(),
            cwd: cwd.to_owned(),
            name: String::new(),
        };
        let (project, at_end) = match spot {
            Spot::Beside(beside, direction) => {
                let mut spaces = self.saved.spaces.iter_mut();
                let shown = spaces.find_map(|space| {
                    let window = space.position(&beside)?;
                    Some(&mut space.windows[window])
                });
                if let Some(window) = shown {
                    window.focus = beside;
                    window.split(direction.axis(), pane);
                    return;
                }
                (None, true)
            }
            Spot::Window { project, at_end } => (Some(project), at_end),
            Spot::Own => (None, true),
        };
        let project = project.unwrap_or_else(|| {
            self.guessed.insert(key.clone());
            self.guess_project(&key.machine, cwd)
        });
        self.add_pane(&project, pane, at_end);
    }

    /// The project that a directory is most likely in.
    fn guess_project(&self, machine: &str, cwd: &str) -> String {
        let mut items = self.items.iter();
        let same = items.find(|(key, item)| key.machine == machine && item.cwd == cwd);
        if let Some((_, item)) = same {
            return item.project.clone();
        }
        let is_there = |space: &&Space| {
            let has_pane = space.panes().any(|pane| pane.cwd == cwd);
            space.machine == machine && (space.dir == cwd || has_pane)
        };
        if let Some(space) = self.saved.spaces.iter().find(is_there) {
            return space.project.clone();
        }
        let name = cwd.trim_end_matches('/').rsplit('/').next();
        name.unwrap_or_default().to_owned()
    }

    /// It has an ID and a directory now, or failed to start.
    pub fn started(&mut self, key: &Key, result: Result<(New, String), String>) {
        self.starting.remove(key);
        let typed = self.typed.remove(key);
        let guessed = self.guessed.remove(key);
        let is_open = self.panes().any(|pane| pane.key == *key);
        match result {
            Err(error) => {
                self.message = Some(format!("{}: {error}", key.machine));
                self.drop_pane(key);
            }
            Ok((New { id, name, terminal }, cwd)) => {
                let new = Key { id, ..key.clone() };
                if !self.items.contains_key(&new) {
                    self.fresh.insert(new.clone());
                }
                if is_open {
                    self.rename(key, &new);
                    if let Some(terminal) = terminal {
                        self.views.insert(new.clone(), terminal);
                    }
                    for pane in self.saved.spaces.iter_mut().flat_map(Space::panes_mut) {
                        if pane.key == new {
                            pane.cwd.clone_from(&cwd);
                            pane.name.clone_from(&name);
                        }
                    }
                    if guessed {
                        self.guessed.insert(new.clone());
                    }
                    self.typed.extend(typed.map(|typed| (new.clone(), typed)));
                    self.correct_guess(&new);
                } else if self.kind(&new) == Some(Kind::Terminal) {
                    // Its pane was closed, which ends a terminal.
                    self.stop(&new, true);
                }
            }
        }
        for at in 0..self.stations.len() {
            for feed in 0..self.stations[at].feeds.len() {
                self.adopt(at, feed);
            }
        }
        self.refresh();
    }

    /// Moves one to its project once that is known, if it is another one than
    /// it seemed.
    pub fn correct_guess(&mut self, key: &Key) {
        let Some(item) = self.items.get(key).cloned() else {
            return;
        };
        if !self.guessed.remove(key) {
            return;
        }
        let mut spaces = self.saved.spaces.iter();
        let Some(at) = spaces.position(|space| space.position(key).is_some()) else {
            return;
        };
        let space = &self.saved.spaces[at];
        if space.is(&key.machine, &item.project) {
            return;
        }
        let in_front = at + 1 == self.saved.spaces.len()
            && space.window().is_some_and(|window| window.focus == *key);
        self.saved.spaces[at].remove(key);
        self.saved.spaces.retain(|space| !space.windows.is_empty());
        if let Some(at) = self.add_window(key)
            && in_front
        {
            let mut space = self.saved.spaces.remove(at);
            if let Some(window) = space.position(key) {
                space.select(window);
            }
            self.saved.spaces.push(space);
        }
    }

    /// Keeps what is typed into one that shows nothing yet, for when it does.
    /// False when it has nothing to wait for.
    pub fn type_ahead(&mut self, key: &Key, event: Event) -> bool {
        let is_blank = self.views.get(key).is_some_and(|view| view.is_blank());
        let waits = is_blank || self.starting.contains(key) || self.reviving.contains(key);
        if waits {
            self.typed.entry(key.clone()).or_default().push(event);
        }
        waits
    }

    /// Types what waited for a program to show something.
    pub fn catch_up(&mut self) {
        let views = &self.views;
        self.typed.retain(|key, events| {
            let Some(view) = views.get(key).filter(|view| !view.is_blank()) else {
                return true;
            };
            for event in events.drain(..) {
                match event {
                    Event::Key(key) => view.terminal().key(key),
                    Event::Paste(text) => view.terminal().paste(&text),
                    _ => {}
                }
            }
            false
        });
    }
}

/// Whether it had no ID when the app remembered it.
pub fn was_starting(key: &Key) -> bool {
    key.id.starts_with(STARTING)
}
