//! Shows the agents and terminals of all machines in one terminal.
//!
//! [`App`] is what it knows. `news` takes in what the machines tell, `input` and
//! `mouse` turn what the user does into changes, `showing` runs the programs in
//! view, `draw` shows the result, and `run` ties all of it to the terminal and to
//! the machines.

mod changes;
mod draw;
mod ending;
mod finder;
mod history;
mod input;
mod keys;
mod life;
mod list;
mod mouse;
mod news;
mod overlay;
mod question;
mod reading;
mod rows;
mod run;
mod session;
mod showing;
mod space;
mod start;
mod state;
mod store;
mod tabs;
#[cfg(test)]
mod tests;
mod tree;
mod typing;
mod usage;
mod views;
mod visits;
mod windows;
mod work;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use crossterm::event::Event;
use smelt_control::{UsageGroup, UsageQuery};
use smelt_style::style::Color;
use smelt_term::layout::{Axis, SplitResizeMode, SplitSize};
use smelt_term::{HitRegistry, ResolvedLayout, Split, SplitOptions};
use tokio::sync::mpsc::UnboundedSender;

use crate::config::{Config, Find};
use crate::history::Sample;
use crate::load::Load;
use crate::machine::{Machine, OFFLINE};
use crate::monitor::{About, Monitor};
use crate::report::Builds;
use crate::source::{Item, Kind, New, News, Past, Source, sources};

use changes::Change;
use finder::{Finder, Place};
use keys::{Job, Keymap, Stroke};
use life::Lives;
use overlay::Overlay;
use reading::Reading;
use rows::{Row, Section, Tab, Twig};
use space::{Key, Space, Window};
use state::{Marked, Saved};
use tabs::Spotted;
use usage::{Measure, Period, Span, Usage};
use views::Views;

pub use run::run;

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
    Done(i32),
    /// Another version is installed, which goes on with this screen.
    Replaced(Screen),
}

/// Something happened outside the app.
pub enum Msg {
    Input(Event),
    InputEnded(std::io::Error),
    /// About a machine itself.
    About(usize, About),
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
    monitor: Arc<Monitor>,
    /// Of its name. This machine goes without one.
    pub color: Option<Color>,
    pub load: Option<Load>,
    pub latency_ms: Option<u64>,
    /// Oldest first.
    pub past: Vec<Sample>,
    pub feeds: Vec<Feed>,
    /// What is installed there, once it said so.
    builds: Option<Builds>,
    home: String,
    places: Vec<String>,
}

impl Station {
    fn new(machine: Machine, color: Option<Color>) -> Self {
        let monitor = Monitor::new(machine.clone());
        let feeds = sources(&machine, &monitor).into_iter().map(|source| Feed {
            source: source.into(),
            link: Link::Waiting,
        });
        Self {
            color,
            load: None,
            latency_ms: None,
            past: Vec::new(),
            feeds: feeds.collect(),
            builds: None,
            home: String::new(),
            places: Vec::new(),
            monitor: monitor.into(),
            machine,
        }
    }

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

/// What is under the pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hit {
    Tab(Tab),
    /// The sidebar, where it has no row to click.
    Sidebar,
    Row(usize),
    /// Folds or unfolds what is below an agent.
    Fold(Key),
    Expand(usize),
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
    pub overlay: Option<Overlay>,
    pub reading: Option<Reading>,
    /// First visible machine when the live stats panel is open.
    machine_top: Option<usize>,
    /// The screen beneath the temporary prefix hints.
    under_keys: Option<smelt_term::Grid>,
    /// The keys of a binding so far.
    pub strokes: Vec<Stroke>,
    /// When the last one came.
    struck: Instant,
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
    pointer: mouse::Pointer,
    hold: input::Hold,

