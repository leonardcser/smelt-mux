//! Finds an agent, a project or a directory on any machine, or an agent of
//! before.

use std::collections::HashSet;
use std::path::Path;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str, Utf32String};
use tokio::task::JoinSet;

use super::rows::Tab;
use super::space::{Key, Project};
use super::start::Spot;
use super::state::now_ms;
use super::{App, Msg, Screen};
use crate::config::Checkout;
use crate::places;
use crate::source::Kind;

// How close things are to what the user works on. One matched character scores
// about 16.
/// A project that is open or has an agent.
const USED: u32 = 30;
/// Shared out by how often and lately the user went there: the first gets an
/// eighth.
const VISITED: u32 = 224;
/// An agent.
const RUNS: u32 = 12;
/// An agent that wants the user to look.
const CALLS: u32 = 20;
/// An agent whose title is needed for the match, not just its project.
const TITLE: u32 = 48;

/// What shows first until something is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Calls,
    Used,
    Runs,
    Here,
    Directory,
}

/// What there is to find.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Agents, projects and directories. Agents of before once something is
    /// typed.
    Places,
    /// Only agents of before.
    Past,
}

pub struct Finder {
    pub scope: Scope,
    pub query: String,
    /// Keys go to the query. Otherwise they are those of the list, and act on
    /// what is selected.
    pub typing: bool,
    /// It covers the window in front, and not the list.
    pub over_front: bool,
    candidates: Vec<Candidate>,
    /// The candidates that match, the best first.
    pub found: Vec<usize>,
    pub cursor: usize,
    /// Index of the visible match nearest the query.
    pub bottom: usize,
    /// The query that the machines search for, and those searches.
    pub searched: String,
    pub searches: JoinSet<()>,
    /// Where they found it in what was said.
    said: HashSet<Key>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Agent(Key),
    /// An agent that ended.
    Past(Key),
    Space(Project),
    Directory {
        machine: String,
        path: String,
    },
}

pub struct Candidate {
    pub place: Place,
    /// What the row shows and the query matches.
    pub text: String,
    /// Where the title of an agent starts in it, after its project.
    pub title: Option<usize>,
    /// How close it is to what the user works on: a match with more of it wins
    /// over one that is only slightly better.
    pub near: u32,
    /// Whether it shows only once something is typed.
    pub once_typed: bool,
}

impl Finder {
    pub fn new(scope: Scope, candidates: Vec<Candidate>, over_front: bool) -> Self {
        let mut finder = Self {
            scope,
            query: String::new(),
            typing: true,
            over_front,
            candidates: Vec::new(),
            found: Vec::new(),
            cursor: 0,
            bottom: 0,
            searched: String::new(),
            searches: JoinSet::new(),
            said: HashSet::new(),
        };
        finder.offer(candidates);
        finder
    }

    /// Offers these from now on, and keeps what is selected, or else its place.
    pub fn offer(&mut self, candidates: Vec<Candidate>) {
        self.keep_selected(|finder| finder.candidates = candidates);
    }

    /// Finds these too, in which the query was said.
    pub fn add_said(&mut self, keys: Vec<Key>) {
        self.keep_selected(|finder| finder.said.extend(keys));
    }

    fn keep_selected(&mut self, change: impl FnOnce(&mut Self)) {
        let selected = self.selected().map(|candidate| candidate.place.clone());
        // The first one stands for the one that ended last, whichever that is.
        let selected = selected.filter(|_| self.scope == Scope::Places || self.cursor > 0);
        change(self);
        self.rank();
        let same = |&at: &usize| Some(&self.candidates[at].place) == selected.as_ref();
        let end = self.found.len().saturating_sub(1);
        let same = self.found.iter().position(same);
        self.cursor = same.unwrap_or(self.cursor.min(end));
    }

    pub fn count(&self) -> usize {
        self.candidates.len()
    }

    pub fn at(&self, row: usize) -> Option<&Candidate> {
        Some(&self.candidates[*self.found.get(row)?])
    }

    pub fn selected(&self) -> Option<&Candidate> {
        self.at(self.cursor)
    }

    pub fn change(&mut self, change: impl FnOnce(&mut String)) {
        change(&mut self.query);
        self.said.clear();
        self.rank();
        self.cursor = 0;
        self.bottom = 0;
    }

