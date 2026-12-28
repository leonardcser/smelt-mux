//! Where the things to show come from. A source knows one kind of them on one
//! machine and can list, show, start and stop them. The app needs nothing else,
//! so agents of another program are one more source.

mod ready;
mod smelt;
mod terminals;

use std::future::Future;
use std::pin::Pin;

use smelt_pty::{Event, Terminal};

use crate::history::Sample;
use crate::load::Load;
use crate::machine::Machine;
use crate::report::Builds;
pub use crate::terminal::Size;

pub use self::smelt::Smelt;
pub use self::terminals::Terminals;

pub type Later<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type Events = Box<dyn Fn(Event) + Send + Sync>;

/// Something that ran before.
#[derive(Clone, Debug)]
pub struct Past {
    pub item: Item,
    /// What it was about, in the words of its user or a model.
    pub title: String,
    /// When it ended, or was last used if that is not known.
    pub ended_at_ms: u64,
}

/// Something that just started.
pub struct New {
    pub id: String,
    /// Shows it, if starting it already led there.
    pub terminal: Option<Terminal>,
}

/// One that shows before it starts.
pub struct Plan {
    /// The ID it will have.
    pub id: String,
    /// What to start it by.
    pub key: String,
    /// Shows it. What is typed there arrives once it runs.
    pub terminal: Terminal,
}

pub trait Source: Send + Sync {
    /// Names it in what the app saves.
    fn name(&self) -> &'static str;

    fn kind(&self) -> Kind;

    /// What a new one is called until it has a name.
    fn unnamed(&self) -> &'static str;

    /// Tells what runs, now and after every change, for ever.
    fn watch(&self, tell: Box<dyn Fn(News) + Send + Sync>) -> Later<'_, ()>;

    /// Shows one in a terminal of this process, which tells `events` what
    /// happens in it.
    fn show(&self, id: &str, events: Events) -> Result<Terminal, String>;

    /// Lets a program wait that shows the next one in `size`, so that one shows
    /// at once. It is likely to start in `cwd`, if that is known. Does nothing if
    /// one waits already.
    fn prepare(&self, size: Size, cwd: Option<&str>, events: Events);

    /// One to start, if the source can show it before that.
    fn plan(&self, _events: Events) -> Option<Plan> {
        None
    }

    /// Starts one in a directory of the machine, by the key of its plan if it has
    /// one. Trying again with a key never starts a second one. It will show in
    /// `size`, if that is known.
    fn start(
        &self,
        key: Option<String>,
        cwd: &str,
        size: Option<Size>,
        events: Events,
    ) -> Later<'_, Result<New, String>>;

    /// Brings back one that no longer runs, and returns the ID it has now.
    fn revive(&self, id: &str, cwd: &str) -> Later<'_, Result<String, String>>;

    /// Ends one. Unless it has to end `now`, whatever it does, it may refuse and
    /// say what would be lost.
    fn stop(&self, id: &str, now: bool) -> Later<'_, Result<(), String>>;

    /// Those that it can bring back, and maybe some that run.
    fn past(&self) -> Later<'_, Result<Vec<Past>, String>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// The IDs of those in which `text` was said.
    fn search(&self, _text: &str) -> Later<'_, Result<Vec<String>, String>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// The sources of a machine.
pub fn sources(machine: &Machine) -> Vec<Box<dyn Source>> {
    vec![
        Box::new(Smelt::new(machine.clone())),
        Box::new(Terminals::new(machine.clone())),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Agent,
    Terminal,
}

pub enum News {
    Items(Vec<Item>),
    /// How busy the machine is, its home directory and what is installed there.
    Machine(Load, String, Builds),
    /// How busy it was, oldest first. Some of it may be known.
    Past(Vec<Sample>),
    /// Someone there wants to see a directory.
    Open(String),
    /// The source cannot tell for now, and why. What it told may still be so.
    Lost(String),
}

/// An agent or a terminal. Only the details that survive a restart are saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Item {
    pub id: String,
    /// What it is about, in a few words.
    pub name: String,
    pub project: String,
    pub cwd: String,
    /// Empty outside Git, or when the source does not know it.
    pub branch: String,
    /// The linked worktree it works in.
    pub worktree: String,
    #[serde(skip)]
    pub state: State,
    #[serde(skip)]
    pub since_ms: u64,
    pub created_at_ms: u64,
    /// When it last finished something its user may want to see.
    pub finished_at_ms: Option<u64>,
    /// Its user looks at it, wherever that is.
    #[serde(skip)]
    pub watched: bool,
    /// Processes that it started still run.
    #[serde(skip)]
    pub background: bool,
    /// Only its own terminal can end it.
    #[serde(skip)]
    pub locked: bool,
    /// It stays once its program ends, with its last screen.
    #[serde(skip)]
    pub stays: bool,
    /// The program that shows an agent on its machine, or the one in front in a
    /// terminal. If they are the same, so are the two.
    #[serde(skip)]
    pub process: Option<u32>,
    /// An agent that nobody asked anything yet.
    #[serde(skip)]
    pub unused: bool,
    /// The address of the agent that started it.
    pub started_by: Option<String>,
    /// What an agent thinks with.
    pub model: Option<Model>,
}

/// A model, and how hard it thinks.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Model {
    /// As its provider calls it, as in `claude-opus-5-6`.
    pub name: String,
    /// Empty if it is not known.
    pub effort: String,
}

impl Item {
    /// What tells its window apart: where it works, or what it is about.
    pub fn label(&self) -> String {
        match self.worktree.is_empty() {
            true => self.name.clone(),
            false => format!("⎇ {}", self.worktree),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum State {
    Working,
    /// It waits for something it started, and then goes on by itself.
    Waiting,
    /// It waits for the user.
    NeedsYou,
    #[default]
    Idle,
    /// Its whole task is done.
    Completed,
    /// Its program ended, and how.
    Ended(String),
}

impl Item {
    /// It ended, and only its last words are left.
    pub fn has_ended(&self) -> bool {
        matches!(self.state, State::Ended(_))
    }
}

impl State {
    /// It is not done, and does not need its user.
    pub fn is_under_way(&self) -> bool {
        matches!(self, Self::Working | Self::Waiting)
    }
}
