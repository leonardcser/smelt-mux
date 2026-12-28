//! Shows the agents and terminals of all machines in one terminal.
//!
//! [`App`] is what it knows and how that changes. `input` turns keys and the
//! mouse into changes, `draw` shows the result, and `run` ties them to the
//! terminal and to the machines.

mod changes;
mod draw;
mod finder;
mod history;
mod input;
mod keys;
mod question;
mod rows;
mod run;
mod session;
mod space;
mod start;
mod state;
mod tabs;
#[cfg(test)]
mod tests;
mod tree;
mod typing;
mod usage;
mod views;
mod visits;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::Event;
use smelt_control::{Program, UsageGroup, UsageQuery};
use smelt_pty::{Exit, Terminal};
use smelt_style::style::Color;
use smelt_term::layout::{Axis, SplitResizeMode, SplitSize};
use smelt_term::{HitRegistry, ResolvedLayout, Split, SplitOptions};
use tokio::sync::mpsc::UnboundedSender;

use crate::config::{Checkout, Config, Find};
use crate::history::{KEPT_MS, Sample};
use crate::load::Load;
use crate::machine::{Machine, OFFLINE};
use crate::places;
use crate::report::Builds;
use crate::source::{Item, Kind, New, News, Past, Source, sources};

use changes::Change;
use finder::{Finder, Place};
use keys::{Job, Keymap, Stroke};
use question::Question;
use rows::{Entry, Row, Section, Tab, Twig};
use space::{Key, Pane, Space, Window};
use start::{Beginning, Launch, Spot};
use state::{Marked, Saved};
use tabs::Spotted;
use typing::Upload;
use usage::{Measure, Period, Span, Usage};
use views::{Fate, Views};

pub use run::run;

/// How long a row is selected before its program shows, so going through the
/// list does not start one for each.
const REST: Duration = Duration::from_millis(80);
/// How many programs run ahead for what may be in view next.
const NEAR: usize = 4;
/// How long something is in front before a shell gets ready in its directory, so
/// going past many does not start one for each.
const STAY: Duration = Duration::from_millis(500);
/// How long one may take to start before it says what it waits for.
const SLOW: Duration = Duration::from_secs(1);
/// How often to look whether a program shows something.
const LOOK: Duration = Duration::from_millis(8);
/// How long the user is away before a new version of the app takes over.
const AWAY: Duration = Duration::from_secs(60);

/// The colors of the names of other machines, in the order of the config.
const COLORS: [Color; 6] = [
    Color::Cyan,
    Color::Magenta,
    Color::Blue,
    Color::Yellow,
    Color::Green,
    Color::Red,
];

/// How the app ended.
pub enum End {
    Done,
    /// Another version is installed, which goes on with this screen.
    Replaced(Screen),
}

/// Something happened outside the app.
pub enum Msg {
    Input(Event),
    InputEnded(std::io::Error),
    News {
        machine: usize,
        feed: usize,
        news: News,
    },
    View(smelt_pty::Event),
    /// Its ID and its directory.
    Started(Key, Result<(New, String), String>),
    Revived(Key, Result<String, String>),
    /// Whether it had to stop whatever it did, and why it did not.
    Stopped(Key, bool, Result<(), String>),
    /// The agents that a feed of a machine can bring back.
    Past(usize, usize, Vec<Past>),
    /// Those in which this text was said.
    Said(String, Vec<Key>),
    /// What to paste for the files that this upload took.
    Uploaded(tokio::task::Id, Result<String, String>),
    Usage(usize, UsageQuery, Result<Vec<UsageGroup>, String>),
    Places(usize, Vec<String>),
    /// Something that the user should know.
    Say(String),
    /// The main checkout there, to do something in.
    Main(usize, Job, Result<String, String>),
}

/// A machine and what the app knows about it.
pub struct Station {
    pub machine: Machine,
    /// Of its name. This machine goes without one.
    pub color: Option<Color>,
    pub load: Option<Load>,
    /// Oldest first.
    pub past: Vec<Sample>,
    pub feeds: Vec<Feed>,
    /// What is installed there, once it said so.
    builds: Option<Builds>,
    home: String,
    places: Vec<String>,
}

impl Station {
    /// Whether nobody can reach it now, which is no fault of anything.
    pub fn is_offline(&self) -> bool {
        self.errors().any(|error| error == OFFLINE)
    }

    /// Whether nothing is known of it yet.
    pub fn is_connecting(&self) -> bool {
        self.load.is_none() && self.feeds.iter().all(|feed| feed.link == Link::Waiting)
    }

    /// Why it cannot tell what runs there.
    pub fn trouble(&self) -> Option<&str> {
        self.errors().next().filter(|_| !self.is_offline())
    }

    fn errors(&self) -> impl Iterator<Item = &str> {
        self.feeds.iter().filter_map(|feed| match &feed.link {
            Link::Down(error) => Some(&**error),
            _ => None,
        })
    }
}

pub struct Feed {
    source: Arc<dyn Source>,
    pub link: Link,
}

/// Whether a source tells what runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    Waiting,
    Up,
    Down(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Screen {
    /// The active window of the project used last.
    Front,
    List,
}

/// A line of text that a command asks for.
pub struct Prompt {
    pub ask: Ask,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    WindowName,
    WindowNumber,
}

/// A command that covers everything until it ends.
pub struct Popup {
    pub terminal: Terminal,
    pub title: String,
}

/// Looking back in a terminal, to copy from it.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub column: u16,
    pub row: u16,
    pub selecting: bool,
}

/// What is under the pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hit {
    Tab(Tab),
    /// The sidebar, where it has no row to click.
    Sidebar,
    Row(usize),
    /// Folds or unfolds what is below an agent.
    Fold(Key),
    Found(usize),
    Window(usize),
    Pane(Key),
    Popup,
    Period(Period),
    Measure(Measure),
    Span(Span),
    /// A bar of the usage page.
    Day(u64),
    /// A part of the time that the load is known for, by its start.
    Time(u64),
}

pub struct App {
    pub stations: Vec<Station>,
    pub keys: Keymap,
    pub saved: Saved,
    pub items: BTreeMap<Key, Item>,
    /// The agents of before, some of which may run.
    past: BTreeMap<Key, Past>,
    pub views: Views,
    pub usage: Usage,
    pub period: Period,
    pub measure: Measure,
    /// How far back the load shows.
    pub span: Span,

