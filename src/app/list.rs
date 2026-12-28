//! The list: its rows, what is selected and what one does there.

use std::time::Instant;

use smelt_term::layout::SplitSize;

use super::keys::Command;
use super::rows::{self, Entry, Row, Section, Tab};
use super::space::{Key, Space, Window};
use super::state::Mark;
use super::{App, Feed, Link, Screen};
use crate::source::Item;

/// Its rows.
impl App {
    /// Whether all machines said what runs, and the list has nothing to show.
    pub fn is_blank(&self) -> bool {
        let waits = |feed: &Feed| feed.link == Link::Waiting;
        let mut feeds = self.stations.iter().flat_map(|station| &station.feeds);
        self.rows.is_empty() && self.tab != Tab::Usage && self.finder.is_none() && !feeds.any(waits)
    }

    /// The rows of the list, with the sections that are open. `kept` show even
    /// where they are folded away.
    pub fn list_rows(&self, is_open: impl Fn(Section) -> bool, kept: &[Key]) -> Vec<Row> {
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
    pub fn kept(&self) -> Vec<Key> {
        let rows = self.rows.iter().enumerate();
        let rows = rows.filter(|(at, _)| self.is_selected(*at));
        rows.filter_map(|(_, row)| row.agent().cloned()).collect()
    }

    /// Orders the agents of a project like the panes that show them. Those without
    /// one come last, the oldest first.
    pub fn rank(&self, key: &Key, item: &Item) -> (bool, usize, u64) {
        let mut spaces = self.saved.spaces.iter();
        let space = spaces.find(|space| space.project.has(key, item));
        let home = self.home(key);
        let at = space.and_then(|space| space.panes().position(|pane| pane.key == *home));
        (at.is_none(), at.unwrap_or(0), item.created_at_ms)
    }

    /// The rows that the cursor can go to, also in the closed sections.
    pub fn stops(&self) -> Vec<Row> {
        let mut rows = self.list_rows(|_| true, &self.kept());
        rows.retain(Row::is_selectable);
        rows
    }

    pub fn section_of(&self, row: &Row) -> Option<Section> {
        let Row::Agent(key) = row else { return None };
        self.section(key, self.item(key)?)
    }

    /// Puts the cursor on a row, and opens only the section it is in.
    pub fn rest_on(&mut self, row: Option<&Row>) {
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
    }

    /// Makes the rows again, and keeps what is selected.
    pub fn refresh(&mut self) {
        let selected = self.current_row();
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
    pub fn after_removal(&self, leaves: impl Fn(&Key) -> bool) -> Option<Row> {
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

    pub fn select(&mut self, row: &Row) {
        if self.rows.get(self.cursor) != Some(row) {
            self.rest_on(Some(row));
            self.typing = false;
            self.moved = Instant::now();
        }
    }
}

/// What the user does there.
impl App {
    /// Whether `command` was one for the list.
    pub fn list_command(&mut self, command: &Command) -> bool {
        let page = i32::from(
            self.layout
                .leaf_rect(super::draw::LIST)
                .map_or(0, |at| at.height),
        );
        match command {
            Command::Move(step) => {
                let by = self.hold.step(*step, Instant::now());
                self.step(by, true);
            }
            Command::HalfPage(down) => self.step(if *down { page / 2 } else { -page / 2 }, false),
            Command::First => self.step(i32::MIN, false),
            Command::Last => self.step(i32::MAX, false),
            Command::MoveGroup(forward) => self.step_group(*forward),
            Command::SwitchView(forward) => self.show_list(self.tab.next(*forward)),
            Command::Shift(down) => self.move_rows(*down),
            Command::Fold(fold) if self.tab == Tab::Projects => self.project_branch(*fold),
            Command::Fold(true) => self.fold(),
            Command::Fold(false) => self.unfold(),
            Command::FoldAll(folded) => self.fold_all(*folded),
            Command::Open => self.open_row(),
            Command::Type => {
                self.typing = self.tab != Tab::Usage && self.target().is_some();
                self.anchor = None;
            }
            Command::SelectMany => {
                self.anchor = match self.anchor {
                    None => Some(self.cursor),
                    Some(_) => None,
                };
            }
            Command::ToggleRead => self.toggle(Mark::Read),
            Command::Stash => self.toggle(Mark::Stashed),
            Command::Park => self.toggle(Mark::Parked),
            Command::ReadAll => {
                let keys = self.agents().map(|(key, _)| key.clone()).collect();
                self.mark_all(keys, |saved, key, item| {
                    saved.see(key, item);
                });
                self.refresh();
            }
            Command::Stop => self.close_rows(),
            Command::Undo => self.undo(),
            Command::Redo => self.redo(),
            Command::Widen(cells) => {
                let width = i32::from(self.saved.sidebar) + cells;
                let width = width.clamp(24, 200) as u16;
                self.sidebar.set_preferred_size(SplitSize::Cells(width));
                self.keep_sidebar();
            }
            _ => return false,
        }
        true
    }

    pub fn keep_sidebar(&mut self) {
        if let SplitSize::Cells(width) = self.sidebar.preferred_size() {
            self.saved.sidebar = width;
            self.unsaved = true;
        }
    }

    /// Moves the cursor by selectable rows, and into the sections. At an end it
    /// stays there or goes on at the other one. In the finder it stays.
    pub fn step(&mut self, by: i32, loops: bool) {
        if let Some(finder) = &mut self.finder {
            finder.step(by);
            self.moved = Instant::now();
            return;
        }
        let mut stops = self.stops();
        if self.anchor.is_some() {
            // A selection stays in its section.
            stops.retain(|row| self.section_of(row) == self.section);
        }
        let count = stops.len() as i32;
        let selected = self.rows.get(self.cursor);
        let at = stops.iter().position(|row| Some(row) == selected);
        let to = (at.unwrap_or(0) as i32).saturating_add(by);
        let to = match loops && self.anchor.is_none() {
            true => to.checked_rem_euclid(count).unwrap_or(0),
            false => to.clamp(0, (count - 1).max(0)),
        };
        if let Some(row) = stops.get(to as usize) {
            self.select(row);
        }
    }

    /// Goes to the first row of the next project, or of the one before.
    fn step_group(&mut self, forward: bool) {
        let rows = self.list_rows(|_| true, &self.kept());
        let selected = self.rows.get(self.cursor);
        let from = rows.iter().position(|row| Some(row) == selected);
        let from = from.unwrap_or(0);
        let heads = rows.iter().enumerate();
        let heads = heads.filter(|(_, row)| row.is_head());
        // A head that cannot be selected stands for the row below it.
        let mut firsts = heads.map(|(at, row)| at + usize::from(!row.is_selectable()));
        let to = match forward {
            true => firsts.find(|at| *at > from),
            false => firsts.take_while(|at| *at < from).last(),
        };
        if let Some(to) = to {
            self.select(&rows[to]);
        }
    }

    pub fn open_row(&mut self) {
        match self.selected_row() {
            Some(Row::Agent(key) | Row::Pane(key)) => self.open(&key),
            Some(Row::Space(project)) => {
                if let Some(at) = self.space_at(&project) {
                    self.go(at);
                }
            }
            Some(Row::Window(key)) => {
                if let Some((space, window)) = self.window_at(&key) {
                    self.saved.spaces[space].select(window);
                    self.go(space);
                }
            }
            _ => {}
        }
    }

    /// Whether a row is selected, alone or with others.
    pub fn is_selected(&self, row: usize) -> bool {
        let anchor = self.anchor.unwrap_or(self.cursor);
        (anchor.min(self.cursor)..=anchor.max(self.cursor)).contains(&row)
    }

    /// What commands act on.
    pub fn selected_rows(&self) -> Vec<Row> {
        if self.finder.is_some() {
            return self.selected_row().into_iter().collect();
        }
        let rows = self.rows.iter().enumerate();
        let rows = rows.filter(|(at, _)| self.is_selected(*at));
        rows.map(|(_, row)| row.clone()).collect()
    }

    /// What closes with a window: more than its name says if it is split.
    pub fn all_in(&self, window: &Window) -> String {
        match window.panes.all().len() {
            1 => format!("\"{}\"", self.window_name(window)),
            count => format!("{count} panes"),
        }
    }

    fn close_rows(&mut self) {
        let mut keys = Vec::new();
        let rows = self.selected_rows();
        let mut names = Vec::new();
        for row in &rows {
            match row {
                Row::Agent(key) | Row::Pane(key) => {
                    names.push(format!("\"{}\"", self.name(key)));
                    keys.push(key.clone());
                }
                Row::Space(project) => {
                    names.push(format!("\"{}\"", project.name));
                    let space = self.space_at(project).map(|at| &self.saved.spaces[at]);
                    let panes = space.into_iter().flat_map(Space::panes);
                    keys.extend(panes.map(|pane| pane.key.clone()));
                }
                Row::Window(key) => {
                    let Some(window) = self.window(key) else {
                        continue;
                    };
                    names.push(self.all_in(window));
                    let panes = window.panes.all();
                    keys.extend(panes.into_iter().map(|pane| pane.key.clone()));
                }
                _ => {}
            }
        }
        self.anchor = None;
        let what = match &names[..] {
            [name] => name.clone(),
            names if rows.iter().all(|row| row.agent().is_some()) => {
                format!("{} agents", names.len())
            }
            names => format!("{} of these", names.len()),
        };
        self.close(&what, keys);
    }

    /// In the list, fall back to agents still working when none need attention.
    pub fn next_call(&mut self, forward: bool) {
        if self.screen == Screen::List && self.tab != Tab::Agents {
            self.show_list(Tab::Agents);
        }
        let from = self.target();
        let from = from.as_ref().map(|key| self.subject(key));
        let rows = self.agent_rows(|_| true, from.map_or(&[], std::slice::from_ref));
        let mut keys: Vec<_> = rows.iter().filter_map(Row::agent).cloned().collect();
        if !forward {
            keys.reverse();
        }
        let at = keys.iter().position(|key| Some(key) == from);
        keys.rotate_left(at.map_or(0, |at| at + 1));
        let calls = |key: &&Key| {
            let item = self.item(key);
            item.is_some_and(|item| self.status(key, item).calls())
        };
        let active = |key: &&Key| {
            self.item(key)
                .is_some_and(|item| item.state.is_under_way() && self.section(key, item).is_none())
        };
        let mut next = keys.iter().find(calls);
        if next.is_none() && self.screen == Screen::List {
            next = keys.iter().find(active);
        }
        let Some(next) = next.cloned() else {
            self.message = Some("no agent needs you".into());
            return;
        };
        if self.screen == Screen::Front {
            self.open(&next);
        } else {
            self.select(&Row::Agent(next));
        }
    }
}
