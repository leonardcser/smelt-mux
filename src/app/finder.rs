//! Finds an agent, a project or a directory on any machine.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str, Utf32String};

use super::space::Key;

pub struct Finder {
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Agent(Key),
    Space { machine: String, project: String },
    Directory { machine: String, path: String },
}

pub struct Candidate {
    pub place: Place,
    /// What the row shows and the query matches.
    pub text: String,
    /// How close it is to what the user works on: a match with more of it wins
    /// over one that is only slightly better. One matched character scores
    /// about 16.
    pub near: u32,
}

impl Finder {
    pub fn new(candidates: Vec<Candidate>, over_front: bool) -> Self {
        let mut finder = Self {
            query: String::new(),
            typing: true,
            over_front,
            candidates: Vec::new(),
            found: Vec::new(),
            cursor: 0,
        };
        finder.offer(candidates);
        finder
    }

    /// Offers these from now on, and keeps what is selected, or else its place.
    pub fn offer(&mut self, candidates: Vec<Candidate>) {
        let selected = self.selected().map(|candidate| candidate.place.clone());
        self.candidates = candidates;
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
        self.rank();
        self.cursor = 0;
    }

    /// Moves the cursor down by rows. The best match is the lowest one.
    pub fn step(&mut self, by: i32) {
        let end = self.found.len().saturating_sub(1) as i32;
        self.cursor = (self.cursor as i32).saturating_sub(by).clamp(0, end) as usize;
    }

    fn rank(&mut self) {
        let pattern = pattern(&self.query);
        let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
        let mut buffer = Vec::new();
        let mut ranked: Vec<_> = self
            .candidates
            .iter()
            .enumerate()
            .filter_map(|(at, candidate)| {
                let text = Utf32Str::new(&candidate.text, &mut buffer);
                let score = pattern.score(text, &mut matcher)? + candidate.near;
                Some((std::cmp::Reverse(score), candidate.text.len(), at))
            })
            .collect();
        if self.query.trim().is_empty() {
            // As close as they are, in the order they came.
            ranked.sort_by_key(|(score, _, at)| (*score, *at));
        } else {
            ranked.sort_unstable();
        }
        self.found = ranked.into_iter().map(|(_, _, at)| at).collect();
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
            near,
        }
    }

    #[test]
    fn the_nearest_match_is_first_and_the_selection_stays() {
        let mut finder = Finder::new(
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
            ["~/dev/app", "~/old/app", "~/dev/apple/pie"]
        );
        finder.change(|query| query.push_str("app"));
        assert_eq!(texts(&finder)[0], "~/dev/app");
        finder.change(|query| query.push_str("pie"));
        assert_eq!(texts(&finder), ["~/dev/apple/pie"]);
        finder.change(String::clear);
        finder.step(-1);
        finder.offer(vec![candidate("~/new", 50), candidate("~/old/app", 0)]);
        assert_eq!(finder.selected().unwrap().text, "~/old/app");
        finder.offer(vec![candidate("~/new", 50), candidate("~/b", 0)]);
        assert_eq!(finder.selected().unwrap().text, "~/b");
        assert_eq!(matched("op", "~/old/app"), [2, 7]);
    }
}