    pub screen: Screen,
    pub tab: Tab,
    pub rows: Vec<Row>,
    pub cursor: usize,
    /// The first row in view.
    pub top: usize,
    /// The other end of a selection of several rows.
    pub anchor: Option<usize>,
    /// What the row at the cursor shows. The places of windows change.
    rested: Option<Spotted>,
    /// What the user was at when they last went to another tab.
    at: Option<Spotted>,
    /// What was selected in each tab.
    left: HashMap<Tab, Spotted>,
    /// The row that was selected in this tab when it came up.
    landed: Option<Row>,
    pub sidebar: Split,
    /// The section that the cursor is in. The others are closed.
    section: Option<Section>,
    moved: Instant,
    /// Keys go to the preview.
    pub typing: bool,

    pub finder: Option<Finder>,
    pub prompt: Option<Prompt>,
    pub question: Option<Question>,
    pub popup: Option<Popup>,
    pub reading: Option<Reading>,
    pub help: bool,
    /// The keys of a binding so far.
    pub strokes: Vec<Stroke>,
    /// How often to do the next one.
    pub count: Option<u32>,
    /// Until when the prefix still counts after a key that may repeat.
    repeat: Option<Instant>,
    /// Shows until the next key.
    pub message: Option<String>,

    /// Where things were in the last frame.
    pub layout: ResolvedLayout,
    pub hits: HitRegistry<Hit>,
    /// What of the usage page is under the pointer.
    pub hovered: Option<Hit>,
    pointer: input::Pointer,
    hold: input::Hold,

    /// Started here, and not told by their source yet.
    fresh: HashSet<Key>,
    /// What the source of agents that come will likely tell. They are in the list
    /// from the start.
    expected: BTreeMap<Key, Item>,
    /// They have a place already, and do not run yet.
    starting: HashMap<Key, Beginning>,
    /// They failed to start, and still have their place.
    unstarted: HashMap<Key, Beginning>,
    /// The machine and directory in front, and since when.
    stay: Option<((String, String), Instant)>,
    /// They start once it is known in which size they show.
    launches: HashMap<Key, Launch>,
    /// How many started so far.
    started_count: usize,
    /// In the project that seemed right, until their source tells which it is.
    guessed: HashSet<Key>,
    /// What was typed into those that are not ready for it.
    typed: HashMap<Key, Vec<Event>>,
    uploads: Vec<Upload>,
    /// A directory to show once its machine answers.
    awaited: Option<(usize, String)>,
    /// Focus changes can wake a pane. Redrawing the same pane cannot.
    last_focus: Option<Key>,
    reviving: HashSet<Key>,
    /// The windows they were in.
    stopping: HashMap<Key, Option<usize>>,
    /// What the last key closed, if it was selected or had the focus, and where.
    closed: Option<(Key, Screen)>,
    /// The terminals that show agents, by agent.
    homes: BTreeMap<Key, Key>,
    /// The agents that started others, by the one they started.
    starters: BTreeMap<Key, Key>,
    /// How the agents in the list hang together.
    twigs: BTreeMap<Key, Twig>,
    /// Why some cannot show.
    pub failed: HashMap<Key, String>,
    /// To undo, the last one at the end.
    done: Vec<Change>,
    /// The marks to put back to redo.
    undone: Vec<Marked>,
    /// Text for the clipboard.
    copied: Vec<String>,

    /// The terminal around the app has the focus.
    focused: bool,
    /// When it lost it.
    left_at: Instant,
    /// Another version of the app is installed than the one that runs.
    pub is_old: bool,
    unsaved: bool,
    quit: bool,
    find: Find,
    tell: UnboundedSender<Msg>,
}

impl App {
    pub fn new(config: Config, mut saved: Saved, tell: UnboundedSender<Msg>) -> Result<Self> {
        saved.close_panes(start::was_starting);
        let keys = Keymap::new(&config)?;
        let here = Machine::here();
        let others: Vec<_> = config.others(&here).collect();
        let stations = std::iter::once(here).chain(others);
        let colors = std::iter::once(None).chain(COLORS.into_iter().cycle().map(Some));
        let stations = stations.zip(colors).map(|(machine, color)| Station {
            color,
            load: None,
            past: Vec::new(),
            feeds: sources(&machine)
                .into_iter()
                .map(|source| Feed {
                    source: source.into(),
                    link: Link::Waiting,
                })
                .collect(),
            builds: None,
            home: String::new(),
            places: Vec::new(),
            machine,
        });
        let sidebar = SplitOptions {
            size: SplitSize::Cells(saved.sidebar),
            minimum: [24, 20],
            resize_mode: SplitResizeMode::Cells,
            ..SplitOptions::default()
        };
        let screen = match saved.spaces.is_empty() {
            true => Screen::List,
            false => Screen::Front,
        };
        let mut app = Self {
            stations: stations.collect(),
            keys,
            saved,
            items: BTreeMap::new(),
            past: BTreeMap::new(),
            views: Views::default(),
            usage: Usage::default(),
            period: Period::Month,
            measure: Measure::Tokens,
            span: Span::Hour,
            screen,
            tab: Tab::Agents,
            rows: Vec::new(),
            cursor: 0,
            top: 0,
            anchor: None,
            rested: None,
            at: None,
            left: HashMap::new(),
            landed: None,
            sidebar: Split::new(Axis::Horizontal, sidebar),
            section: None,
            moved: Instant::now(),
            typing: false,
            finder: None,
            prompt: None,
            question: None,
            popup: None,
            reading: None,
            help: false,
            strokes: Vec::new(),
            count: None,
            repeat: None,
            message: None,
            layout: ResolvedLayout::default(),
            hits: HitRegistry::new(),
            hovered: None,
            pointer: input::Pointer::default(),
            hold: input::Hold::default(),
            fresh: HashSet::new(),
            expected: BTreeMap::new(),
            starting: HashMap::new(),
            unstarted: HashMap::new(),
            stay: None,
            launches: HashMap::new(),
            started_count: 0,
            guessed: HashSet::new(),
            typed: HashMap::new(),
            uploads: Vec::new(),
            awaited: None,
            last_focus: None,
            reviving: HashSet::new(),
            stopping: HashMap::new(),
            closed: None,
            homes: BTreeMap::new(),
            starters: BTreeMap::new(),
            twigs: BTreeMap::new(),
            failed: HashMap::new(),
            done: Vec::new(),
            undone: Vec::new(),
            copied: Vec::new(),
            focused: true,
            left_at: Instant::now(),
            is_old: false,
            unsaved: false,
            quit: false,
            find: config.find,
            tell,
        };
        app.restore_agents();
        Ok(app)
    }

    pub fn station(&self, name: &str) -> Option<&Station> {
        let mut stations = self.stations.iter();
        stations.find(|station| station.machine.name == name)
    }