    lives: Lives,
    /// The machine and directory in front, and since when.
    stay: Option<((String, String), Instant)>,
    /// How many started so far.
    started_count: usize,
    /// A directory to show once its machine answers.
    awaited: Option<(usize, String)>,
    /// A focus request can arrive before the next terminal inventory.
    pending_focus: Option<Key>,
    /// Focus changes can wake a pane. Redrawing the same pane cannot.
    last_focus: Option<Key>,
    /// What the last key closed, if it was selected or had the focus, and where.
    closed: Option<(Key, Screen)>,
    /// The terminals that show agents, by agent.
    homes: BTreeMap<Key, Key>,
    /// The agents that started others, by the one they started.
    starters: BTreeMap<Key, Key>,
    /// How the agents in the list hang together.
    twigs: BTreeMap<Key, Twig>,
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
    /// There may be something to write, or to read that another app wrote.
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
        let stations = stations.zip(colors);
        let stations = stations.map(|(machine, color)| Station::new(machine, color));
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
            at: None,
            left: HashMap::new(),
            landed: None,
            sidebar: Split::new(Axis::Horizontal, sidebar),
            section: None,
            moved: Instant::now(),
            typing: false,
            finder: None,
            overlay: None,
            reading: None,
            machine_top: None,
            under_keys: None,
            strokes: Vec::new(),
            struck: Instant::now(),
            count: None,
            repeat: None,
            message: None,
            layout: ResolvedLayout::default(),
            hits: HitRegistry::new(),
            hovered: None,
            pointer: mouse::Pointer::default(),
            hold: input::Hold::default(),
            lives: Lives::default(),
            stay: None,
            started_count: 0,
            awaited: None,
            pending_focus: None,
            last_focus: None,
            closed: None,
            homes: BTreeMap::new(),
            starters: BTreeMap::new(),
            twigs: BTreeMap::new(),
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

    fn events(&self) -> impl Fn(smelt_pty::Event) + Send + Sync + 'static {
        let tell = self.tell.clone();
        move |event| {
            let _ = tell.send(Msg::View(event));
        }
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
            .or_else(|| self.lives.expected(key))
            .or_else(|| self.saved.agent(key).map(|agent| &agent.item))
    }

    /// Live reports take precedence over starts and sleeping conversations.
    fn agents(&self) -> impl Iterator<Item = (&Key, &Item)> {
        let expected = self.lives.iter();
        let expected = expected.filter_map(|(key, life)| Some((key, life.expected.as_ref()?)));
        let expected = expected.filter(|(key, _)| !self.items.contains_key(key));
        let sleeping = self
            .saved
            .agents()
            .filter(|agent| {
                !self.items.contains_key(&agent.key) && self.lives.expected(&agent.key).is_none()
            })
            .map(|agent| (&agent.key, &agent.item));
        self.items
            .iter()
            .chain(expected)
            .chain(sleeping)
            .filter(|(key, _)| self.is_agent(key) && !self.ends(key))
    }

    /// Whether it is about to be gone, whatever its source still tells.
    fn ends(&self, key: &Key) -> bool {
        self.lives.is_stopping(key)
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
            Place::Space(project) => Some(Row::Space(project.clone())),
            Place::Directory { .. } | Place::Past(_) => None,
        }
    }

    /// Browse the whole layout until input goes to a single pane.
    fn preview_windows(&self) -> Option<&[Window]> {
        if self.screen != Screen::List
            || self.tab != Tab::Projects
            || self.typing
            || self.finder.is_some()
        {
            return None;
        }
        match self.rows.get(self.cursor)? {
            Row::Space(project) => Some(&self.saved.spaces[self.space_at(project)?].windows),
            Row::Window(key) => Some(std::slice::from_ref(self.window(key)?)),
            _ => None,
        }
    }

    /// What a row previews.
    fn row_key(&self, row: &Row) -> Option<Key> {
        let window = match row {
            Row::Agent(key) => return Some(self.home(key).clone()),
            Row::Pane(key) => return Some(key.clone()),
            Row::Window(key) => self.window(key)?,
            Row::Space(project) => self.saved.spaces[self.space_at(project)?].window()?,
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
}