    pub fn scroll(&mut self, rows: usize) {
        self.bottom = super::draw::scrolled(self.found.len(), self.cursor, rows, self.bottom);
    }

    /// Moves the cursor down by rows. The best match is the lowest one.
    pub fn step(&mut self, by: i32) {
        let end = self.found.len().saturating_sub(1) as i32;
        self.cursor = (self.cursor as i32).saturating_sub(by).clamp(0, end) as usize;
    }

    fn rank(&mut self) {
        if self.query.trim().is_empty() {
            let shown = self.candidates.iter().enumerate();
            let shown = shown.filter(|(_, candidate)| !candidate.once_typed);
            self.found = shown.map(|(at, _)| at).collect();
            return;
        }
        let pattern = pattern(&self.query);
        let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
        let mut buffer = Vec::new();
        let mut score = |text| pattern.score(Utf32Str::new(text, &mut buffer), &mut matcher);
        let ranked = self.candidates.iter().enumerate();
        let ranked = ranked.filter_map(|(at, candidate)| {
            let text = &*candidate.text;
            let Some(matches) = score(text) else {
                let was_said =
                    matches!(&candidate.place, Place::Past(key) if self.said.contains(key));
                return was_said.then_some((std::cmp::Reverse(0), 0, at));
            };
            let mut total = matches + candidate.near;
            if let Some(title) = candidate.title
                && score(&text[..title]).is_none()
            {
                total += TITLE;
            }
            // A longer title is no worse.
            let length = match candidate.place {
                Place::Past(_) => 0,
                _ => text.len(),
            };
            Some((std::cmp::Reverse(total), length, at))
        });
        let mut ranked: Vec<_> = ranked.collect();
        ranked.sort_unstable();
        self.found = ranked.into_iter().map(|(.., at)| at).collect();
    }
}

fn pattern(query: &str) -> Pattern {
    Pattern::parse(query, CaseMatching::Smart, Normalization::Smart)
}

/// The characters of `text` that `query` matches.
pub fn matched(query: &str, text: &str) -> Vec<u32> {
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut indices = Vec::new();
    let text = Utf32String::from(text);
    pattern(query).indices(text.slice(..), &mut matcher, &mut indices);
    indices.sort_unstable();
    indices.dedup();
    indices
}

/// What there is to find, and what to do with it.
impl App {
    pub fn start_finder(&mut self, scope: Scope) {
        let before = self.finder.take();
        let over_front = before.map_or(self.screen == Screen::Front, |it| it.over_front);
        if over_front || self.tab == Tab::Usage {
            self.show_list(Tab::Agents);
        }
        self.typing = false;
        self.anchor = None;
        self.finder = Some(Finder::new(scope, self.candidates(scope), over_front));
        for at in 0..self.stations.len() {
            self.look_back(at);
            if scope == Scope::Places {
                self.look_around(at);
            }
        }
    }

    /// Asks a machine for its directories.
    fn look_around(&self, at: usize) {
        let machine = self.stations[at].machine.clone();
        let (find, tell) = (self.find.clone(), self.tell.clone());
        tokio::spawn(async move {
            if let Ok(places) = places::of(&machine, &find).await {
                let _ = tell.send(Msg::Places(at, places));
            }
        });
    }

    pub fn leave_finder(&mut self) {
        if self.finder.take().is_some_and(|finder| finder.over_front) {
            self.show_front();
        }
    }

    pub fn offer_places(&mut self) {
        if let Some(mut finder) = self.finder.take() {
            finder.offer(self.candidates(finder.scope));
            self.finder = Some(finder);
        }
    }

    /// All there is to find, in the order in which it shows until something is
    /// typed.
    fn candidates(&self, scope: Scope) -> Vec<Candidate> {
        let mut candidates = match scope {
            Scope::Places => self.place_candidates(),
            Scope::Past => Vec::new(),
        };
        candidates.extend(self.past_candidates(scope));
        candidates
    }

    /// What names a machine before what is on it.
    pub fn prefix(&self, machine: &str) -> String {
        match self.station(machine).and_then(|at| at.color) {
            Some(_) => format!("{machine}:"),
            None => String::new(),
        }
    }

