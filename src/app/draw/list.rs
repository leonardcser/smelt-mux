//! The rows of the list and of the finder, and what names things.

use std::ops::Range;

use smelt_style::style::{Color, Style};
use smelt_term::display_width;
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;

use super::text::{age, put_all, put_end, put_input, shorten};
use super::{
    AGENT, DIM, HIGH, LEFT, LOW, MATCH, MAX, MEDIUM, Painter, QUIET, RULE, SELECTED, TERMINAL,
    TREE, ULTRA, UNREAD, WORKING, WORKTREE, fg, finder_rows, list_rows, troubles,
};
use crate::app::finder::{Candidate, Place, Scope, matched};
use crate::app::rows::{Row, Section, Tab};
use crate::app::space::{Key, Project, Window};
use crate::app::state::Status;
use crate::app::{App, Hit, Link};
use crate::places;
use crate::source::{Item, Model, State};

/// The narrowest list that has room for the models of the agents.
const MODELS_FROM: u16 = 32;
/// The cells for one, `o56h`.
const MODEL: u16 = 4;
/// Marks an agent that ended.
const ENDED: char = '○';
/// Marks a conversation that resumes when opened.
const ASLEEP: char = 'z';

impl Painter<'_> {
    pub fn list(&mut self, slice: &mut GridSlice<'_>) {
        let app = self.app;
        let width = slice.width();
        let notices = troubles(app);
        let height = list_rows(app, slice.height(), notices.len());
        let bottom = usize::from(slice.height()).saturating_sub(notices.len());
        let rows = bottom - height;
        let stacked = rows > app.stations.len();
        let mut row = height as u16;
        for station in app.stations.iter().take(rows) {
            let name = shorten(&station.machine.name, width.saturating_sub(2));
            let end = slice.put_str(1, row, &name, fg(station.color.unwrap_or(QUIET)));
            let col = if stacked {
                row += 1;
                1
            } else {
                end
            };
            if station.load.is_some() {
                put_all(slice, col, row, &super::readings(station), None);
            } else {
                let state = if station.is_offline() {
                    " offline"
                } else {
                    " connecting"
                };
                slice.put_str(col, row, state, fg(DIM));
            }
            row += 1;
        }
        for (row, (trouble, color)) in (bottom as u16..).zip(notices) {
            let trouble = shorten(&trouble, width.saturating_sub(2));
            slice.put_str(1, row, &trouble, fg(color));
        }
        if app.is_blank() && height > 1 {
            let text = match app.tab {
                Tab::Agents => "no agents",
                _ => "no open projects",
            };
            slice.put_str(1, 1, &shorten(text, width.saturating_sub(2)), fg(DIM));
        }
        for (row, at) in (app.top..app.rows.len()).take(height).enumerate() {
            let row = row as u16;
            let selected = app.is_selected(at);
            let row_at = &app.rows[at];
            if row_at.is_selectable() || matches!(row_at, Row::Section(..)) {
                let place = Rect::new(0, row, width, 1);
                self.hits
                    .record_local(slice.grid_rect(), place, Hit::Row(at));
            }
            if selected {
                slice.fill_row(row, Style::new().bg(SELECTED));
            }
            if at == app.cursor && !app.typing {
                // An input method shows what it composes there.
                slice.set_terminal_cursor_position(0, row);
            }
            self.row(slice, row, at, selected);
            if let Some(twig) = row_at.agent().and_then(|key| app.twigs.get(key))
                && let Some(parent) = &twig.parent
            {
                let place = Rect::new(LEFT, row, display_width(&twig.gutter), 1);
                let hit = Hit::Fold(parent.clone());
                self.hits.record_local(slice.grid_rect(), place, hit);
            }
        }
    }

    fn expand_hit(&mut self, slice: &GridSlice<'_>, row: u16, at: usize, cols: Range<u16>) {
        if !cols.is_empty() {
            let place = Rect::new(cols.start, row, cols.end - cols.start, 1);
            self.hits
                .record_local(slice.grid_rect(), place, Hit::Expand(at));
        }
    }

    pub fn row(&mut self, slice: &mut GridSlice<'_>, row: u16, at: usize, selected: bool) {
        let app = self.app;
        let base = match selected {
            true => fg(Color::White).bg(SELECTED).bold(),
            false => Style::new(),
        };
        match &app.rows[at] {
            Row::Blank => {}
            Row::Section(section, count) => {
                let style = fg(DIM).dim();
                slice.rule_h(row, style);
                let text = format!("─ {} ({count}) ", section.label());
                slice.put_str(0, row, &text, style);
            }
            Row::Group { project, branch } => {
                let mut above = app.rows[..at].iter().rev();
                let stashed = above.find_map(|row| match row {
                    Row::Section(section, _) => Some(*section == Section::Stashed),
                    _ => None,
                });
                let base = match stashed {
                    Some(true) => base.dim(),
                    _ => base,
                };
                app.project_row(slice, row, (project, branch), base, "");
            }
            Row::Space(project) => {
                let mut items = app.items.iter();
                let branch = items.find_map(|(key, item)| {
                    let there = project.has(key, item);
                    let main = item.worktree.is_empty() && !item.branch.is_empty();
                    (there && main).then_some(&*item.branch)
                });
                let branch = branch.unwrap_or_default();
                let space = app.space_at(project).map(|i| &app.saved.spaces[i]);
                let hidden =
                    super::hidden_count(space.filter(|s| s.folded).map_or(0, |s| s.windows.len()));
                let cols = app.project_row(slice, row, (project, branch), base, &hidden);
                self.expand_hit(slice, row, at, cols);
            }
            Row::Window(key) => {
                let Some((space, index)) = app.window_at(key) else {
                    return;
                };
                let window = &app.saved.spaces[space].windows[index];
                let (glyph, color) = app.window_glyph(window);
                let col = slice.put_str(LEFT, row, &format!("{glyph} "), base.fg(color));
                let col = slice.put_str(col, row, &format!("{} ", index + 1), base.fg(QUIET));
                let hidden = super::hidden_count(if window.is_split() && !window.expanded {
                    window.panes.all().len()
                } else {
                    0
                });
                let room = slice
                    .width()
                    .saturating_sub(col + 1 + display_width(&hidden));
                let col = slice.put_str(col, row, &shorten(&app.window_name(window), room), base);
                let end = slice.put_str(col, row, &hidden, base.fg(QUIET));
                self.expand_hit(slice, row, at, col..end);
            }
            Row::Pane(key) => {
                let Some(window) = app.window(key) else {
                    return;
                };
                let panes = &window.panes;
                let last = panes.all().last().is_some_and(|p| p.key == *key);
                let line = if last { "└─ " } else { "├─ " };
                let col = slice.put_str(LEFT + 2, row, line, base.fg(TREE));
                let (glyph, color) = app.glyph(key).unwrap_or((TERMINAL, QUIET));
                let col = slice.put_str(col, row, &format!("{glyph} "), base.fg(color));
                let name = app
                    .item(app.subject(key))
                    .map(Item::label)
                    .or_else(|| panes.find(key).map(|p| p.name.clone()))
                    .unwrap_or_else(|| key.source.clone());
                let name = shorten(&name, slice.width().saturating_sub(col + 1));
                slice.put_str(col, row, &name, base);
            }
            Row::Agent(key) => {
                if let Some(item) = app.item(key) {
                    let hidden = app.agent_row(slice, row, (key, item), selected);
                    let place = Rect::new(hidden.start, row, hidden.end - hidden.start, 1);
                    let hit = Hit::Fold(key.clone());
                    self.hits.record_local(slice.grid_rect(), place, hit);
                }
            }
        }
    }

    pub fn finder(&mut self, slice: &mut GridSlice<'_>) {
        let Some(finder) = &self.app.finder else {
            return;
        };
        let (width, height) = (slice.width(), slice.height());
        // The best is at the bottom, next to the query.
        let rows = finder_rows(height);
        for (up, at) in (finder.bottom..finder.found.len())
            .take(rows.into())
            .enumerate()
        {
            let row = rows - 1 - up as u16;
            let Some(found) = finder.at(at) else { break };
            let place = Rect::new(0, row, width, 1);
            self.hits
                .record_local(slice.grid_rect(), place, Hit::Found(at));
            self.app
                .found_row(slice, row, found, &finder.query, at == finder.cursor);
        }
        slice.rule_h(rows, fg(RULE));
        let mut stations = self.app.stations.iter();
        let is_cut = finder.scope == Scope::Places
            && stations.any(|station| station.places.len() >= places::MOST);
        let more = if is_cut { "+" } else { "" };
        let count = format!("{} of {}{more} ", finder.found.len(), finder.count());
        let at = width.saturating_sub(display_width(&count));
        slice.put_str(at, rows + 1, &count, fg(DIM));
        let room = at.saturating_sub(3);
        match finder.typing {
            true => put_input(slice, 1, rows + 1, room, &finder.query),
            false => put_end(slice, 1, rows + 1, room, &finder.query, fg(QUIET)),
        };
    }
}

