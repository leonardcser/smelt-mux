//! Starts agents and terminals, and brings them back. One shows from the first moment, under a key of
//! its own until its source knows it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::life::Life;
use super::space::{Direction, Key, Pane, Project, Space};
use super::state::now_ms;
use super::{App, Msg};
use crate::config::Checkout;
use crate::places;
use crate::source::{Item, Kind, New, Size};

/// Starts the ID of one that has none yet.
const STARTING: &str = "starting-";

/// Starts something in its size, if that is known.
pub type Launch = Box<dyn FnOnce(Option<Size>) + Send>;

/// What to start, and where.
#[derive(Clone, Debug)]
pub struct Beginning {
    cwd: String,
    checkout: Checkout,
    /// Of its plan, if it has one.
    key: Option<String>,
    since: Instant,
}

/// Where something that starts shows.
#[derive(Clone, Debug)]
pub enum Spot {
    Beside(Key, Direction),
    Window {
        project: Project,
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
        let source = feed.source.name().to_owned();
        let name = feed.source.unnamed().to_owned();
        let plan = feed.source.plan(Box::new(self.events()));
        self.started_count += 1;
        let key = Key {
            machine: machine.to_owned(),
            source,
            id: match &plan {
                Some(plan) => plan.id.clone(),
                None => format!("{STARTING}{}", self.started_count),
            },
        };
        self.place_new(&key, &cwd, name, spot);
        let beginning = Beginning {
            cwd,
            checkout,
            key: plan.as_ref().map(|plan| plan.key.clone()),
            since: Instant::now(),
        };
        if let Some(plan) = plan {
            self.views.insert(key.clone(), plan.terminal);
        }
        self.begin(&key, beginning);
        self.open(&key);
        self.refresh();
    }

    /// Starts what has a place, as soon as it is known in which size it shows.
    fn begin(&mut self, key: &Key, beginning: Beginning) {
        let Some(station) = self.station(&key.machine) else {
            return;
        };
        let Some(feed) = self.feed(key) else { return };
        let (source, there) = (Arc::clone(&feed.source), station.machine.clone());
        let name = source.unnamed().to_owned();
        let (tell, events) = (self.tell.clone(), Box::new(self.events()));
        self.expect(key, &beginning.cwd, beginning.checkout, name);
        let known = beginning.clone();
        let named = key.clone();
        let Beginning {
            cwd,
            checkout,
            key: planned,
            ..
        } = beginning;
        let launch = move |size| {
            tokio::spawn(async move {
                let start = async {
                    let cwd = match checkout {
                        Checkout::Selected => cwd,
                        Checkout::Main => places::main_checkout_of(&there, &cwd).await?,
                    };
                    Ok((source.start(planned, &cwd, size, events).await?, cwd))
                };
                let result = start.await;
                let _ = tell.send(Msg::Started(named, result));
            });
        };
        self.lives.begin(key, known, Box::new(launch));
    }

    /// Puts an agent that comes in the list, like its source will tell of it.
    pub fn expect(&mut self, key: &Key, cwd: &str, checkout: Checkout, name: String) {
        if !self.is_agent(key) || self.items.contains_key(key) {
            return;
        }
        let mut spaces = self.saved.spaces.iter();
        let space = spaces.find(|space| space.position(key).is_some());
        let project = match space {
            Some(space) => space.project.name.clone(),
            None => self.guess_project(&key.machine, cwd),
        };
        let there = self
            .items
            .iter()
            .filter(|(it, _)| it.machine == key.machine);
        let mut there = there.map(|(_, item)| item);
        let other = match checkout {
            Checkout::Selected => there.find(|item| item.cwd == cwd),
            Checkout::Main => there.find(|it| it.project == project && it.worktree.is_empty()),
        };
        let of_other = |value: fn(&Item) -> &String| other.map(value).cloned().unwrap_or_default();
        let now = now_ms();
        let item = Item {
            id: key.id.clone(),
            name,
            project,
            cwd: cwd.to_owned(),
            branch: of_other(|item| &item.branch),
            worktree: of_other(|item| &item.worktree),
            since_ms: now,
            created_at_ms: now,
            unused: true,
            ..Item::default()
        };
        self.lives.change(key, |life| life.expected = Some(item));
    }

    /// How long it takes already to start one that shows nothing until then.
    pub fn starts_for(&self, key: &Key) -> Option<Duration> {
        let beginning = self.lives.get(key)?.beginning()?;
        let shows = self.views.get(key).is_some();
        (!shows).then(|| beginning.since.elapsed())
    }

    /// Starts again what failed to. False when nothing did.
    pub fn begin_again(&mut self, key: &Key) -> bool {
        let Some(beginning) = self.lives.unstarted(key).cloned() else {
            return false;
        };
        let since = Instant::now();
        self.begin(key, Beginning { since, ..beginning });
        true
    }

    /// Starts what has a place now, in its size if it is in view.
    pub fn launch(&mut self, shown: &[(Key, Size)]) {
        self.lives.launch(|key| {
            let size = shown.iter().find(|(shown, _)| shown == key);
            size.map(|(_, size)| *size)
        });
    }

