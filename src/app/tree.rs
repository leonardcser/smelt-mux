//! Which agent started which. One that another agent started hangs below it in
//! the list. What it finishes is news for that agent, not for the user.

use std::collections::BTreeMap;

use super::rows::{Row, Section, Twig};
use super::space::Key;
use super::state::Status;
use super::{App, Item};
use crate::source::State;

/// The ID of the agent that started `item`. Its address may name a machine first.
pub fn starter_id(item: &Item) -> Option<&str> {
    item.started_by.as_deref()?.rsplit('/').next()
}

impl App {
    /// Finds the agents that started others, on any machine.
    pub fn find_starters(&mut self) {
        let agents = || self.agents();
        let by_id: BTreeMap<_, _> = agents().map(|(key, _)| (&*key.id, key)).collect();
        let starter = |item: &Item| by_id.get(starter_id(item)?).copied();
        let mut starters: BTreeMap<Key, Key> = agents()
            .filter_map(|(key, item)| Some((key.clone(), starter(item)?.clone())))
            .collect();
        // They only say who started them, so make sure that this ends somewhere.
        for key in starters.keys().cloned().collect::<Vec<_>>() {
            let above = |key: &Key| starters.get(key);
            let mut chain = std::iter::successors(above(&key), |key| above(key));
            if chain.by_ref().take(starters.len()).any(|it| *it == key) {
                starters.remove(&key);
            }
        }
        self.starters = starters;
        for key in self.starters.keys() {
            if let Some(item) = self.items.get(key) {
                self.unsaved |= self.saved.leave_to_starter(key, item);
            }
        }
    }

    /// The agent that started `key`, if it still runs.
    pub fn starter(&self, key: &Key) -> Option<&Key> {
        let starter = self.starters.get(key)?;
        (!self.ends(starter)).then_some(starter)
    }

    /// The agents above `key`, the nearest first.
    fn starters_of<'a>(&'a self, key: &'a Key) -> impl Iterator<Item = &'a Key> {
        std::iter::successors(self.starter(key), |key| self.starter(key))
    }

    /// Whether one of `keys` started it, or started what did.
    pub fn is_below(&self, key: &Key, keys: &[Key]) -> bool {
        self.starters_of(key).any(|above| keys.contains(above))
    }

    /// Where an agent is in the list. It goes along with the one that started it.
    pub fn section(&self, key: &Key, item: &Item) -> Option<Section> {
        Section::of(self.saved.status(key, item)).or_else(|| {
            let starter = self.starter(key)?;
            self.section(starter, self.item(starter)?)
        })
    }

    pub fn status(&self, key: &Key, item: &Item) -> Status {
        Status {
            stashed: self.section(key, item) == Some(Section::Stashed),
            ..self.saved.status(key, item)
        }
    }

    /// The agent it hangs below in the list.
    pub fn parent(&self, key: &Key) -> Option<&Key> {
        let section = |key| self.section(key, self.item(key)?);
        let starter = self.starter(key)?;
        (section(starter) == section(key)).then_some(starter)
    }

    fn parents<'a>(&'a self, key: &'a Key) -> impl Iterator<Item = &'a Key> {
        std::iter::successors(self.parent(key), |key| self.parent(key))
    }

    fn is_parent(&self, key: &Key) -> bool {
        self.agents().any(|(it, _)| self.parent(it) == Some(key))
    }

    /// Whether it shows even where it is folded away.
    pub fn stands_out(&self, key: &Key, item: &Item) -> bool {
        let status = self.status(key, item);
        status.calls() || item.state == State::NeedsYou && !status.stashed
    }

