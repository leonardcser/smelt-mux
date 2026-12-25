//! What the app looks like.

mod charts;

use std::io::{self, Write};
use std::sync::Arc;

use smelt_style::style::{Color, Style};
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;
use smelt_term::layout::{Constraint, LayoutTree, PaintId};
use smelt_term::{
    Axis, DividerStyles, Grid, HitRegistry, LayoutStyle, ResolvedLayout, Surface, TerminalSession,
    display_width,
};

use super::finder::{Candidate, Place, matched};
use super::keys::{Command, Place as Works, label};
use super::rows::{Row, Section, Tab};
use super::space::{Key, Space, Window};
use super::state::{Status, now_ms};
use super::{App, Ask, Hit, Link, Screen, Station};
use crate::places;
use crate::source::{Item, Kind, State};

const HEADER: PaintId = PaintId(1);
pub const LIST: PaintId = PaintId(2);
const PREVIEW: PaintId = PaintId(3);
const STATUS: PaintId = PaintId(4);
const PAGE: PaintId = PaintId(5);
const POPUP: PaintId = PaintId(6);
/// The first pane of the window in front.
pub const PANES: u64 = 100;

/// Lines, in the grays of smelt.
const RULE: Color = Color::AnsiValue(237);
const ACTIVE_RULE: Color = Color::AnsiValue(245);
/// Text that is there to be found, not to be read.
const DIM: Color = Color::AnsiValue(242);
const QUIET: Color = Color::AnsiValue(245);
const BAR: Color = Color::AnsiValue(234);
const BADGE: Color = Color::AnsiValue(237);
/// Behind the tab that shows.
const RAISED: Color = Color::AnsiValue(236);
const SELECTED: Color = Color::DarkGrey;
const AGENT: Color = rgb(234, 179, 8);
const WORKING: Color = rgb(217, 119, 6);
const UNREAD: Color = rgb(155, 155, 245);
const WORKTREE: Color = rgb(170, 100, 30);
const MATCH: Color = rgb(255, 140, 0);

/// Marks a window without an agent.
const TERMINAL: char = '>';
/// Marks an agent that does not run, and does once someone looks at it.
const ASLEEP: char = '◌';

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb { r, g, b }
}

fn fg(color: Color) -> Style {
    Style::new().fg(color)
}

pub fn draw<W: Write>(
    session: &mut TerminalSession<W>,
    surface: &mut Surface,
    app: &mut App,
) -> io::Result<()> {
    let (width, height) = session.size()?;
    if surface.terminal_size() != (width, height) {
        surface.set_terminal_size(width, height);
    }
    surface.set_layout(layout(app));
    let list = surface.paint_rect(LIST).map_or(0, |rect| rect.height);
    app.top = scrolled(app.rows.len(), app.cursor, list_rows(app, list), app.top);
    let mut hits = HitRegistry::new();
    let mut painter = Painter {
        app,
        hits: &mut hits,
    };
    let style = LayoutStyle {
        dividers: DividerStyles {
            normal: fg(RULE),
            active: fg(ACTIVE_RULE),
        },
        ..LayoutStyle::default()
    };
    let (theme, active) = (Arc::clone(surface.theme()), surface.active_split());
    let shown = surface.resolve_layout();
    let grid = surface.compositor_mut();
    grid.render_with(session.writer(), |grid| {
        shown.paint(grid, &theme, style, active, &mut |id, rect, grid| {
            painter.paint(id, &mut grid.slice_mut(rect));
        });
        painter.edges(grid, &shown);
    })?;
    app.layout = shown;
    app.hits = hits;
    Ok(())
}

fn layout(app: &App) -> LayoutTree {
    let row = |id| (Constraint::Length(1), LayoutTree::leaf(id));
    let fill = |tree| (Constraint::Fill, tree);
    if app.popup.is_some() {
        return LayoutTree::vbox(vec![fill(LayoutTree::leaf(POPUP)), row(STATUS)]);
    }
    let window = app.space().and_then(Space::window);
    let body = if app.help || app.screen == Screen::List && app.tab == Tab::Usage {
        LayoutTree::leaf(PAGE)
    } else if let (Screen::Front, Some(window)) = (app.screen, window) {
        return LayoutTree::vbox(vec![fill(window.layout(PANES)), row(STATUS)]);
    } else {
        let (list, preview) = (LayoutTree::leaf(LIST), LayoutTree::leaf(PREVIEW));
        LayoutTree::split(app.sidebar.clone(), list, preview)
    };
    LayoutTree::vbox(vec![row(HEADER), fill(body), row(STATUS)])
}