    fn place_new(&mut self, key: &Key, cwd: &str, name: String, spot: Spot) {
        let pane = Pane {
            key: key.clone(),
            resume: None,
            cwd: cwd.to_owned(),
            name,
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
            self.lives.change(key, |life| life.guessed = true);
            Project {
                machine: key.machine.clone(),
                name: self.guess_project(&key.machine, cwd),
            }
        });
        self.place(project, pane, at_end);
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
            space.project.machine == machine && (space.dir == cwd || has_pane)
        };
        if let Some(space) = self.saved.spaces.iter().find(is_there) {
            return space.project.name.clone();
        }
        let name = cwd.trim_end_matches('/').rsplit('/').next();
        name.unwrap_or_default().to_owned()
    }

    /// It has an ID and a directory now, or failed to start.
    pub fn started(&mut self, key: &Key, result: Result<(New, String), String>) {
        let is_open = self.panes().any(|pane| pane.key == *key);
        match result {
            // What was typed there is worth another try.
            Err(error) if is_open => self.lives.not_started(key, error),
            Err(error) => {
                self.lives.did_not_come(key);
                self.drop_view(key);
                self.message = Some(format!("{}: {error}", key.machine));
            }
            Ok((New { id, terminal }, cwd)) => {
                let new = Key { id, ..key.clone() };
                self.came(key, &new);
                if is_open {
                    if let Some(terminal) = terminal {
                        self.views.insert(new.clone(), terminal);
                    }
                    if let Some(pane) = self.pane_mut(&new) {
                        pane.cwd = cwd;
                    }
                    self.correct_guess(&new);
                } else {
                    // Its pane was closed, which ends it.
                    self.stop(&new, true);
                }
            }
        }
        self.adopt();
        self.refresh();
    }

    pub fn revive(&mut self, key: &Key, cwd: String) {
        let Some(feed) = self.feed(key) else { return };
        let (source, tell, key) = (Arc::clone(&feed.source), self.tell.clone(), key.clone());
        self.lives.revive(&key);
        tokio::spawn(async move {
            let result = source.revive(&key.id, &cwd).await;
            let _ = tell.send(Msg::Revived(key, result));
        });
    }

    pub fn revived(&mut self, key: &Key, result: Result<String, String>) {
        // A concurrent resume may have won before our reply arrived.
        let has_won = self.items.contains_key(key) && self.is_agent(key);
        match result {
            Err(error) if !has_won => {
                self.lives.did_not_come(key);
                if self.window_of(key).is_some() || self.saved.agent(key).is_some() {
                    self.lives.change(key, |life| life.failed = Some(error));
                } else {
                    self.message = Some(format!("{}: {error}", key.machine));
                }
            }
            result => {
                let id = result.unwrap_or_else(|_| key.id.clone());
                let new = Key { id, ..key.clone() };
                if new != *key {
                    self.saved.forget(key);
                }
                self.came(key, &new);
                self.views.remove(key);
                // The user ended it before it was back.
                if self.ends(&new) {
                    self.stop(&new, true);
                }
            }
        }
        self.adopt();
        self.refresh();
    }

    /// What was to run as `old` runs as `new`, which shows wherever that was.
    pub fn came(&mut self, old: &Key, new: &Key) {
        self.lives.settle(old);
        self.rename(old, new);
        if !self.items.contains_key(new) {
            self.lives.runs(new);
        }
    }

    pub fn sleeping(&self, key: &Key) -> bool {
        !self.items.contains_key(key)
            && self.lives.get(key).is_none_or(Life::is_asleep)
            && (self.saved.agent(key).is_some() || self.window_of(key).is_some())
    }

    /// Moves one to its project once that is known, if it is another one than
    /// it seemed.
    pub fn correct_guess(&mut self, key: &Key) {
        let is_told = self.items.contains_key(key);
        if is_told
            && self
                .lives
                .change(key, |life| std::mem::take(&mut life.guessed))
        {
            self.move_to_project(key);
        }
    }

    /// Moves the window of an agent or a terminal to the project it works in, or
    /// only its pane if the window has others. Who looks at it goes along.
    pub fn move_to_project(&mut self, key: &Key) {
        let Some(item) = self.items.get(key).cloned() else {
            return;
        };
        let home = self.home(key).clone();
        let mut spaces = self.saved.spaces.iter();
        let Some(at) = spaces.position(|space| space.position(&home).is_some()) else {
            return;
        };
        let space = &mut self.saved.spaces[at];
        if space.project.has(&home, &item) {
            return;
        }
        let is_focus = space.window().is_some_and(|window| window.focus == home);
        let Some(mut window) = space.take(&home) else {
            return;
        };
        for pane in window.panes.all_mut() {
            pane.cwd.clone_from(&item.cwd);
        }
        let in_front = is_focus && at + 1 == self.saved.spaces.len();
        self.saved.spaces.retain(|space| !space.windows.is_empty());
        let at = self.place(Project::of(&home, &item), window, true);
        if in_front {
            let mut space = self.saved.spaces.remove(at);
            if let Some(window) = space.position(&home) {
                space.select(window);
            }
            self.saved.spaces.push(space);
        }
    }
}

/// Whether it had no ID when the app remembered it.
pub fn was_starting(key: &Key) -> bool {
    key.id.starts_with(STARTING)
}