    /// How the agents in `rows` hang together.
    pub fn twigs(&self, rows: &[Row]) -> BTreeMap<Key, Twig> {
        let shown: Vec<_> = rows.iter().filter_map(Row::agent).collect();
        let above = |key: &Key| {
            let mut parents = self.parents(key);
            parents.find(|parent| shown.contains(parent)).cloned()
        };
        let mut twigs: BTreeMap<Key, Twig> = BTreeMap::new();
        // From below, so it is known whether more follow at each level.
        let mut later: Vec<Key> = Vec::new();
        for key in shown.iter().rev() {
            let parent = above(key);
            let chain: Vec<_> = std::iter::successors(parent.clone(), above).collect();
            later.retain(|it| chain.contains(it));
            let mut gutter = String::new();
            for level in chain.iter().rev() {
                let goes_on = later.contains(level);
                gutter.push_str(match (Some(level) == parent.as_ref(), goes_on) {
                    (true, true) => "├─ ",
                    (true, false) => "└─ ",
                    (false, true) => "│  ",
                    (false, false) => "   ",
                });
            }
            if let Some(parent) = &parent
                && !later.contains(parent)
            {
                later.push(parent.clone());
            }
            let twig = Twig {
                gutter,
                parent,
                ..Twig::default()
            };
            twigs.insert((*key).clone(), twig);
        }
        for (key, item) in self.agents().filter(|(key, _)| !shown.contains(key)) {
            // Those of a closed section hang below nothing in view.
            let folded = self.parents(key).filter(|key| self.saved.is_folded(key));
            if let Some(twig) = folded.last().and_then(|key| twigs.get_mut(key)) {
                twig.hidden += 1;
                twig.works |= item.state.is_under_way();
            }
        }
        twigs
    }

    /// Close an open branch or go up; open a closed one or go down.
    pub fn project_branch(&mut self, fold: bool) {
        let Some(row) = self.selected_row() else {
            return;
        };
        self.anchor = None;
        let parent = match row {
            Row::Space(project) => {
                let Some(at) = self.space_at(&project) else {
                    return;
                };
                let space = &mut self.saved.spaces[at];
                if space.folded != fold {
                    space.folded = fold;
                    return self.refresh();
                }
                if space.windows.is_empty() {
                    return;
                }
                None
            }
            Row::Window(key) => {
                let Some((at, index)) = self.window_at(&key) else {
                    return;
                };
                let window = &mut self.saved.spaces[at].windows[index];
                if window.is_split() && window.expanded == fold {
                    window.expanded = !fold;
                    return self.refresh();
                }
                if !fold && !window.is_split() {
                    return;
                }
                Some(Row::Space(self.saved.spaces[at].project.clone()))
            }
            Row::Pane(key) if fold => self.window(&key).map(|w| Row::Window(w.focus.clone())),
            _ => return,
        };
        let next = if fold {
            parent
        } else {
            self.rows.get(self.cursor + 1).cloned()
        };
        if let Some(row) = next {
            self.select(&row);
        }
    }

    /// Hides the agents below the selected one, or goes to the one above it.
    pub fn fold(&mut self) {
        let Some(key) = self.selected_agent() else {
            return;
        };
        if self.is_parent(&key) && !self.saved.is_folded(&key) {
            self.set_folded(&key, true);
        } else if let Some(parent) = self.twigs.get(&key).and_then(|twig| twig.parent.clone()) {
            self.anchor = None;
            self.select(&Row::Agent(parent));
        }
    }

    pub fn unfold(&mut self) {
        if let Some(key) = self.selected_agent().filter(|key| self.is_parent(key)) {
            self.set_folded(&key, false);
        }
    }

    pub fn fold_all(&mut self, folded: bool) {
        if self.tab == super::rows::Tab::Projects {
            for space in &mut self.saved.spaces {
                space.folded = folded;
                for window in &mut space.windows {
                    window.expanded = !folded && window.is_split();
                }
            }
            self.anchor = None;
            return self.refresh();
        }
        let parents = self.agents().filter_map(|(key, _)| self.parent(key));
        for key in parents.cloned().collect::<Vec<_>>() {
            self.saved.set_folded(&key, folded);
        }
        self.unsaved = true;
        self.anchor = None;
        let selected = self.selected_agent();
        let top = selected.and_then(|key| self.parents(&key).last().cloned());
        if let Some(top) = top.filter(|_| folded) {
            self.select(&Row::Agent(top));
        }
        self.refresh();
    }

    pub fn set_folded(&mut self, key: &Key, folded: bool) {
        self.saved.set_folded(key, folded);
        self.unsaved = true;
        self.anchor = None;
        if folded
            && let Some(selected) = self.selected_agent()
            && self.parents(&selected).any(|parent| parent == key)
        {
            self.select(&Row::Agent(key.clone()));
        }
        self.refresh();
    }

    fn selected_agent(&self) -> Option<Key> {
        self.rows.get(self.cursor)?.agent().cloned()
    }
}