/// The first row to show, so `cursor` is in view.
fn scrolled(count: usize, cursor: usize, height: usize, top: usize) -> usize {
    let last = count.saturating_sub(height);
    let above = (cursor + 1).saturating_sub(height);
    // The head of the first group stays in view.
    let below = if cursor <= 1 { 0 } else { cursor };
    top.clamp(above, below.max(above)).min(last)
}

fn list_rows(app: &App, height: u16) -> usize {
    usize::from(height).saturating_sub(troubles(app).len())
}

/// The machines that cannot tell what runs, and why.
fn troubles(app: &App) -> Vec<String> {
    let troubles = app.stations.iter().filter_map(|station| {
        let mut links = station.feeds.iter().map(|feed| &feed.link);
        links.find_map(|link| match link {
            Link::Down(error) => Some(format!("{}: {error}", station.machine.name)),
            _ => None,
        })
    });
    troubles.collect()
}

struct Painter<'a> {
    app: &'a App,
    hits: &'a mut HitRegistry<Hit>,
}

impl Painter<'_> {
    fn paint(&mut self, id: PaintId, slice: &mut GridSlice<'_>) {
        match id {
            HEADER => self.header(slice),
            LIST if self.app.finder.is_some() => self.finder(slice),
            LIST => self.list(slice),
            PREVIEW => {
                let key = self.app.target();
                if let Some(key) = key {
                    self.program(slice, &key, self.app.typing);
                }
            }
            STATUS => self.status_line(slice),
            PAGE if self.app.help => self.help(slice),
            PAGE => self.usage(slice),
            POPUP => {
                if let Some(popup) = &self.app.popup {
                    self.hits.record(slice.grid_rect(), Hit::Popup);
                    let cursor = Some(Style::new().reverse());
                    popup.terminal.paint(slice, Style::new(), cursor);
                }
            }
            PaintId(id) => self.pane(slice, (id - PANES) as usize),
        }
    }

    fn header(&mut self, slice: &mut GridSlice<'_>) {
        slice.rule_h(0, fg(RULE));
        let mut col = 1;
        for tab in Tab::EACH {
            let is_shown = !self.app.help && self.app.tab == tab;
            col = self.pill(slice, (col, 0), tab.label(), is_shown, Hit::Tab(tab));
        }
        let machine = self.app.target().map(|key| key.machine);
        let station = machine.and_then(|name| self.app.station(&name));
        let station = station.unwrap_or(&self.app.stations[0]);
        let load = load(station, 0);
        let width: u16 = load.iter().map(|(text, _)| display_width(text)).sum();
        let at = slice.width().saturating_sub(width + 1);
        if at > col && self.app.tab != Tab::Usage && !self.app.help {
            put_all(slice, at, 0, &load, None);
        }
    }

    /// One of several to choose from, raised if it is the one that shows.
    fn pill(
        &mut self,
        slice: &mut GridSlice<'_>,
        (col, row): (u16, u16),
        label: &str,
        is_shown: bool,
        hit: Hit,
    ) -> u16 {
        let style = match is_shown {
            true => fg(Color::White).bg(RAISED).bold(),
            false => fg(DIM),
        };
        let end = slice.put_str(col, row, &format!(" {label} "), style);
        let place = Rect::new(col, row, end.saturating_sub(col), 1);
        self.hits.record_local(slice.grid_rect(), place, hit);
        end
    }

    /// A program that shows something, or why it does not.
    fn program(&mut self, slice: &mut GridSlice<'_>, key: &Key, focused: bool) {
        self.hits.record(slice.grid_rect(), Hit::Pane(key.clone()));
        let screen = self.app.views.get(key).and_then(|view| view.screen());
        if let Some(terminal) = screen {
            let reading = self.app.reading.filter(|_| focused);
            let cursor = Style::new().reverse();
            let shown =
                (focused && reading.is_none() && terminal.scrolled() == 0).then_some(cursor);
            terminal.paint(slice, Style::new(), shown);
            if let Some(reading) = reading {
                slice.restyle(reading.column, reading.row, cursor);
            }
            let scrolled = terminal.scrolled();
            if scrolled > 0 {
                let text = format!(" {scrolled} below ");
                let at = slice.width().saturating_sub(display_width(&text));
                slice.put_str(at, 0, &text, fg(Color::Black).bg(AGENT));
            }
        }
        if let Some(trouble) = self.app.trouble(key) {
            let row = slice.height().saturating_sub(1);
            let row = if screen.is_some() { row } else { row.min(1) };
            let text = shorten(&trouble, slice.width().saturating_sub(2));
            slice.fill_row(row, Style::new());
            slice.put_str(1, row, &text, fg(QUIET));
        }
    }

    /// A pane of the window in front.
    fn pane(&mut self, slice: &mut GridSlice<'_>, at: usize) {
        if let Some(window) = self.app.space().and_then(Space::window)
            && let Some(pane) = window.shown().get(at)
        {
            self.program(slice, &pane.key, pane.key == window.focus);
        }
    }

    /// Joins the dividers with the line of the header, and marks the ones
    /// around the focused pane.
    fn edges(&self, grid: &mut Grid, layout: &ResolvedLayout) {
        for split in layout.splits() {
            let line = split.divider.rect;
            let above = line.y.saturating_sub(1);
            if line.y == 1 && split.split.axis() == Axis::Horizontal {
                let mut cell = grid.slice_mut(Rect::new(line.x, above, 1, 1));
                cell.set(0, 0, '┬', fg(RULE));
            }
        }
        if let Some(window) = self.app.space().and_then(Space::window) {
            self.mark_focus(grid, layout, window);
        }
    }

    fn mark_focus(&self, grid: &mut Grid, layout: &ResolvedLayout, window: &Window) {
        let shown = window.shown();
        let at = shown.iter().position(|pane| pane.key == window.focus);
        let Some(at) = at else { return };
        let Some(focus) = layout.leaf_rect(PaintId(PANES + at as u64)) else {
            return;
        };
        // The cells next to it, with the corners.
        let columns = focus.x.saturating_sub(1)..=focus.right();
        let rows = focus.y.saturating_sub(1)..=focus.bottom();
        for split in layout.splits() {
            let mut line = split.divider.rect;
            if shown.len() == 2 {
                // It is next to both, so each has a half of it, like in tmux.
                let half = |size: u16| {
                    if at == 0 {
                        (0, size / 2)
                    } else {
                        (size / 2, size.div_ceil(2))
                    }
                };
                match split.split.axis() {
                    Axis::Horizontal => {
                        let (skip, size) = half(line.height);
                        (line.y, line.height) = (line.y + skip, size);
                    }
                    Axis::Vertical => {
                        let (skip, size) = half(line.width);
                        (line.x, line.width) = (line.x + skip, size);
                    }
                }
            }
            for y in (line.y..line.bottom()).filter(|y| rows.contains(y)) {
                for x in (line.x..line.right()).filter(|x| columns.contains(x)) {
                    let mut cell = grid.slice_mut(Rect::new(x, y, 1, 1));
                    cell.restyle(0, 0, fg(ACTIVE_RULE));
                }
            }
        }
    }

    fn list(&mut self, slice: &mut GridSlice<'_>) {
        let app = self.app;
        let height = list_rows(app, slice.height());
        let width = slice.width();
        for (row, trouble) in (height as u16..).zip(troubles(app)) {
            let trouble = shorten(&trouble, width.saturating_sub(2));
            slice.put_str(1, row, &trouble, fg(Color::Red));
        }
        if app.rows.is_empty() {
            let waits = |station: &Station| {
                let mut links = station.feeds.iter().map(|feed| &feed.link);
                links.any(|link| *link == Link::Waiting)
            };
            let text = match app.tab {
                _ if app.stations.iter().any(waits) => "",
                Tab::Agents => "no agents - a starts one, / finds a directory",
                _ => "no open projects - / finds one",
            };
            slice.put_str(1, 1, &shorten(text, width.saturating_sub(2)), fg(DIM));
            return;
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
        }
    }

    fn row(&self, slice: &mut GridSlice<'_>, row: u16, at: usize, selected: bool) {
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
            Row::Group {
                machine,
                project,
                branch,
            } => {
                let mut above = app.rows[..at].iter().rev();
                let stashed = above.find_map(|row| match row {
                    Row::Section(section, _) => Some(*section == Section::Stashed),
                    _ => None,
                });
                let base = match stashed {
                    Some(true) => base.dim(),
                    _ => base,
                };
                app.project_row(slice, row, (machine, project, branch), base);
            }
            Row::Space(space) => {
                let space = &app.saved.spaces[*space];
                let mut items = app.items.iter();
                let branch = items.find_map(|(key, item)| {
                    let there = space.is(&key.machine, &item.project);
                    let main = item.worktree.is_empty() && !item.branch.is_empty();
                    (there && main).then_some(&*item.branch)
                });
                let branch = branch.unwrap_or_default();
                app.project_row(slice, row, (&space.machine, &space.project, branch), base);
            }
            Row::Window(space, window) => {
                let at = *window;
                let window = &app.saved.spaces[*space].windows[at];
                let (glyph, color) = app.window_glyph(window);
                let col = slice.put_str(3, row, &format!("{glyph} "), base.fg(color));
                let col = slice.put_str(col, row, &format!("{} ", at + 1), base.fg(QUIET));
                let mut name = app.window_name(window);
                let others = window.panes.all().len() - 1;
                if others > 0 {
                    name.push_str(&format!(" +{others}"));
                }
                let name = shorten(&name, slice.width().saturating_sub(col + 1));
                slice.put_str(col, row, &name, base);
            }
            Row::Agent(key) => {
                if let Some(item) = app.items.get(key) {
                    app.agent_row(slice, row, (key, item), at, selected);
                }
            }
        }
    }

    fn finder(&mut self, slice: &mut GridSlice<'_>) {
        let Some(finder) = &self.app.finder else {
            return;
        };
        let (width, height) = (slice.width(), slice.height());
        // The best is at the bottom, next to the query.
        let rows = height.saturating_sub(2);
        let top = scrolled(finder.found.len(), finder.cursor, rows.into(), 0);
        for (up, at) in (top..finder.found.len()).take(rows.into()).enumerate() {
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
        let is_cut = stations.any(|station| station.places.len() >= places::MOST);
        let more = if is_cut { "+" } else { "" };
        let count = format!("{} of {}{more} ", finder.found.len(), finder.count());
        let at = width.saturating_sub(display_width(&count));
        slice.put_str(at, rows + 1, &count, fg(DIM));
        put_input(slice, 1, rows + 1, at.saturating_sub(3), &finder.query);
    }

    fn status_line(&mut self, slice: &mut GridSlice<'_>) {
        let app = self.app;
        let bar = Style::new().bg(BAR);
        slice.fill_row(0, bar);
        let badge = |slice: &mut GridSlice<'_>, text: &str, color| {
            slice.put_str(0, 0, &format!(" {text} "), fg(color).bg(BADGE).bold()) + 1
        };
        if let Some(popup) = &app.popup {
            let col = badge(slice, &popup.title, Color::White);
            if !popup.terminal.is_running() {
                let how = match popup.terminal.exit() {
                    Some(smelt_pty::Exit::Code(code)) => format!("ended with exit code {code}"),
                    Some(smelt_pty::Exit::Failed(error)) => error,
                    _ => "ended".into(),
                };
                slice.put_str(col, 0, &format!("{how}, any key closes it"), bar.fg(QUIET));
            }
            return;
        }
        if let Some(prompt) = &app.prompt {
            let (text, hint) = match prompt.ask {
                Ask::WindowName => ("rename window", "empty for its own name"),
                Ask::WindowNumber => ("move window to", "a number"),
            };
            let col = badge(slice, text, Color::White);
            let col = put_input(slice, col, 0, slice.width() / 2, &prompt.text) + 2;
            slice.put_str(col, 0, hint, bar.fg(DIM));
            return;
        }
        if !app.strokes.is_empty() && !app.is_repeating() {
            let col = badge(slice, &label(&app.strokes), AGENT);
            self.next_keys(slice, col);
            return;
        }
        if let Some(count) = app.count {
            badge(slice, &count.to_string(), AGENT);
            return;
        }
        let in_front = app.screen == Screen::Front && !app.help;
        let col = match app.space().filter(|_| in_front) {
            Some(space) => self.windows(slice, space),
            None => {
                let (text, color) = match (&app.finder, app.typing, app.anchor) {
                    _ if app.help => ("keys", Color::White),
                    (Some(_), ..) => ("find", Color::White),
                    (_, true, _) => ("typing", Color::Green),
                    (.., Some(_)) => ("select", Color::Yellow),
                    _ => (app.tab.label(), Color::White),
                };
                badge(slice, text, color)
            }
        };
        let right = self.right_side();
        let width: u16 = right.iter().map(|(text, _)| display_width(text)).sum();
        let at = slice.width().saturating_sub(width + 1);
        if let Some(message) = &app.message {
            let text = shorten(message, slice.width().saturating_sub(col + 1));
            slice.put_str(col, 0, &text, bar.fg(AGENT));
        } else if at > col {
            put_all(slice, at, 0, &right, Some(BAR));
        }
    }

    /// The windows of the project in front.
    fn windows(&mut self, slice: &mut GridSlice<'_>, space: &Space) -> u16 {
        let badge = Style::new().bg(BADGE).bold();
        let mut col = slice.put_str(0, 0, " ", badge);
        if let Some(color) = self.app.station(&space.machine).and_then(|at| at.color) {
            col = slice.put_str(col, 0, &space.machine, badge.fg(color));
            col = slice.put_str(col, 0, ":", badge.fg(Color::White));
        }
        let project = format!("{} ", space.project);
        col = slice.put_str(col, 0, &project, badge.fg(Color::White)) + 1;
        // As wide as they all fit, but still to be told apart.
        let names = space
            .windows
            .iter()
            .map(|window| self.app.window_name(window));
        let names: Vec<_> = names.map(|name| shorten(&name, 28)).collect();
        // The number, the glyph and the gap around each.
        let widths = names.iter().map(|name| display_width(name) + 6);
        let room = slice.width().saturating_sub(col + 12);
        let each = match widths.sum::<u16>() <= room {
            true => 28,
            false => (room / names.len().max(1) as u16).saturating_sub(6).max(4),
        };
        for (at, (window, name)) in space.windows.iter().zip(&names).enumerate() {
            let active = at == space.active;
            let style = match active {
                true => fg(Color::White).bg(BAR).bold(),
                false => fg(QUIET).bg(BAR),
            };
            let start = col;
            col = slice.put_str(col, 0, &format!("{} ", at + 1), style);
            let (glyph, color) = self.app.window_glyph(window);
            if glyph != TERMINAL {
                col = slice.put_str(col, 0, &format!("{glyph} "), style.fg(color));
            }
            let mut name = shorten(name, each);
            if window.zoomed {
                name.push_str(" Z");
            }
            col = slice.put_str(col, 0, &name, style);
            let place = Rect::new(start, 0, col.saturating_sub(start), 1);
            self.hits
                .record_local(slice.grid_rect(), place, Hit::Window(at));
            col += 2;
        }
        col
    }

    /// Hints, and how many agents want something.
    fn right_side(&self) -> Vec<(String, Style)> {
        let app = self.app;
        let mut parts = Vec::new();
        let mut hint = |key: &str, about: &str| {
            parts.push((key.to_owned(), fg(Color::White).bold()));
            parts.push((format!(" {about}  "), fg(DIM)));
        };
        let key = |command| app.keys.keys(Works::List, &command).unwrap_or_default();
        let front = |command| app.keys.keys(Works::Front, &command).unwrap_or_default();
        if app.reading.is_some() {
            hint("v", "select");
            hint("y", "copy");
            hint("q", "back");
        } else if app.help {
            hint("any key", "back");
        } else if app.finder.is_some() {
            hint("enter", "open");
            hint("esc", "back");
        } else if app.typing {
            hint("C-g", "back");
        } else if app.screen == Screen::List {
            match app.tab {
                Tab::Usage => hint("h l", "period"),
                Tab::Agents => hint(&key(Command::Type), "type"),
                Tab::Projects => {}
            }
            hint(&key(Command::Help), "keys");
        } else {
            let agents = app.items.iter();
            let calls = agents
                .filter(|(key, _)| app.kind(key) == Some(Kind::Agent))
                .filter(|(key, item)| app.saved.status(key, item).calls())
                .count();
            if calls > 0 {
                parts.push((format!("● {calls} "), fg(UNREAD)));
                parts.push(("  ".into(), fg(DIM)));
            } else {
                hint(&front(Command::Agents), "agents");
            }
        }
        if let Some((last, _)) = parts.last_mut() {
            last.truncate(last.trim_end().len());
        }
        parts
    }

    /// The bindings that may follow the keys so far. After the prefix that is
    /// nearly all of them, so only a few to start with show.
    fn next_keys(&self, slice: &mut GridSlice<'_>, mut col: u16) {
        let app = self.app;
        let in_list = app.screen == Screen::List && !app.typing;
        let end = slice.width();
        let all = app.strokes != [app.keys.prefix];
        for binding in app.keys.after(in_list, &app.strokes) {
            let is_first_step = matches!(
                binding.command,
                Command::Agents
                    | Command::Find
                    | Command::NewWindow { at_end: false }
                    | Command::Help
            );
            if !all && !is_first_step {
                continue;
            }
            let keys = label(&binding.strokes[app.strokes.len()..]);
            let width = display_width(&keys) + display_width(&binding.about) + 3;
            if col + width > end {
                break;
            }
            let bold = fg(Color::White).bg(BAR).bold();
            col = slice.put_str(col, 0, &keys, bold) + 1;
            col = slice.put_str(col, 0, &binding.about, fg(DIM).bg(BAR)) + 2;
        }
    }

    fn help(&mut self, slice: &mut GridSlice<'_>) {
        let rows = usize::from(slice.height().saturating_sub(1)).max(1);
        let mut lines = Vec::new();
        for (works, title) in [(Works::Front, "Everywhere"), (Works::List, "In the list")] {
            if !lines.is_empty() {
                lines.push(None);
            }
            lines.push(Some((title.to_owned(), String::new())));
            let mut known: Vec<(String, &str)> = Vec::new();
            for binding in self.app.keys.bindings.iter() {
                if binding.place != works {
                    continue;
                }
                let keys = label(&binding.strokes);
                // The same command on several keys is one line.
                match known.last_mut() {
                    Some((line, about)) if *about == binding.about => {
                        if !matches!(binding.command, Command::SelectWindow(_)) {
                            line.push_str(&format!(", {keys}"));
                        }
                    }
                    _ => known.push((keys, &binding.about)),
                }
            }
            let known = known.into_iter();
            lines.extend(known.map(|(keys, about)| Some((keys, about.to_owned()))));
        }
        let keys = lines.iter().flatten().map(|(keys, _)| display_width(keys));
        let keys = keys.max().unwrap_or(0) + 2;
        let abouts = lines
            .iter()
            .flatten()
            .map(|(_, about)| display_width(about));
        let column = keys + abouts.max().unwrap_or(0) + 3;
        for (at, line) in lines.iter().enumerate() {
            let Some((keys_text, about)) = line else {
                continue;
            };
            let (col, row) = (2 + (at / rows) as u16 * column, 1 + (at % rows) as u16);
            if about.is_empty() {
                slice.put_str(col, row, keys_text, fg(AGENT).bold());
            } else {
                slice.put_str(col, row, keys_text, fg(Color::White).bold());
                slice.put_str(col + keys, row, about, fg(QUIET));
            }
        }
    }
}