    fn feed(&self, key: &Key) -> Option<&Feed> {
        let mut feeds = self.station(&key.machine)?.feeds.iter();
        feeds.find(|feed| feed.source.name() == key.source)
    }

    pub fn kind(&self, key: &Key) -> Option<Kind> {
        Some(self.feed(key)?.source.kind())
    }

    fn is_agent(&self, key: &Key) -> bool {
        self.kind(key) == Some(Kind::Agent)
    }

    fn item(&self, key: &Key) -> Option<&Item> {
        self.items
            .get(key)
            .or_else(|| self.expected.get(key))
            .or_else(|| self.saved.agent(key).map(|agent| &agent.item))
    }

    /// Live reports take precedence over starts and sleeping conversations.
    fn agents(&self) -> impl Iterator<Item = (&Key, &Item)> {
        let expected = self
            .expected
            .iter()
            .filter(|(key, _)| !self.items.contains_key(key));
        let sleeping = self
            .saved
            .agents()
            .filter(|agent| {
                !self.items.contains_key(&agent.key) && !self.expected.contains_key(&agent.key)
            })
            .map(|agent| (&agent.key, &agent.item));
        self.items
            .iter()
            .chain(expected)
            .chain(sleeping)
            .filter(|(key, _)| self.is_agent(key) && !self.ends(key))
    }

    fn sleeping(&self, key: &Key) -> bool {
        !self.items.contains_key(key)
            && !self.fresh.contains(key)
            && !self.reviving.contains(key)
            && !self.starting.contains_key(key)
            && !self.expected.contains_key(key)
            && !self.ends(key)
            && (self.saved.agent(key).is_some() || self.window_of(key).is_some())
    }

    /// Whether it is about to be gone, whatever its source still tells.
    fn ends(&self, key: &Key) -> bool {
        self.stopping.contains_key(key)
    }

    /// The machines that run other builds than this one, which may not understand
    /// each other.
    pub fn other_builds(&self) -> Vec<String> {
        let Some((here, others)) = self.stations.split_first() else {
            return Vec::new();
        };
        let Some(ours) = &here.builds else {
            return Vec::new();
        };
        let mut told = Vec::new();
        for station in others {
            let Some(theirs) = &station.builds else {
                continue;
            };
            for (program, theirs, ours) in [
                ("smelt-mux", &theirs.smelt_mux, &ours.smelt_mux),
                ("smelt", &theirs.smelt, &ours.smelt),
            ] {
                if theirs != ours && !theirs.is_empty() && !ours.is_empty() {
                    let name = &station.machine.name;
                    told.push(format!("{name} has {program} {theirs}, here is {ours}"));
                }
            }
        }
        told
    }

    fn machine_names(&self) -> Vec<&str> {
        let stations = self.stations.iter();
        stations.map(|station| &*station.machine.name).collect()
    }

    /// The project in front.
    pub fn space(&self) -> Option<&Space> {
        self.saved.spaces.last()
    }

    fn space_mut(&mut self) -> Option<&mut Space> {
        self.unsaved = true;
        self.saved.spaces.last_mut()
    }

    /// What keys and commands are for: the focused pane, or the selected row.
    pub fn target(&self) -> Option<Key> {
        match self.screen {
            Screen::Front => Some(self.space()?.window()?.focus.clone()),
            Screen::List => self.row_key(&self.selected_row()?),
        }
    }

    /// The row at the cursor of the finder, or else of the list. A directory
    /// has none.
    fn selected_row(&self) -> Option<Row> {
        let Some(finder) = &self.finder else {
            return self.rows.get(self.cursor).cloned();
        };
        match &finder.selected()?.place {
            Place::Agent(key) => Some(Row::Agent(key.clone())),
            Place::Space { machine, project } => {
                let mut spaces = self.saved.spaces.iter();
                let at = spaces.position(|space| space.is(machine, project))?;
                Some(Row::Space(at))
            }
            Place::Directory { .. } | Place::Past(_) => None,
        }
    }

    /// What a row previews.
    fn row_key(&self, row: &Row) -> Option<Key> {
        let window = match row {
            Row::Agent(key) => return Some(self.home(key).clone()),
            Row::Window(space, window) => &self.saved.spaces[*space].windows[*window],
            Row::Space(space) => self.saved.spaces[*space].window()?,
            _ => return None,
        };
        Some(window.focus.clone())
    }

    /// Where the keys go, if a program gets them.
    fn typing_into(&self) -> Option<Key> {
        let gets = self.screen == Screen::Front || self.typing;
        self.target().filter(|_| gets && self.finder.is_none())
    }

    /// Where an agent or a terminal works.
    fn cwd(&self, key: &Key) -> Option<&str> {
        if let Some(item) = self.item(self.subject(key)) {
            return Some(&item.cwd);
        }
        Some(&self.panes().find(|pane| pane.key == *key)?.cwd)
    }

    /// The machine and directory of what is selected or in front.
    fn directory(&self) -> Option<(String, String)> {
        if self.finder.is_some() {
            return self.found_directory();
        }
        let key = self.target().or_else(|| {
            let window = self.space()?.window()?;
            Some(window.focus.clone())
        });
        if let Some(key) = key {
            let cwd = self.cwd(&key)?.to_owned();
            return Some((key.machine, cwd));
        }
        let here = &self.stations[0].machine;
        let cwd = std::env::current_dir().ok()?;
        Some((here.name.clone(), cwd.display().to_string()))
    }
}