    fn place_candidates(&self) -> Vec<Candidate> {
        let prefix = |machine: &str| self.prefix(machine);
        let ranks = self.saved.visits.ranks(now_ms());
        let rank = |machine: &str, path: &str| ranks.get(&(machine, path)).copied();
        let near = |rank: Option<u32>| rank.map_or(0, |rank| VISITED / (rank + 8));

        let mut found = Vec::new();
        // The projects in use, by machine and directory.
        let mut used = HashSet::new();
        let front = self.saved.spaces.len().saturating_sub(1);
        for (at, space) in self.saved.spaces.iter().enumerate().rev() {
            let (machine, project) = (&space.project.machine, &space.project.name);
            let root = self.root(machine, &space.dir, project);
            let text = prefix(machine) + root.as_ref().unwrap_or(project);
            let rank = root.as_ref().and_then(|root| rank(machine, root));
            let candidate = Candidate {
                place: Place::Space(space.project.clone()),
                text,
                title: None,
                near: USED + near(rank),
                once_typed: false,
            };
            // The user is already there.
            let group = if at == front {
                Group::Here
            } else {
                Group::Used
            };
            found.push((group, rank, candidate));
            used.extend(root.map(|root| (machine.clone(), root)));
        }
        for (key, item) in self.agents() {
            let calls = self.status(key, item).calls();
            let project = prefix(&key.machine) + &item.project;
            let candidate = Candidate {
                place: Place::Agent(key.clone()),
                text: format!("{project}  {}", item.label()),
                title: Some(project.len()),
                near: if calls { CALLS } else { RUNS },
                once_typed: false,
            };
            let group = if calls { Group::Calls } else { Group::Runs };
            found.push((group, None, candidate));
            let root = self.root(&key.machine, &item.cwd, &item.project);
            let Some(root) = root.map(|root| (key.machine.clone(), root)) else {
                continue;
            };
            if !used.contains(&root) {
                let rank = rank(&root.0, &root.1);
                let candidate = Candidate {
                    text: prefix(&root.0) + &root.1,
                    title: None,
                    near: USED + near(rank),
                    once_typed: false,
                    place: Place::Directory {
                        machine: root.0.clone(),
                        path: root.1.clone(),
                    },
                };
                found.push((Group::Used, rank, candidate));
                used.insert(root);
            }
        }
        for station in &self.stations {
            let machine = &station.machine.name;
            let prefix = prefix(machine);
            for path in &station.places {
                let place = (machine.clone(), path.clone());
                if used.contains(&place) {
                    continue;
                }
                let rank = rank(machine, path);
                let candidate = Candidate {
                    text: format!("{prefix}{path}"),
                    title: None,
                    near: near(rank),
                    once_typed: false,
                    place: Place::Directory {
                        machine: place.0,
                        path: place.1,
                    },
                };
                found.push((Group::Directory, rank, candidate));
            }
        }
        found.sort_by_key(|(group, rank, _)| (*group, rank.unwrap_or(u32::MAX)));
        found.into_iter().map(|(.., candidate)| candidate).collect()
    }

    /// The main directory of a project that something in `dir` works on, with
    /// `~` for the home directory. A project is named after it.
    fn root(&self, machine: &str, dir: &str, project: &str) -> Option<String> {
        let home = Path::new(&self.station(machine)?.home);
        let above = Path::new(dir).ancestors().take_while(|at| *at != home);
        let root = above.filter(|at| at.file_name() == Some(project.as_ref()));
        Some(places::shorten(root.last()?, home))
    }

    pub fn count_visit(&mut self, space: usize) {
        let space = &self.saved.spaces[space];
        let Project { machine, name } = space.project.clone();
        if let Some(root) = self.root(&machine, &space.dir, &name) {
            self.saved.visits.add(&machine, root, now_ms());
        }
    }

    /// Opens what the finder found, or the directory typed into it.
    pub fn accept(&mut self) {
        match self.found_place() {
            Some(Place::Directory { machine, path }) => {
                self.leave_finder();
                let mut stations = self.stations.iter();
                if let Some(at) = stations.position(|at| at.machine.name == machine) {
                    self.open_directory(at, path);
                }
            }
            Some(Place::Past(key)) => self.reopen(&key),
            Some(_) => self.open_row(),
            None => {}
        }
    }