/// The rows of the list, and what names things.
impl App {
    fn item_status(&self, key: &Key) -> Option<Status> {
        let item = self.items.get(key)?;
        (self.kind(key) == Some(Kind::Agent)).then(|| self.saved.status(key, item))
    }

    /// How an agent is, or nothing for a terminal.
    fn glyph(&self, key: &Key) -> Option<(char, Color)> {
        self.item_status(key).map(|status| glyph(status, false))
    }

    fn window_glyph(&self, window: &Window) -> (char, Color) {
        let panes = window.panes.all().into_iter();
        let agents = panes.filter_map(|pane| self.item_status(&pane.key));
        let urgent = agents.min_by_key(|status| (!status.unread, !status.waiting, !status.working));
        match urgent {
            Some(status) => glyph(status, false),
            None if self.kind(&window.focus) == Some(Kind::Agent) => (ASLEEP, QUIET),
            None => (TERMINAL, QUIET),
        }
    }

    /// The name the user gave a window, or that of what has the focus in it.
    fn window_name(&self, window: &Window) -> String {
        if let Some(name) = &window.name {
            return name.clone();
        }
        if let Some(item) = self.items.get(&window.focus) {
            return item.label();
        }
        let mut panes = window.panes.all().into_iter();
        let known = panes.find(|pane| pane.key == window.focus && !pane.name.is_empty());
        known.map_or_else(|| "starting".into(), |pane| pane.name.clone())
    }