impl App {
    pub fn agent(&self, key: &Key) -> Option<(&Item, Status)> {
        let key = self.subject(key);
        let item = self.item(key)?;
        (self.is_agent(key) && !self.sleeping(key)).then(|| (item, self.status(key, item)))
    }

    /// How an agent is, or nothing for a terminal without one.
    pub fn glyph(&self, key: &Key) -> Option<(char, Color)> {
        let (item, status) = self.agent(key)?;
        Some(glyph(item, status, false))
    }

    pub fn window_glyph(&self, window: &Window) -> (char, Color) {
        let panes = window.panes.all().into_iter();
        let agents = panes.filter_map(|pane| self.agent(&pane.key));
        let urgent = agents.min_by_key(|(item, status)| {
            let rank = match item.state {
                State::NeedsYou => 0,
                State::Working => 1,
                State::Waiting => 2,
                _ if item.background => 3,
                _ => 4,
            };
            (!status.unread, rank)
        });
        match urgent {
            Some((item, status)) => glyph(item, status, false),
            None if self.is_agent(&window.focus) => (ASLEEP, QUIET),
            None => (TERMINAL, QUIET),
        }
    }

    /// The name the user gave a window, or that of what has the focus in it.
    pub fn window_name(&self, window: &Window) -> String {
        if let Some(name) = &window.name {
            return name.clone();
        }
        if let Some(item) = self.item(self.subject(&window.focus)) {
            return item.label();
        }
        let mut panes = window.panes.all().into_iter();
        let known = panes.find(|pane| pane.key == window.focus && !pane.name.is_empty());
        known.map_or_else(|| window.focus.source.clone(), |pane| pane.name.clone())
    }