/// What the machines tell.
impl App {
    pub fn learn(&mut self, machine: usize, feed: usize, news: News) {
        let station = &mut self.stations[machine];
        let items = match news {
            News::Machine(load, home, builds) => {
                (station.load, station.home) = (Some(load), home);
                station.builds = Some(builds);
                if let Some((at, path)) = self.awaited.take_if(|(at, _)| *at == machine) {
                    self.open_directory(at, path);
                }
                return;
            }
            News::Past(samples) => {
                let past = &mut station.past;
                let last_ms = past.last().map_or(0, |sample| sample.at_ms);
                past.extend(samples.iter().filter(|sample| sample.at_ms > last_ms));
                let end_ms = past.last().map_or(0, |sample| sample.at_ms);
                past.retain(|sample| sample.at_ms + KEPT_MS >= end_ms);
                return;
            }
            News::Open(place) => {
                self.open_place(machine, &place);
                return;
            }
            News::Lost(error) => {
                station.feeds[feed].link = Link::Down(error);
                station.load = station.load.filter(|_| feed == 0);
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
        let gone: Vec<_> = gone
            .filter(|key| !told.contains_key(key))
            .cloned()
            .collect();
        for key in gone {
            self.items.remove(&key);
            self.stopping.remove(&key);
            // An empty inventory during shutdown is not a request to close.
            if !self.reviving.contains(&key) {
                self.failed.remove(&key);
                self.drop_view(&key);
            }
        }
        self.fresh.retain(|key| !told.contains_key(key));
        let reviving = &self.reviving;
        let starting = &self.starting;
        self.expected.retain(|key, _| {
            // What the source tells of one that comes back may be from before.
            let comes = reviving.contains(key) || starting.contains_key(key);
            // The first that it tells has all that run.
            comes || !told.contains_key(key) && (was == Link::Up || !is_ours(key))
        });
        for (key, item) in &told {
            if !self.items.contains_key(key) {
                self.failed.remove(key);
            }
            if self.is_agent(key)
                && !item.unused
                && !self.ends(key)
                && self.items.get(key) != Some(item)
            {
                self.unsaved |= self.saved.remember(key, item);
            }
            if let Some(before) = self.items.get(key) {
                self.unsaved |= self.saved.stay_parked(key, before, item);
                // A different foreground process confirms the terminal moved on.
                if terminals
                    && before
                        .process
                        .zip(item.process)
                        .is_some_and(|(old, new)| old != new)
                    && let Some(pane) = self.pane_mut(key)
                {
                    self.unsaved |= pane.resume.take().is_some();
                }
            }
            if item.watched {
                self.unsaved |= self.saved.see(key, item);
            }
        }
        let panes: HashSet<_> = self.panes().map(|pane| pane.key.clone()).collect();
        self.saved.keep(&name, source, |id| {
            let is = |key: &Key| is_ours(key) && key.id == id;
            let stopped = self.done.iter().filter_map(Change::closed);
            let known = told.keys().chain(&panes).chain(self.expected.keys());
            let mut known = known.chain(stopped);
            known.any(is)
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
        let guessed: Vec<_> = self.guessed.iter().cloned().collect();
        for key in &guessed {
            self.correct_guess(key);
        }
        self.adopt(machine, feed);
        self.link();
        if terminals {
            self.restore_hosts(&name);
        }
        self.find_starters();
        self.update_panes();
        self.refresh();
    }

    /// Keep the last confirmed conversation if the agent feed disappears first.
    fn update_panes(&mut self) {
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
                && !self.stopping.contains_key(subject)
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

    /// The window that shows something, among those of its project.
    fn window_of(&self, key: &Key) -> Option<usize> {
        let mut spaces = self.saved.spaces.iter();
        spaces.find_map(|space| space.position(key))
    }

    fn pane_mut(&mut self, key: &Key) -> Option<&mut Pane> {
        let mut panes = self.saved.spaces.iter_mut().flat_map(Space::panes_mut);
        panes.find(|pane| pane.key == *key)
    }

    pub fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.saved.spaces.iter().flat_map(Space::panes)
    }

    /// Gives every terminal of a feed a window, whoever started it.
    fn adopt(&mut self, machine: usize, feed: usize) {
        let station = &self.stations[machine];
        let feed = &station.feeds[feed];
        let is_ours =
            |key: &Key| key.machine == station.machine.name && key.source == feed.source.name();
        // One that starts gets its place when that is done.
        let starting = self.starting.keys().chain(&self.reviving).any(is_ours);
        if feed.source.kind() != Kind::Terminal || starting {
            return;
        }
        let shown: HashSet<_> = self.panes().map(|pane| &pane.key).collect();
        let new = self
            .items
            .keys()
            .filter(|key| is_ours(key) && !shown.contains(key) && !self.stopping.contains_key(key));
        for key in new.cloned().collect::<Vec<_>>() {
            self.add_window(&key);
        }
    }

    /// Adds a window with `key` to its project, and returns where that is.
    fn add_window(&mut self, key: &Key) -> Option<usize> {
        let item = self.item(key)?;
        let pane = Pane {
            key: key.clone(),
            resume: None,
            cwd: item.cwd.clone(),
            name: item.label(),
        };
        Some(self.place(&item.project.clone(), pane, true))
    }

    /// Adds a window to a project, and returns where that is.
    fn place(&mut self, project: &str, window: impl Into<Window>, at_end: bool) -> usize {
        let window = window.into();
        let machine = window.focus.machine.clone();
        let mut spaces = self.saved.spaces.iter();
        let known = spaces.position(|space| space.is(&machine, project));
        let at = known.unwrap_or_else(|| {
            // At the start, as the one at the end is in front.
            let pane = window.panes.find(&window.focus);
            let dir = pane.map_or("", |pane| &pane.cwd);
            let space = Space::new(&machine, project, dir);
            self.saved.spaces.insert(0, space);
            0
        });
        self.saved.spaces[at].add(window, at_end);
        self.unsaved = true;
        at
    }

    /// Shows `new` wherever `old` was.
    fn rename(&mut self, old: &Key, new: &Key) {
        for space in &mut self.saved.spaces {
            space.rename(old, new);
        }
        if let Some(typed) = self.typed.remove(old) {
            self.typed.insert(new.clone(), typed);
        }
        for upload in self.uploads.iter_mut().filter(|it| it.key == *old) {
            upload.key = new.clone();
        }
        if self.guessed.remove(old) {
            self.guessed.insert(new.clone());
        }
        if let Some(window) = self.stopping.remove(old) {
            self.stopping.insert(new.clone(), window);
        }
        if let Some(item) = self.expected.remove(old)
            && !self.items.contains_key(new)
        {
            self.expected.insert(new.clone(), item);
        }
        self.unsaved = true;
    }

    pub fn revived(&mut self, key: &Key, result: Result<String, String>) {
        self.reviving.remove(key);
        let id = match result {
            Ok(id) => id,
            // A concurrent resume may have won before our reply arrived.
            Err(_) if self.items.contains_key(key) && self.is_agent(key) => key.id.clone(),
            Err(error) => {
                self.expected.remove(key);
                self.stopping.remove(key);
                if self.window_of(key).is_some() || self.saved.agent(key).is_some() {
                    self.failed.insert(key.clone(), error);
                } else {
                    self.message = Some(format!("{}: {error}", key.machine));
                }
                self.refresh();
                return;
            }
        };
        let new = Key { id, ..key.clone() };
        if new != *key {
            self.saved.forget(key);
        }
        self.rename(key, &new);
        self.views.remove(key);
        if !self.items.contains_key(&new) {
            self.fresh.insert(new.clone());
        }
        // The user ended it before it was back.
        if self.stopping.contains_key(&new) {
            self.stop(&new, true);
        }
        self.refresh();
    }

    /// Closes the pane of something that ended, or that nobody wants to see.
    fn drop_pane(&mut self, key: &Key) {
        self.drop_view(key);
        self.close_pane(key);
    }

    /// Ends the program that shows something, with all that was typed there.
    fn drop_view(&mut self, key: &Key) {
        self.views.remove(key);
        self.typed.remove(key);
        self.cancel_upload(key);
    }

    fn close_pane(&mut self, key: &Key) {
        self.failed.remove(key);
        self.unstarted.remove(key);
        self.guessed.remove(key);
        self.expected.remove(key);
        self.saved.close_panes(|pane| pane == key);
        self.unsaved = true;
        if self.saved.spaces.is_empty() && self.screen == Screen::Front {
            self.show_list(Tab::Agents);
        }
    }

    /// A shell reports its own exit. A preview can exit successfully even when
    /// shutdown killed the agent, so its exit never closes the conversation.
    fn drop_ended(&mut self) {
        let shells = self.views.ended().filter(|(key, exit)| {
            matches!(exit, Exit::Code(_))
                && self.kind(key) == Some(Kind::Terminal)
                && !self.stays(key)
                && self.subject(key) == *key
                && !self
                    .panes()
                    .any(|pane| pane.key == **key && pane.resume.is_some())
        });
        let done: Vec<_> = shells.map(|(key, _)| key.clone()).collect();
        for key in &done {
            self.stopping.insert(key.clone(), None);
            self.drop_pane(key);
        }
        if !done.is_empty() {
            self.refresh();
        }
    }

    fn stays(&self, key: &Key) -> bool {
        self.items.get(key).is_some_and(|item| item.stays)
    }

    /// The rows of the list, with the sections that are open. `kept` show even
    /// where they are folded away.
    fn list_rows(&self, is_open: impl Fn(Section) -> bool, kept: &[Key]) -> Vec<Row> {
        match self.tab {
            Tab::Agents => self.agent_rows(is_open, kept),
            Tab::Projects => rows::spaces(&self.saved.spaces, &self.machine_names()),
            Tab::Usage => Vec::new(),
        }
    }

    fn agent_rows(&self, is_open: impl Fn(Section) -> bool, kept: &[Key]) -> Vec<Row> {
        let entries = self.agents().map(|(key, item)| Entry {
            key,
            item,
            section: self.section(key, item),
            parent: self.parent(key),
            rank: self.rank(key, item),
            folded: self.saved.is_folded(key),
            stands_out: self.stands_out(key, item) || kept.contains(key),
        });
        rows::agents(entries.collect(), &self.machine_names(), is_open)
    }

    /// The selected agents, which stay in view.
    fn kept(&self) -> Vec<Key> {
        let rows = self.rows.iter().enumerate();
        let rows = rows.filter(|(at, _)| self.is_selected(*at));
        rows.filter_map(|(_, row)| row.agent().cloned()).collect()
    }

    /// Orders the agents of a project like the panes that show them. Those without
    /// one come last, the oldest first.
    fn rank(&self, key: &Key, item: &Item) -> (bool, usize, u64) {
        let mut spaces = self.saved.spaces.iter();
        let space = spaces.find(|space| space.is(&key.machine, &item.project));
        let home = self.home(key);
        let at = space.and_then(|space| space.panes().position(|pane| pane.key == *home));
        (at.is_none(), at.unwrap_or(0), item.created_at_ms)
    }

    /// The rows that the cursor can go to, also in the closed sections.
    fn stops(&self) -> Vec<Row> {
        let mut rows = self.list_rows(|_| true, &self.kept());
        rows.retain(Row::is_selectable);
        rows
    }

    fn section_of(&self, row: &Row) -> Option<Section> {
        let Row::Agent(key) = row else { return None };
        self.section(key, self.item(key)?)
    }

    /// Puts the cursor on a row, and opens only the section it is in.
    fn rest_on(&mut self, row: Option<&Row>) {
        self.section = row.and_then(|row| self.section_of(row));
        let mut kept = match self.anchor {
            Some(_) => self.kept(),
            None => Vec::new(),
        };
        kept.extend(row.and_then(Row::agent).cloned());
        self.rows = self.list_rows(|section| Some(section) == self.section, &kept);
        self.twigs = self.twigs(&self.rows);
        let at = self.rows.iter().position(|it| Some(it) == row);
        self.cursor = at.unwrap_or(0);
        self.rested = self.rows.get(self.cursor).and_then(|row| self.spot(row));
    }

    /// Makes the rows again, and keeps what is selected.
    pub fn refresh(&mut self) {
        let selected = self.rested_row();
        let stops = self.stops();
        let kept = selected.filter(|row| stops.contains(row));
        if kept.is_none() {
            self.typing = false;
            self.anchor = None;
            self.rows = self.list_rows(|section| Some(section) == self.section, &[]);
        }
        let row = kept.or_else(|| self.nearest_row());
        self.rest_on(row.as_ref().or(stops.first()));
        self.offer_places();
    }

    /// Fill the first vacated line in this project. At its end, move up
    /// before crossing into the next project.
    fn after_removal(&self, leaves: impl Fn(&Key) -> bool) -> Option<Row> {
        let current = self.rows.get(self.cursor)?.agent()?;
        if !leaves(current) {
            return None;
        }
        let first = self
            .rows
            .iter()
            .position(|row| row.agent().is_some_and(&leaves))?;
        let (above, below) = self.rows.split_at(first);
        let mut group = below.iter().take_while(|row| row.agent().is_some());
        let stays = |row: &&Row| row.agent().is_some_and(|key| !leaves(key));
        group
            .find(stays)
            .or_else(|| above.iter().rev().find(stays))
            .or_else(|| below.iter().find(stays))
            .cloned()
    }

    /// The row to select at the cursor, or else the closest one.
    fn nearest_row(&self) -> Option<Row> {
        let (above, below) = self.rows.split_at(self.cursor.min(self.rows.len()));
        let mut near = below.iter().chain(above.iter().rev());
        near.find(|row| row.is_selectable()).cloned()
    }
}

/// What the user does.
impl App {
    fn show_front(&mut self) {
        self.typing = false;
        self.finder = None;
        self.reading = None;
        self.anchor = None;
        if !self.saved.spaces.is_empty() {
            self.screen = Screen::Front;
        }
    }

    fn select(&mut self, row: &Row) {
        if self.rows.get(self.cursor) != Some(row) {
            self.rest_on(Some(row));
            self.typing = false;
            self.moved = Instant::now();
        }
    }

    /// Puts an open project in front.
    fn go(&mut self, space: usize) {
        if space < self.saved.spaces.len() {
            if self.screen != Screen::Front || space + 1 < self.saved.spaces.len() {
                self.count_visit(space);
            }
            let space = self.saved.spaces.remove(space);
            self.saved.spaces.push(space);
            self.unsaved = true;
            self.show_front();
        }
    }

    /// Puts an agent or a terminal in front, in a new window if it has none.
    pub fn open(&mut self, key: &Key) {
        let key = self.home(key).clone();
        if self.sleeping(&key) {
            self.last_focus = None;
        }
        if let Some(at) = self.turn_to(&key).or_else(|| self.add_window(&key)) {
            self.turn_to(&key);
            self.go(at);
        }
    }

    /// Focuses a pane in its project, and returns where that is.
    fn turn_to(&mut self, key: &Key) -> Option<usize> {
        let mut spaces = self.saved.spaces.iter();
        let at = spaces.position(|space| space.position(key).is_some())?;
        let space = &mut self.saved.spaces[at];
        let window = space.position(key)?;
        space.select(window);
        space.windows[window].focus = key.clone();
        self.unsaved = true;
        Some(at)
    }

    /// Opens a directory, or `machine:dir`, as the machine `from` calls it.
    pub fn open_place(&mut self, from: usize, place: &str) {
        let (at, path) = self.locate(from, place);
        match path.starts_with(['~', '/']) {
            true => self.open_directory(at, path.to_owned()),
            false => self.message = Some(format!("cannot open {place}")),
        }
    }

    /// The machine that `place` names, or else `from`, and the path there.
    fn locate<'a>(&self, from: usize, place: &'a str) -> (usize, &'a str) {
        let named = place.split_once(':').and_then(|(name, path)| {
            let mut stations = self.stations.iter();
            Some((stations.position(|at| at.machine.name == name)?, path))
        });
        named.unwrap_or((from, place))
    }

    /// Shows what an open project has in a directory, or a new terminal there.
    fn open_directory(&mut self, at: usize, path: String) {
        self.message = None;
        let station = &self.stations[at];
        let name = station.machine.name.clone();
        if station.home.is_empty() {
            self.message = Some(format!("waiting for {name}"));
            self.awaited = Some((at, path));
            return;
        }
        let path = places::expand(&path, station.home.as_ref());
        match self.pane_in(&name, &path, |_| true) {
            Some(key) => self.open(&key),
            None => {
                let path = path.display().to_string();
                let there = (path, Checkout::Selected);
                self.start(Kind::Terminal, &name, there, Spot::Own);
            }
        }
    }

    /// Does something in the checkout of what is selected, or the main one.
    fn work(&mut self, job: Job, checkout: Checkout) {
        let Some((machine, cwd)) = self.directory() else {
            return;
        };
        let mut stations = self.stations.iter();
        let Some(at) = stations.position(|at| at.machine.name == machine) else {
            self.message = Some(format!("{machine} is not in the config"));
            return;
        };
        if job == Job::NewAgent {
            self.start(Kind::Agent, &machine, (cwd, checkout), Spot::Own);
            return;
        }
        if checkout == Checkout::Selected {
            self.work_in(at, job, cwd);
            return;
        }
        let (machine, tell) = (self.stations[at].machine.clone(), self.tell.clone());
        tokio::spawn(async move {
            let main = places::main_checkout_of(&machine, &cwd).await;
            let _ = tell.send(Msg::Main(at, job, main));
        });
    }

    /// Does something in a directory of a machine.
    pub fn work_in(&mut self, at: usize, job: Job, path: String) {
        let machine = self.stations[at].machine.name.clone();
        match job {
            Job::NewAgent => {
                let there = (path, Checkout::Selected);
                self.start(Kind::Agent, &machine, there, Spot::Own);
            }
            Job::Terminal => {
                // One that shows an agent is not free.
                let is_terminal = |key: &Key| !self.is_agent(self.subject(key));
                match self.pane_in(&machine, path.as_ref(), is_terminal) {
                    Some(key) => self.open(&key),
                    None => {
                        let there = (path, Checkout::Selected);
                        self.start(Kind::Terminal, &machine, there, Spot::Own);
                    }
                }
            }
            Job::CopyPath => self.copy_path(path),
            Job::Act(action) => self.act(action, at, path),
        }
    }

    fn copy_path(&mut self, path: String) {
        self.message = Some(format!("copied {path}"));
        self.copied.push(path);
    }

    /// What an open project has in a directory, the one used last first.
    fn pane_in(&self, machine: &str, path: &Path, is: impl Fn(&Key) -> bool) -> Option<Key> {
        let spaces = self.saved.spaces.iter().rev();
        let mut panes = spaces.flat_map(|space| {
            let focus = space.window().map(|window| &window.focus);
            focus.into_iter().chain(space.panes().map(|pane| &pane.key))
        });
        let is_there = |key: &&Key| {
            let cwd = self.cwd(key).map(Path::new);
            key.machine == machine && cwd == Some(path) && is(key)
        };
        panes.find(is_there).cloned()
    }

    /// Ends agents and terminals, and closes their panes. An agent that would lose
    /// something goes on, unless all have to end `now`.
    fn end(&mut self, keys: &[Key], now: bool) {
        let screen = self.screen;
        let next = self.after_removal(|key| keys.contains(key) && !self.is_out_of_hand(key));
        let target = self
            .target()
            .map(|key| self.home(self.subject(&key)).clone());
        for key in keys {
            let agent = self.subject(key).clone();
            if self.is_out_of_hand(&agent) {
                self.message = Some(self.out_of_hand(&agent));
                continue;
            }
            let home = self.home(&agent).clone();
            let asleep = self.item(&agent).filter(|_| self.sleeping(&agent)).cloned();
            self.saved.forget(&agent);
            if self.items.contains_key(&agent) || self.fresh.contains(&agent) {
                self.stop(&agent, now);
            } else if self.starting.contains_key(&home) || self.reviving.contains(&home) {
                // It stops once it has started.
                self.stopping.insert(home.clone(), self.window_of(&home));
            } else {
                self.drop_view(&home);
                if let Some(item) = asleep.filter(|_| self.is_agent(&agent)) {
                    self.note_past(&agent, &item);
                    self.done.push(Change::Dropped(agent, Box::new(item)));
                    self.undone.clear();
                }
            }
            self.close_pane(&home);
            if target.as_ref() == Some(&home) {
                self.closed = Some((home, screen));
            }
        }
        if let Some(next) = next {
            self.select(&next);
        }
        self.refresh();
    }

    /// Stops an agent or a terminal. The terminal that shows an agent ends too.
    fn stop(&mut self, key: &Key, now: bool) {
        let Some(feed) = self.feed(key) else { return };
        let source = Arc::clone(&feed.source);
        let home = self.home(key).clone();
        let around = self.feed(&home).filter(|_| home != *key);
        let around = around.map(|feed| Arc::clone(&feed.source));
        let (tell, key) = (self.tell.clone(), key.clone());
        let before = self.stopping.get(&home).copied().flatten();
        let window = self.window_of(&home).or(before);
        self.stopping.insert(home.clone(), window);
        self.stopping.insert(key.clone(), window);
        // Nothing is left of one in which nothing was said.
        if let Some(item) = self.item(&key).filter(|item| !item.unused).cloned() {
            if self.is_agent(&key) {
                self.note_past(&key, &item);
            }
            self.done.push(Change::Stopped(key.clone(), Box::new(item)));
            self.undone.clear();
        }
        tokio::spawn(async move {
            let mut result = source.stop(&key.id, now).await;
            if let Some(around) = around {
                result = around.stop(&home.id, now).await;
            }
            let _ = tell.send(Msg::Stopped(key, now, result));
        });
    }

    /// Something still runs that was to stop. It gets back the window it had,
    /// which `opens` if its user was there.
    fn take_back(&mut self, key: &Key, opens: bool) {
        self.done.retain(|change| change.closed() != Some(key));
        if self.is_agent(key)
            && let Some(item) = self.items.get(key).filter(|item| !item.unused)
        {
            self.unsaved |= self.saved.remember(key, item);
        }
        let home = self.home(key).clone();
        let window = self.stopping.remove(key).flatten();
        self.stopping.remove(&home);
        // Its machine may be away, which is no reason to look at it.
        let is_up = |feed: &Feed| feed.link == Link::Up;
        let Some(window) = window.filter(|_| self.feed(key).is_some_and(is_up)) else {
            return;
        };
        if self.window_of(&home).is_none()
            && let Some(at) = self.add_window(&home)
        {
            let space = &mut self.saved.spaces[at];
            let last = space.windows.len() - 1;
            space.shift(last, window.min(last));
            self.update_panes();
            if opens {
                self.open(&home);
            }
        }
    }

    fn revive(&mut self, key: &Key, cwd: String) {
        let Some(feed) = self.feed(key) else { return };
        let (source, tell, key) = (Arc::clone(&feed.source), self.tell.clone(), key.clone());
        self.reviving.insert(key.clone());
        self.stopping.remove(&key);
        tokio::spawn(async move {
            let result = source.revive(&key.id, &cwd).await;
            let _ = tell.send(Msg::Revived(key, result));
        });
    }

    /// Runs a command of the config in a directory of a machine.
    fn act(&mut self, action: usize, at: usize, cwd: String) {
        let action = &self.keys.actions[action];
        let title = match &*action.description {
            "" => action.cmd.clone(),
            about => about.to_owned(),
        };
        let program = self.stations[at].machine.program(Program {
            argv: ["sh", "-c", &action.cmd].map(str::to_owned).to_vec(),
            cwd: Some(cwd),
            ..Program::default()
        });
        let program = match program {
            Ok(program) => program,
            Err(error) => {
                self.message = Some(error);
                return;
            }
        };
        let mut argv = program.argv.into_iter();
        let command = smelt_pty::Command {
            program: argv.next().unwrap_or_default(),
            args: argv.collect(),
            cwd: program.cwd.map(Into::into),
            env: program.env,
        };
        let terminal = Terminal::spawn(command, self.events());
        self.popup = Some(Popup { terminal, title });
    }

    fn events(&self) -> impl Fn(smelt_pty::Event) + Send + Sync + 'static {
        let tell = self.tell.clone();
        move |event| {
            let _ = tell.send(Msg::View(event));
        }
    }
}

/// The programs that show things.
impl App {
    /// What is in view, and which of it has the focus.
    fn in_view(&self) -> (Vec<Key>, Option<Key>) {
        if self.popup.is_some() || self.help {
            return Default::default();
        }
        match self.screen {
            Screen::Front => {
                let Some(window) = self.space().and_then(Space::window) else {
                    return Default::default();
                };
                let shown = window.shown().into_iter().map(|pane| pane.key.clone());
                (shown.collect(), Some(window.focus.clone()))
            }
            Screen::List => {
                let shown = self.target().filter(|_| self.tab != Tab::Usage);
                let typing = shown.clone().filter(|_| self.typing);
                (shown.into_iter().collect(), typing)
            }
        }
    }

    /// Runs the programs for what is in view. Returns when to look again, if
    /// nothing happens before.
    pub fn settle(&mut self) -> Option<Duration> {
        self.search_past();
        self.follow();
        self.drop_ended();
        let (visible, focus) = self.in_view();
        let ready = focus
            .as_ref()
            .filter(|key| self.feed(key).is_some_and(|feed| feed.link == Link::Up));
        if self.popup.is_none() && !self.help && self.last_focus.as_ref() != ready {
            self.last_focus = ready.cloned();
            if let Some(key) = ready.filter(|key| self.sleeping(key))
                && let Some(cwd) = self.cwd(key).map(str::to_owned)
            {
                self.failed.remove(key);
                self.revive(key, cwd);
            }
        }
        let mut wait = None;
        let rest = REST.max(self.hold.pause());
        let rest = rest.saturating_sub(self.moved.elapsed());
        for key in &visible {
            if self.screen == Screen::List
                && !self.typing
                && self.views.get(key).is_none()
                && !rest.is_zero()
            {
                wait = Some(rest);
                continue;
            }
            self.show(key);
        }
        let focus = focus.filter(|_| self.focused);
        self.views.focus(focus.as_ref());
        let seen = focus.as_ref().map(|key| self.subject(key));
        if let Some(key) = seen
            && let Some(item) = self.items.get(key)
            && self.saved.see(&key.clone(), item)
        {
            self.unsaved = true;
            self.refresh();
        }
        let mut kept = visible;
        let mut blank = self.views.update();
        if !kept.is_empty() && wait.is_none() {
            let near = self.near();
            kept.extend(near.into_iter().take(NEAR));
            kept.truncate(views::MOST);
            // One after the other, so they do not slow down what is in view.
            let is_new = |key: &&Key| self.views.get(key).is_none() && self.items.contains_key(key);
            let next = kept.iter().find(is_new).filter(|_| !blank).cloned();
            if let Some(next) = next {
                self.show(&next);
                self.give_likely_size(&next);
                blank |= self.views.get(&next).is_some();
            }
        }
        self.views.trim(&kept);
        self.catch_up();
        if !blank && wait.is_none() && self.starting.is_empty() {
            wait = self.prepare();
        }
        let started = focus.and_then(|key| self.starts_for(&key));
        if let Some(rest) = started.and_then(|since| SLOW.checked_sub(since)) {
            wait = Some(wait.unwrap_or(Duration::MAX).min(rest));
        }
        if blank {
            wait = Some(wait.unwrap_or(Duration::MAX).min(LOOK));
        }
        wait
    }

    /// Whether the app can start again without its user noticing or losing
    /// anything.
    fn can_restart(&self) -> bool {
        let is_open = self.finder.is_some()
            || self.prompt.is_some()
            || self.question.is_some()
            || self.popup.is_some()
            || self.reading.is_some()
            || self.help;
        let is_busy = !(self.uploads.is_empty()
            && self.typed.is_empty()
            && self.fresh.is_empty()
            && self.starting.is_empty()
            && self.unstarted.is_empty()
            && self.launches.is_empty()
            && self.reviving.is_empty()
            && self.stopping.is_empty())
            || self.awaited.is_some();
        !self.focused && self.left_at.elapsed() >= AWAY && !is_open && !is_busy
    }

    /// Lets every machine have ready what it shows next. Returns when to do so
    /// again, if nothing happens before.
    fn prepare(&mut self) -> Option<Duration> {
        let place = self.directory();
        if self.stay.as_ref().map(|(place, _)| place) != place.as_ref() {
            self.stay = place.map(|place| (place, Instant::now()));
        }
        let rest = self.stay.as_ref();
        let rest = rest.map(|(_, since)| STAY.saturating_sub(since.elapsed()));
        let rest = rest.filter(|rest| !rest.is_zero());
        // The line at the bottom is below what a whole window shows.
        let status = self.layout.leaf_rect(draw::STATUS)?;
        let size = (status.width, status.y);
        for station in &self.stations {
            let stay = self.stay.as_ref();
            let stay = stay.filter(|_| rest.is_none() && self.focused);
            let cwd = stay.filter(|((machine, _), _)| *machine == station.machine.name);
            let cwd = cwd.map(|((_, cwd), _)| cwd.as_str());
            for feed in station.feeds.iter().filter(|feed| feed.link == Link::Up) {
                let events = Box::new(self.events());
                feed.source.prepare(size, cwd, events);
            }
        }
        rest
    }

    /// What the user may well look at next and that shows without a doubt, the
    /// likeliest first.
    fn near(&self) -> Vec<Key> {
        let keys: Vec<_> = match self.screen {
            _ if self.finder.is_some() => Vec::new(),
            Screen::List => {
                let steps = [1, -1, 2, 3].into_iter();
                let rows = steps.filter_map(|step| {
                    let at = self.cursor.checked_add_signed(step)?;
                    self.row_key(self.rows.get(at)?)
                });
                rows.collect()
            }
            Screen::Front => {
                let calls = self.agents();
                let calls = calls.filter(|(key, item)| self.status(key, item).calls());
                let calls = calls.map(|(key, _)| self.home(key).clone());
                let windows = self.space().into_iter().flat_map(|space| {
                    let count = space.windows.len();
                    let others = (1..count).map(move |step| (space.active + step) % count);
                    others.map(|at| space.windows[at].focus.clone())
                });
                windows.chain(calls).collect()
            }
        };
        let shows = |key: &Key| {
            let runs = self.items.get(key).is_some_and(|item| !item.has_ended());
            let feed = self.feed(key).filter(|feed| feed.link == Link::Up);
            runs && feed.is_some() && !self.failed.contains_key(key) && !self.ends(key)
        };
        keys.into_iter().filter(shows).collect()
    }

    /// The size that one will have once it is in view. A terminal gets its size
    /// from whoever uses it, so it keeps the one it has until then.
    fn give_likely_size(&mut self, key: &Key) {
        let leaf = match self.screen {
            Screen::List => self.layout.leaf_rect(draw::PREVIEW),
            Screen::Front => self.focused_leaf().map(|(_, rect)| rect),
        };
        if let Some(rect) = leaf
            && self.is_agent(key)
        {
            self.views.resize(key, (rect.width, rect.height));
        }
    }

    fn show(&mut self, key: &Key) {
        let shown = self.views.touch(key);
        let lost = self.views.get(key).map(|view| view.fate()) == Some(Fate::Lost);
        let is_over = self.failed.contains_key(key) || self.ends(key);
        if shown && !lost || is_over || self.reviving.contains(key) {
            return;
        }
        let Some(feed) = self.feed(key).filter(|feed| feed.link == Link::Up) else {
            return;
        };
        if self.items.contains_key(key) || self.fresh.contains(key) {
            match feed.source.show(&key.id, Box::new(self.events())) {
                Ok(terminal) => self.views.insert(key.clone(), terminal),
                Err(error) => {
                    self.failed.insert(key.clone(), error);
                }
            }
        }
    }

    /// Shows again what ended or failed. False when it runs.
    fn retry(&mut self, key: &Key) -> bool {
        if self.begin_again(key) {
            return true;
        }
        if self.sleeping(key) {
            self.last_focus = None;
            return true;
        }
        let fate = self.views.get(key).map(|view| view.fate());
        let ended = matches!(fate, Some(Fate::Ended(_)));
        if ended {
            self.views.remove(key);
        }
        self.failed.remove(key).is_some() || ended
    }

    /// Why a pane cannot show anything for now.
    pub fn trouble(&self, key: &Key) -> Option<String> {
        if let Some(error) = self.failed.get(key) {
            return Some(format!("{error} - enter tries again"));
        }
        if let Some(Fate::Ended(exit)) = self.views.get(key).map(|view| view.fate()) {
            let reason = match exit {
                Exit::Failed(error) => error,
                // Its last screen says it all.
                _ if self.stays(key) => return None,
                Exit::Code(code) => format!("ended with code {code}"),
                Exit::Signal(signal) => format!("ended by signal {signal}"),
                Exit::Lost => "lost".into(),
            };
            return Some(format!("{reason} - enter opens it again"));
        }
        match self.feed(key).map(|feed| &feed.link) {
            None => Some(format!("{} is not in the config", key.machine)),
            Some(Link::Waiting) => Some(format!("connecting to {}", key.machine)),
            Some(Link::Down(error)) => Some(format!("{}: {error}", key.machine)),
            Some(Link::Up) if self.sleeping(key) => Some("sleeping - enter to resume".into()),
            Some(Link::Up) => {
                let is_slow = self.starts_for(key).is_some_and(|since| since >= SLOW);
                is_slow.then(|| format!("waiting for {}", key.machine))
            }
        }
    }
}