    /// Writes the name of a project, with its machine if that is another one.
    fn put_project(
        &self,
        slice: &mut GridSlice<'_>,
        (col, row): (u16, u16),
        (machine, project): (&str, &str),
        style: Style,
    ) -> u16 {
        let station = self.station(machine);
        let color = station.map_or(Some(DIM), |station| station.color);
        let down = station.is_some_and(|station| {
            let mut feeds = station.feeds.iter();
            feeds.any(|feed| matches!(feed.link, Link::Down(_)))
        });
        let mut col = col;
        if let Some(color) = color {
            let color = if down { Color::DarkGrey } else { color };
            col = slice.put_str(col, row, machine, style.fg(color));
            col = slice.put_str(col, row, ":", style);
        }
        slice.put_str(col, row, project, style)
    }

    fn project_row(
        &self,
        slice: &mut GridSlice<'_>,
        row: u16,
        (machine, project, branch): (&str, &str, &str),
        base: Style,
    ) {
        let style = base.fg(Color::White).bold();
        let col = self.put_project(slice, (1, row), (machine, project), style);
        let room = slice.width().saturating_sub(col + 2);
        if room >= 4 {
            let branch = shorten(branch, room);
            let at = slice.width().saturating_sub(display_width(&branch) + 1);
            slice.put_str(at, row, &branch, base.fg(Color::Green));
        }
    }