    /// Writes the name of a project, with its machine if that is another one.
    fn put_project(
        &self,
        slice: &mut GridSlice<'_>,
        (col, row): (u16, u16),
        project: &Project,
        style: Style,
    ) -> u16 {
        let station = self.station(&project.machine);
        let color = station.map_or(Some(DIM), |station| station.color);
        let down = station.is_some_and(|station| {
            let mut feeds = station.feeds.iter();
            feeds.any(|feed| matches!(feed.link, Link::Down(_)))
        });
        let mut col = col;
        if let Some(color) = color {
            let color = if down { Color::DarkGrey } else { color };
            col = slice.put_str(col, row, &project.machine, style.fg(color));
            col = slice.put_str(col, row, ":", style);
        }
        slice.put_str(col, row, &project.name, style)
    }

    fn project_row(
        &self,
        slice: &mut GridSlice<'_>,
        row: u16,
        (project, branch): (&Project, &str),
        base: Style,
        hidden: &str,
    ) -> Range<u16> {
        let style = base.fg(Color::White).bold();
        let start = self.put_project(slice, (1, row), project, style);
        let col = slice.put_str(start, row, hidden, base.fg(QUIET));
        let room = slice.width().saturating_sub(col + 2);
        if room >= 4 {
            let branch = shorten(branch, room);
            let at = slice.width().saturating_sub(display_width(&branch) + 1);
            slice.put_str(at, row, &branch, base.fg(Color::Green));
        }
        start..col
    }

    /// Whether another agent next to this one works in the same worktree.
    fn shares_worktree(&self, key: &Key, item: &Item) -> bool {
        let section = |key, item| self.section(key, item);
        self.agents().any(|(other, its)| {
            other != key
                && other.machine == key.machine
                && (&its.project, &its.worktree) == (&item.project, &item.worktree)
                && section(other, its) == section(key, item)
        })
    }