    /// What the finder selects, or else the directory that was typed.
    pub fn found_place(&self) -> Option<Place> {
        let finder = self.finder.as_ref()?;
        let place = finder.selected().map(|found| found.place.clone());
        place.or_else(|| match finder.scope {
            Scope::Places => self.typed_place(&finder.query),
            Scope::Past => None,
        })
    }

    /// The machine and directory of what the finder selects.
    pub fn found_directory(&self) -> Option<(String, String)> {
        let (machine, path) = match self.found_place()? {
            Place::Agent(key) => {
                let cwd = self.cwd(&key)?.to_owned();
                (key.machine, cwd)
            }
            Place::Past(key) => {
                let cwd = self.past_cwd(&key)?.to_owned();
                (key.machine, cwd)
            }
            Place::Space(project) => {
                let space = &self.saved.spaces[self.space_at(&project)?];
                let root = self.root(&project.machine, &space.dir, &project.name);
                (project.machine, root.unwrap_or_else(|| space.dir.clone()))
            }
            Place::Directory { machine, path } => (machine, path),
        };
        let home = &self.station(&machine)?.home;
        // One that has not said where its home is keeps the `~`.
        let home = if home.is_empty() { "~" } else { home };
        let path = places::expand(&path, home.as_ref());
        Some((machine, path.display().to_string()))
    }

    /// Starts a terminal in the directory of what the finder selects.
    pub fn start_in_found(&mut self) {
        if let Some((machine, path)) = self.found_directory() {
            self.leave_finder();
            let there = (path, Checkout::Selected);
            self.start(Kind::Terminal, &machine, there, Spot::Own);
        }
    }

    /// Copies the directory of what the finder selects, and leaves it.
    pub fn copy_found(&mut self) {
        if let Some((_, path)) = self.directory() {
            self.leave_finder();
            self.copy_path(path);
        }
    }

    fn typed_place(&self, query: &str) -> Option<Place> {
        let (at, path) = self.locate(0, query);
        path.starts_with(['~', '/']).then(|| Place::Directory {
            machine: self.stations[at].machine.name.clone(),
            path: path.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(text: &str, near: u32) -> Candidate {
        Candidate {
            place: Place::Directory {
                machine: "m".into(),
                path: text.into(),
            },
            text: text.into(),
            title: None,
            near,
            once_typed: false,
        }
    }

    #[test]
    fn the_finder_scrolls_only_at_the_edges() {
        let candidates = (0..6).map(|i| candidate(&i.to_string(), 0)).collect();
        let mut finder = Finder::new(Scope::Places, candidates, false);
        finder.step(-4);
        finder.scroll(3);
        assert_eq!(finder.bottom, 2);
        for (cursor, bottom) in [(3, 2), (2, 2), (1, 1), (0, 0)] {
            finder.step(1);
            finder.scroll(3);
            assert_eq!((finder.cursor, finder.bottom), (cursor, bottom));
        }
    }

    #[test]
    fn the_nearest_match_is_first_and_the_selection_stays() {
        let mut finder = Finder::new(
            Scope::Places,
            vec![
                candidate("~/old/app", 0),
                candidate("~/dev/app", 36),
                candidate("~/dev/apple/pie", 0),
            ],
            false,
        );
        let texts = |finder: &Finder| -> Vec<String> {
            let rows = 0..finder.found.len();
            rows.map(|row| finder.at(row).unwrap().text.clone())
                .collect()
        };
        assert_eq!(
            texts(&finder),
            ["~/old/app", "~/dev/app", "~/dev/apple/pie"]
        );
        finder.change(|query| query.push_str("app"));
        assert_eq!(texts(&finder)[0], "~/dev/app");
        finder.change(|query| query.push_str("pie"));
        assert_eq!(texts(&finder), ["~/dev/apple/pie"]);
        finder.change(String::clear);
        finder.step(-1);
        finder.offer(vec![candidate("~/new", 50), candidate("~/dev/app", 0)]);
        assert_eq!(finder.selected().unwrap().text, "~/dev/app");
        finder.offer(vec![candidate("~/new", 50), candidate("~/b", 0)]);
        assert_eq!(finder.selected().unwrap().text, "~/b");
        assert_eq!(matched("op", "~/old/app"), [2, 7]);
    }
}