    fn agent_row(
        &self,
        slice: &mut GridSlice<'_>,
        row: u16,
        (key, item): (&Key, &Item),
        at: usize,
        selected: bool,
    ) {
        let status = self.saved.status(key, item);
        let (text, dim) = match (selected, status.stashed) {
            (true, _) => {
                let style = fg(Color::White).bg(SELECTED).bold();
                (style, style)
            }
            (_, true) => (fg(QUIET), fg(DIM)),
            _ => (fg(AGENT), fg(Color::DarkGrey)),
        };
        let (icon, color) = glyph(status, selected);
        let mut col = slice.put_str(3, row, &format!("{icon} "), text.fg(color));

        let age = match item.state {
            State::Working => String::new(),
            _ => age(item.finished_at_ms.unwrap_or(item.created_at_ms)),
        };
        let end = slice.width().saturating_sub(5);
        slice.put_str(end + 4 - display_width(&age).min(4), row, &age, dim);

        let name = shorten(&item.name, end.saturating_sub(col));
        slice.put_str(col, row, &name, text);
        if item.worktree.is_empty() {
            return;
        }
        // The worktrees line up for the agents of a project.
        let near = |row: &&Row| matches!(row, Row::Agent(_));
        let before = self.rows[..at].iter().rev().take_while(near);
        let after = self.rows[at..].iter().take_while(near);
        let widths = before.chain(after).filter_map(|row| match row {
            Row::Agent(key) => Some(display_width(&self.items.get(key)?.name)),
            _ => None,
        });
        let own = display_width(&name);
        let aligned = widths.max().unwrap_or(0);
        let room = end.saturating_sub(col);
        col += if aligned + 4 <= room { aligned } else { own } + 2;
        let room = end.saturating_sub(col);
        if room < 2 {
            return;
        }
        let style = if selected { dim } else { fg(WORKTREE) };
        slice.put_str(col, row, &shorten(&item.label(), room), style);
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
            Place::Space { .. } => (TERMINAL, QUIET),
            Place::Directory { .. } => (' ', QUIET),
        };
        slice.set(1, row, icon, base.fg(color));
        let text = &found.text;
        let matched = matched(query, text);
        let name = match text.find("  ") {
            Some(title) => title,
            None => text.rfind(['/', ':']).map_or(0, |at| at + 1),
        };
        let quiet = base.fg(if selected {
            Color::AnsiValue(250)
        } else {
            QUIET
        });
        let room = slice.width().saturating_sub(4);
        let mut skipped = display_width(text).saturating_sub(room);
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

/// How an agent is: `●` works, or has news in violet, `○` waits or idles, `✓`
/// is done.
fn glyph(status: Status, selected: bool) -> (char, Color) {
    let color = match status {
        Status { stashed: true, .. } if !selected => DIM,
        Status { unread: true, .. } => UNREAD,
        Status { working: true, .. } | Status { waiting: true, .. } => WORKING,
        _ if selected => Color::White,
        _ => Color::DarkGrey,
    };
    let glyph = match status {
        Status {
            completed: true, ..
        } => '✓',
        Status { unread: true, .. } | Status { working: true, .. } => '●',
        _ => '○',
    };
    (glyph, color)
}

/// How busy a machine is, after its name in at least `width` cells. The numbers
/// take the same room whatever they are.
fn load(station: &Station, width: u16) -> Vec<(String, Style)> {
    let color = station.color.unwrap_or(QUIET);
    let name = &station.machine.name;
    let gap = width.saturating_sub(display_width(name)).into();
    let mut parts = vec![(format!(" {name}{:gap$} ", ""), fg(color))];
    let Some(load) = station.load else {
        return parts;
    };
    let gpu = load.gpu.map(|gpu| ("gpu", gpu));
    let used = [("cpu", load.cpu), ("mem", load.memory), ("disk", load.disk)];
    for (name, used) in used.into_iter().chain(gpu) {
        let style = match used {
            95.. => fg(Color::Red).bold(),
            80.. => fg(Color::Yellow),
            _ => fg(QUIET),
        };
        parts.push((format!(" {name}"), fg(DIM)));
        parts.push((format!(" {used:>3}% "), style));
    }
    parts
}

fn put_all(
    slice: &mut GridSlice<'_>,
    mut col: u16,
    row: u16,
    parts: &[(String, Style)],
    bg: Option<Color>,
) -> u16 {
    for (text, style) in parts {
        let style = Style {
            bg: style.bg.or(bg),
            ..*style
        };
        col = slice.put_str(col, row, text, style);
    }
    col
}

/// A line of text that is typed, with the cursor at its end. A long one loses
/// its start.
fn put_input(slice: &mut GridSlice<'_>, col: u16, row: u16, room: u16, text: &str) -> u16 {
    let mut shown = text;
    while display_width(shown) > room {
        let mut chars = shown.chars();
        chars.next();
        shown = chars.as_str();
    }
    let col = slice.put_str(col, row, shown, fg(Color::White));
    slice.put_str(col, row, " ", Style::new().reverse());
    slice.set_terminal_cursor_position(col, row);
    col + 1
}

/// `text` in at most `width` cells.
fn shorten(text: &str, width: u16) -> String {
    if display_width(text) <= width {
        return text.to_owned();
    }
    let mut short = smelt_term::truncate_width(text, width.saturating_sub(1));
    if width > 0 {
        short.push('…');
    }
    short
}

/// How long ago something was, in its largest unit.
fn age(at_ms: u64) -> String {
    let seconds = now_ms().saturating_sub(at_ms) / 1000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m", seconds / 60),
        3_600..86_400 => format!("{}h", seconds / 3_600),
        _ => format!("{}d", seconds / 86_400),
    }
}