    /// Returns the columns that say how many are folded away below the agent.
    fn agent_row(
        &self,
        slice: &mut GridSlice<'_>,
        row: u16,
        (key, item): (&Key, &Item),
        selected: bool,
    ) -> Range<u16> {
        let status = self.status(key, item);
        let (text, dim) = match (selected, status.stashed) {
            (true, _) => {
                let style = fg(Color::White).bg(SELECTED).bold();
                (style, style)
            }
            (_, true) => (fg(QUIET), fg(DIM)),
            _ => (fg(AGENT), fg(Color::DarkGrey)),
        };
        let (icon, color) = glyph(item, status, selected);
        let icon = if self.sleeping(key) { ASLEEP } else { icon };
        let twig = self.twigs.get(key).cloned().unwrap_or_default();
        let lines = if selected { dim } else { fg(TREE) };
        let col = slice.put_str(LEFT, row, &twig.gutter, lines);
        let col = slice.put_str(col, row, &format!("{icon} "), text.fg(color));

        let age = match item.state {
            State::Working | State::Waiting => String::new(),
            _ if item.created_at_ms == 0 && item.finished_at_ms.is_none() => String::new(),
            _ => age(item.finished_at_ms.unwrap_or(item.created_at_ms)),
        };
        let end = slice.width().saturating_sub(5);
        slice.put_str(end + 4 - display_width(&age).min(4), row, &age, dim);
        let end = match &item.model {
            Some(model) if slice.width() >= MODELS_FROM => {
                let (name, effort, color) = short_model(model);
                let color = if status.stashed && !selected {
                    DIM
                } else {
                    color
                };
                let quiet = match selected {
                    true => fg(Color::AnsiValue(250)).bg(SELECTED),
                    false => fg(DIM),
                };
                let width = display_width(&name) + display_width(&effort);
                let col = (end - 1).saturating_sub(width);
                let col = slice.put_str(col, row, &name, quiet);
                slice.put_str(col, row, &effort, quiet.fg(color));
                end - MODEL - 2
            }
            _ => end,
        };

        // It may hang below one of another project.
        let project = Project::of(key, item);
        let above = twig.parent.as_ref();
        let above = above.and_then(|parent| Some((parent, self.item(parent)?)));
        let is_elsewhere = above.is_some_and(|(parent, item)| !project.has(parent, item));
        let col = match is_elsewhere {
            true => self.put_project(slice, (col, row), &project, dim) + 1,
            false => col,
        };
        let hidden = super::hidden_count(twig.hidden);
        let end = end.saturating_sub(display_width(&hidden));
        let col = self.put_agent(slice, (col, row), end, (key, item), text);
        let color = if twig.works { WORKING } else { QUIET };
        col..slice.put_str(col, row, &hidden, text.fg(color))
    }

    /// Writes what an agent is called, and returns the column after it. An agent
    /// goes by its worktree, or by its slug if it has none. Agents that share a
    /// worktree have both.
    fn put_agent(
        &self,
        slice: &mut GridSlice<'_>,
        (col, row): (u16, u16),
        end: u16,
        (key, item): (&Key, &Item),
        text: Style,
    ) -> u16 {
        let room = end.saturating_sub(col);
        if item.worktree.is_empty() {
            return slice.put_str(col, row, &shorten(&item.name, room), text);
        }
        // Only a plain row shows the worktree in a color of its own.
        let style = match text == fg(AGENT) {
            true => fg(WORKTREE),
            false => text,
        };
        if !self.shares_worktree(key, item) {
            return slice.put_str(col, row, &shorten(&item.label(), room), style);
        }
        let worktree = shorten(&item.label(), room / 2);
        let col = slice.put_str(col, row, &worktree, style) + 1;
        let name = shorten(&item.name, end.saturating_sub(col));
        slice.put_str(col, row, &name, text)
    }

    /// What the finder found, with the matched characters marked. A long text
    /// loses its start, so the name of a directory stays.
    fn found_row(
        &self,
        slice: &mut GridSlice<'_>,
        row: u16,
        found: &Candidate,
        query: &str,
        selected: bool,
    ) {
        let base = match selected {
            true => Style::new().bg(SELECTED),
            false => Style::new(),
        };
        slice.fill_row(row, base);
        let (icon, color) = match &found.place {
            Place::Agent(key) => self.glyph(key).unwrap_or((TERMINAL, QUIET)),
            Place::Space(_) => (TERMINAL, QUIET),
            Place::Past(_) => (ENDED, DIM),
            Place::Directory { .. } => (' ', QUIET),
        };
        slice.set(1, row, icon, base.fg(color));
        let matched = matched(query, &found.text);
        let name = match found.text.find("  ") {
            Some(title) => title,
            None => found.text.rfind(['/', ':']).map_or(0, |at| at + 1),
        };
        let quiet = base.fg(if selected {
            Color::AnsiValue(250)
        } else {
            QUIET
        });
        let mut room = slice.width().saturating_sub(4);
        let mut text = found.text.clone();
        if let Place::Past(key) = &found.place {
            let ago = self.ended_at_ms(key).map(age).unwrap_or_default();
            let width = display_width(&ago);
            slice.put_str(room + 3 - width.min(room), row, &ago, base.fg(DIM));
            // Its title says the most at the start.
            room = room.saturating_sub(width + 1);
            text = shorten(&text, room);
        }
        let mut skipped = display_width(&text).saturating_sub(room);
        let mut col = 3;
        if skipped > 0 {
            skipped += 1;
            col = slice.put_str(col, row, "…", quiet);
        }
        for (index, (at, c)) in text.char_indices().enumerate() {
            let mut buffer = [0; 4];
            let c = &*c.encode_utf8(&mut buffer);
            if skipped > 0 {
                skipped = skipped.saturating_sub(display_width(c));
                continue;
            }
            let style = if matched.binary_search(&(index as u32)).is_ok() {
                base.fg(MATCH).bold()
            } else if at >= name {
                base.fg(Color::White)
            } else {
                quiet
            };
            col = slice.put_str(col, row, c, style);
        }
    }
}

/// How an agent is: `●` works, or has news in violet, `○` waits for something
/// it started, or idles in grey, `◌` idles while processes of it still run, `?`
/// needs its user, and `✓` is done.
pub fn glyph(item: &Item, status: Status, selected: bool) -> (char, Color) {
    let idles = matches!(item.state, State::Idle | State::Completed | State::Ended(_));
    let color = match status {
        Status { stashed: true, .. } if !selected => DIM,
        _ if status.unread || item.state == State::NeedsYou => UNREAD,
        _ if !idles || item.background => WORKING,
        _ if selected => Color::White,
        _ => Color::DarkGrey,
    };
    let glyph = match item.state {
        State::Completed => '✓',
        State::NeedsYou => '?',
        _ if status.unread => '●',
        State::Working => '●',
        State::Idle if item.background => '◌',
        State::Waiting | State::Idle | State::Ended(_) => '○',
    };
    (glyph, color)
}

/// A model in a few characters: the letter and version of its name, and then the
/// first letter of its effort in a color of its own. `claude-opus-5-6` at `high`
/// is `o56h`, and `!` stands for the most.
fn short_model(model: &Model) -> (String, String, Color) {
    let name = model.name.rsplit('/').next().unwrap_or_default();
    let (mut letter, mut version) = (None, String::new());
    for word in name.split(['-', '_', ' ']).filter(|word| *word != "claude") {
        let number = match word.chars().next() {
            Some(first) if first.is_alphabetic() && letter.is_none() => {
                letter = Some(first.to_ascii_lowercase());
                word.trim_start_matches(char::is_alphabetic)
            }
            _ => word,
        };
        let digits = number.split(|c: char| !c.is_ascii_digit() && c != '.');
        let digits = digits.map(|part| part.replace('.', "")).next();
        // A long one is a date.
        version.extend(digits.filter(|digits| digits.len() < 3));
    }
    version.truncate(2);
    let (effort, color) = match &*model.effort {
        "off" => ("", QUIET),
        "max" => ("!", MAX),
        effort => {
            let color = match effort {
                "low" => LOW,
                "medium" => MEDIUM,
                "high" => HIGH,
                "xhigh" => MAX,
                "ultra" => ULTRA,
                _ => QUIET,
            };
            (effort.get(..1).unwrap_or_default(), color)
        }
    };
    let letter = letter.map(String::from).unwrap_or_default();
    (letter + &version, effort.into(), color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_a_letter_its_version_and_its_effort() {
        let short = |name: &str, effort: &str| {
            let (name, effort, _) = short_model(&Model {
                name: name.into(),
                effort: effort.into(),
            });
            name + &effort
        };
        assert_eq!(short("claude-opus-5-6[1m]", "high"), "o56h");
        assert_eq!(short("claude-haiku-4-5-20251001", "low"), "h45l");
        assert_eq!(short("claude-3-5-sonnet-20241022", "off"), "s35");
        assert_eq!(short("claude-code/opus", "medium"), "om");
        assert_eq!(short("codex/gpt-6.3-astra", "xhigh"), "g63x");
        assert_eq!(short("openrouter/qwen/qwen3-coder-480b", "max"), "q3!");
        assert_eq!(short("gpt-4o", ""), "g4");
    }
}
