//! What the app looks like.

mod charts;
mod machines;

use std::io::{self, Write};
use std::ops::Range;
use std::sync::Arc;

use smelt_style::style::{Color, Style};
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;
use smelt_term::layout::{Constraint, LayoutTree, PaintId};
use smelt_term::{
    Axis, Cell, DividerStyles, Grid, HitRegistry, LayoutStyle, ResolvedLayout, Surface,
    TerminalSession, display_width,
};

use super::finder::{Candidate, Place, Scope, matched};
use super::keys::{Command, Job, Place as Works, label};
use super::rows::{Row, Section, Tab};
use super::space::{Key, Space, Window};
use super::state::{Status, now_ms};
use super::{App, Ask, Hit, Link, Screen, Station};
use crate::config::Checkout;
use crate::places;
use crate::source::{Item, Model, State};

pub const LIST: PaintId = PaintId(1);
pub const PREVIEW: PaintId = PaintId(2);
pub const STATUS: PaintId = PaintId(3);
const PAGE: PaintId = PaintId(4);
const POPUP: PaintId = PaintId(5);
/// The first pane of the window in front.
pub const PANES: u64 = 100;

/// The column where what a project has starts.
const LEFT: u16 = 3;

/// Lines, in the grays of smelt.
const RULE: Color = Color::AnsiValue(237);
const TREE: Color = Color::AnsiValue(239);
const ACTIVE_RULE: Color = Color::AnsiValue(245);
/// Text that is there to be found, not to be read.
const DIM: Color = Color::AnsiValue(242);
const QUIET: Color = Color::AnsiValue(245);
const BAR: Color = Color::AnsiValue(234);
const BADGE: Color = Color::AnsiValue(237);
/// Behind the tab that shows.
const RAISED: Color = Color::AnsiValue(236);
const SELECTED: Color = Color::AnsiValue(238);
const AGENT: Color = rgb(234, 179, 8);
const WORKING: Color = rgb(217, 119, 6);
const UNREAD: Color = rgb(155, 155, 245);
const WORKTREE: Color = rgb(170, 100, 30);
const COST: Color = rgb(74, 170, 110);
const MATCH: Color = rgb(255, 140, 0);

// The efforts of a model, in the colors of smelt.
const LOW: Color = Color::AnsiValue(75);
const MEDIUM: Color = Color::AnsiValue(214);
const HIGH: Color = Color::AnsiValue(203);
const MAX: Color = Color::AnsiValue(196);
const ULTRA: Color = Color::AnsiValue(201);

/// The narrowest list that has room for the models of the agents.
const MODELS_FROM: u16 = 32;
/// The cells for one, `o56h`.
const MODEL: u16 = 4;

/// The cells that the name of a window may take on the status line.
const WINDOW: u16 = 20;
/// Marks a window without an agent.
const TERMINAL: char = '>';
/// Marks an agent that ended.
const ENDED: char = '○';
/// Marks a conversation that resumes when opened.
const ASLEEP: char = 'z';

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb { r, g, b }
}

fn fg(color: Color) -> Style {
    Style::new().fg(color)
}

/// What became of a frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    /// The one before stays, until the programs have drawn for their new sizes.
    Held,
    /// Nothing changed since the one before.
    Same,
    New,
}

pub fn draw<W: Write>(
    session: &mut TerminalSession<W>,
    surface: &mut Surface,
    app: &mut App,
) -> io::Result<Frame> {
    let (width, height) = session.size()?;
    if surface.terminal_size() != (width, height) {
        surface.set_terminal_size(width, height);
    }
    surface.set_layout(layout(app));
    let shown = surface.resolve_layout();
    if resize(app, &shown) {
        return Ok(Frame::Held);
    }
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
    let grid = surface.compositor_mut();
    let mut output = Output {
        terminal: session.writer(),
        is_used: false,
    };
    grid.render_with(&mut output, |grid| {
        shown.paint(grid, &theme, style, active, &mut |id, rect, grid| {
            painter.paint(id, &mut grid.slice_mut(rect));
        });
        if let Some(window) = painter.app.space().and_then(Space::window) {
            painter.mark_focus(grid, &shown, window);
        }
    })?;
    let frame = match output.is_used {
        true => Frame::New,
        false => Frame::Same,
    };
    app.layout = shown;
    app.hits = hits;
    Ok(frame)
}

/// Gives the programs in view their sizes. Returns whether one is about to draw
/// for a new one.
fn resize(app: &mut App, layout: &ResolvedLayout) -> bool {
    let window = app.space().and_then(Space::window);
    let panes = window.map_or_else(Vec::new, Window::shown);
    let shown = layout.leaves().filter_map(|(id, rect)| {
        let key = match id {
            PREVIEW => app.target()?,
            PaintId(id) => {
                let at = id.checked_sub(PANES)?;
                panes.get(at as usize)?.key.clone()
            }
        };
        Some((key, (rect.width, rect.height)))
    });
    let shown: Vec<_> = shown.collect();
    app.launch(&shown);
    let adapting = shown.iter().map(|(key, size)| app.views.resize(key, *size));
    adapting.fold(false, |some, one| some | one)
}

/// Notices whether anything is written to the terminal.
struct Output<'a, W> {
    terminal: &'a mut W,
    is_used: bool,
}

impl<W: Write> Write for Output<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.is_used |= !bytes.is_empty();
        self.terminal.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.terminal.flush()
    }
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
    LayoutTree::vbox(vec![fill(body), row(STATUS)])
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

/// The machines that cannot tell what runs, and why, what is old and which
/// machines are offline.
fn troubles(app: &App) -> Vec<(String, Color)> {
    let troubles = app.stations.iter().filter_map(|station| {
        let error = station.trouble()?;
        Some((format!("{}: {error}", station.machine.name), Color::Red))
    });
    let builds = app.other_builds().into_iter();
    let builds = builds.map(|text| (text, Color::Yellow));
    let offline = app.stations.iter().filter(|station| station.is_offline());
    let offline: Vec<_> = offline.map(|it| it.machine.name.as_str()).collect();
    let offline = (!offline.is_empty()).then(|| (format!("offline: {}", offline.join(", ")), DIM));
    let old = app.is_old.then(|| {
        let text = "smelt-mux updated, restarts while you are away";
        (text.to_owned(), Color::Yellow)
    });
    troubles.chain(old).chain(builds).chain(offline).collect()
}

struct Painter<'a> {
    app: &'a App,
    hits: &'a mut HitRegistry<Hit>,
}

impl Painter<'_> {
    fn paint(&mut self, id: PaintId, slice: &mut GridSlice<'_>) {
        if id == LIST {
            self.hits.record(slice.grid_rect(), Hit::Sidebar);
        }
        match id {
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

    /// One of several to choose from, raised if it is the one that shows.
    fn pill(
        &mut self,
        slice: &mut GridSlice<'_>,
        (col, row): (u16, u16),
        label: &str,
        is_shown: bool,
        hit: Hit,
    ) -> u16 {
        // On the status line it keeps the color behind it.
        let base = slice.cell(col, row).map_or_else(Style::new, Cell::style);
        let style = match is_shown {
            true => fg(Color::White).bg(RAISED).bold(),
            false => base.fg(DIM),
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
        let picture = self.app.views.picture(key);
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
        } else if let Some(picture) = picture {
            picture.paint(slice);
        }
        if let Some(trouble) = self.app.trouble(key) {
            let row = slice.height().saturating_sub(1);
            let is_empty = screen.is_none() && picture.is_none();
            let row = if is_empty { row.min(1) } else { row };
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

    /// Marks the dividers around the focused pane.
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
        for (row, (trouble, color)) in (height as u16..).zip(troubles(app)) {
            let trouble = shorten(&trouble, width.saturating_sub(2));
            slice.put_str(1, row, &trouble, fg(color));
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
            if let Some(twig) = row_at.agent().and_then(|key| app.twigs.get(key))
                && let Some(parent) = &twig.parent
            {
                let place = Rect::new(LEFT, row, display_width(&twig.gutter), 1);
                let hit = Hit::Fold(parent.clone());
                self.hits.record_local(slice.grid_rect(), place, hit);
            }
        }
    }

    fn row(&mut self, slice: &mut GridSlice<'_>, row: u16, at: usize, selected: bool) {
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
                let col = slice.put_str(LEFT, row, &format!("{glyph} "), base.fg(color));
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
                if let Some(item) = app.item(key) {
                    let hidden = app.agent_row(slice, row, (key, item), selected);
                    let place = Rect::new(hidden.start, row, hidden.end - hidden.start, 1);
                    let hit = Hit::Fold(key.clone());
                    self.hits.record_local(slice.grid_rect(), place, hit);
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
        if let Some(question) = &app.question {
            let text = shorten(&question.text, slice.width().saturating_sub(24));
            let col = slice.put_str(1, 0, &text, bar.fg(AGENT).bold()) + 2;
            let col = question.answers.iter().fold(col, |col, answer| {
                let col = slice.put_str(col, 0, answer.key, bar.fg(Color::White).bold());
                slice.put_str(col, 0, &format!(" {}  ", answer.text), bar.fg(DIM))
            });
            let col = slice.put_str(col, 0, "any key", bar.fg(Color::White).bold());
            slice.put_str(col, 0, " no", bar.fg(DIM));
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
        // After the prefix all stays as it is, like in tmux.
        if !app.strokes.is_empty() && app.strokes[0] != app.keys.prefix {
            let col = badge(slice, &label(&app.strokes), AGENT);
            self.next_keys(slice, col);
            return;
        }
        if let Some(count) = app.count {
            badge(slice, &count.to_string(), AGENT);
            return;
        }
        let in_front = app.screen == Screen::Front && !app.help;
        let mode = match (&app.finder, app.typing, app.anchor) {
            _ if app.help => Some(("KEYS", Color::White)),
            (Some(finder), ..) if finder.typing => match finder.scope {
                Scope::Places => Some(("FIND", Color::White)),
                Scope::Past => Some(("HISTORY", Color::White)),
            },
            (Some(_), ..) => Some(("NORMAL", Color::White)),
            (_, true, _) => Some(("INSERT", Color::Green)),
            (.., Some(_)) => Some(("SELECT", Color::Yellow)),
            _ => None,
        };
        let col = match (app.space().filter(|_| in_front), mode) {
            (Some(space), _) => self.windows(slice, space),
            (None, Some((text, color))) => badge(slice, text, color),
            (None, None) => Tab::EACH.into_iter().fold(0, |col, tab| {
                let is_shown = app.tab == tab;
                self.pill(slice, (col, 0), tab.label(), is_shown, Hit::Tab(tab))
            }),
        };
        let upload = app.target().and_then(|key| Some(&app.upload(&key)?.about));
        if let Some(message) = app.message.as_ref().or(upload) {
            let text = shorten(message, slice.width().saturating_sub(col + 2));
            slice.put_str(col + 1, 0, &text, bar.fg(AGENT));
            return;
        }
        // The load makes room for the hints first.
        let hints = self.hints();
        let mut all = self.load();
        all.extend(hints.iter().cloned());
        for parts in [all, hints] {
            let width: u16 = parts.iter().map(|(text, _)| display_width(text)).sum();
            let at = slice.width().saturating_sub(width + 1);
            if at > col {
                put_all(slice, at, 0, &parts, Some(BAR));
                return;
            }
        }
    }

    /// How busy the machine is that the user looks at.
    fn load(&self) -> Vec<(String, Style)> {
        let app = self.app;
        if app.help || app.finder.is_some() || app.screen == Screen::List && app.tab == Tab::Usage {
            return Vec::new();
        }
        let machine = app.target().map(|key| key.machine);
        let station = machine.and_then(|name| app.station(&name));
        let mut parts = measures(station.unwrap_or(&app.stations[0]), 0, 80);
        parts.push(("   ".into(), Style::new()));
        parts
    }

    /// The windows of the project in front. One with an agent shows how it
    /// is, one with a terminal its program, and both the name the user gave them.
    fn windows(&mut self, slice: &mut GridSlice<'_>, space: &Space) -> u16 {
        let badge = Style::new().bg(BADGE).bold();
        let mut col = slice.put_str(0, 0, " ", badge);
        if let Some(color) = self.app.station(&space.machine).and_then(|at| at.color) {
            col = slice.put_str(col, 0, &space.machine, badge.fg(color));
            col = slice.put_str(col, 0, ":", badge.fg(Color::White));
        }
        let project = format!("{} ", space.project);
        col = slice.put_str(col, 0, &project, badge.fg(Color::White)) + 1;
        for (at, window) in space.windows.iter().enumerate() {
            let active = at == space.active;
            let style = match active {
                true => fg(Color::White).bg(BAR).bold(),
                false => fg(QUIET).bg(BAR),
            };
            let start = col;
            col = slice.put_str(col, 0, &(at + 1).to_string(), style);
            let (glyph, color) = self.app.window_glyph(window);
            let is_agent = glyph != TERMINAL;
            if is_agent {
                col = slice.put_str(col, 0, &format!(" {glyph}"), style.fg(color));
            }
            if !is_agent || window.name.is_some() {
                let name = shorten(&self.app.window_name(window), WINDOW);
                col = slice.put_str(col, 0, &format!(" {name}"), style);
            }
            if window.zoomed {
                col = slice.put_str(col, 0, " Z", style);
            }
            let place = Rect::new(start, 0, col.saturating_sub(start), 1);
            self.hits
                .record_local(slice.grid_rect(), place, Hit::Window(at));
            col += 2;
        }
        col
    }

    /// Hints, and how many agents want something.
    fn hints(&self) -> Vec<(String, Style)> {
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
        } else if let Some(finder) = &app.finder {
            if finder.typing {
                hint("enter", "open");
                hint("C-t", "new terminal");
                hint("esc", "normal");
            } else {
                hint(
                    &key(Command::Work(Job::CopyPath, Checkout::Selected)),
                    "copy path",
                );
                hint(&key(Command::Type), "type");
                hint("esc", "back");
            }
        } else if app.typing {
            hint("C-g", "back");
        } else if app.screen == Screen::List {
            match app.tab {
                Tab::Usage => {
                    hint("h l", "period");
                    hint("j k", "tokens or cost");
                    hint("H L", "load");
                }
                Tab::Agents => hint(&key(Command::Type), "insert"),
                Tab::Projects => {}
            }
            hint(&key(Command::Help), "keys");
        } else {
            let calls = app
                .agents()
                .filter(|(key, item)| app.status(key, item).calls())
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

    /// The bindings that may follow the keys so far.
    fn next_keys(&self, slice: &mut GridSlice<'_>, mut col: u16) {
        let app = self.app;
        let in_list = app.is_in_list();
        let end = slice.width();
        for binding in app.keys.after(in_list, &app.strokes) {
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
                match known.iter_mut().find(|(_, about)| *about == binding.about) {
                    Some((line, _)) => {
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
    fn agent(&self, key: &Key) -> Option<(&Item, Status)> {
        let key = self.subject(key);
        let item = self.item(key)?;
        (self.is_agent(key) && !self.sleeping(key)).then(|| (item, self.status(key, item)))
    }

    /// How an agent is, or nothing for a terminal without one.
    fn glyph(&self, key: &Key) -> Option<(char, Color)> {
        let (item, status) = self.agent(key)?;
        Some(glyph(item, status, false))
    }

    fn window_glyph(&self, window: &Window) -> (char, Color) {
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
        let above = twig.parent.and_then(|parent| {
            let project = &self.item(&parent)?.project;
            Some((parent.machine, project))
        });
        let is_elsewhere = above.is_some_and(|above| above != (key.machine.clone(), &item.project));
        let col = match is_elsewhere {
            true => self.put_project(slice, (col, row), (&key.machine, &item.project), dim) + 1,
            false => col,
        };
        let hidden = match twig.hidden {
            0 => String::new(),
            count => format!(" +{count}"),
        };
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
            Place::Space { .. } => (TERMINAL, QUIET),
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
fn glyph(item: &Item, status: Status, selected: bool) -> (char, Color) {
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

/// How busy a machine is, after its name in at least `width` cells. The numbers
/// take the same room whatever they are.
fn load(station: &Station, width: u16) -> Vec<(String, Style)> {
    measures(station, width, 0)
}

/// The same, but the disk only once it is `disk_from` percent full.
fn measures(station: &Station, width: u16, disk_from: u8) -> Vec<(String, Style)> {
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
        if name == "disk" && used < disk_from {
            continue;
        }
        parts.push((format!(" {name}"), fg(DIM)));
        parts.push((format!(" {used:>3}% "), level(used)));
    }
    parts
}

/// How to show that `used` percent of something are.
fn level(used: u8) -> Style {
    match used {
        95.. => fg(Color::Red).bold(),
        80.. => fg(Color::Yellow),
        _ => fg(QUIET),
    }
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
    let col = put_end(slice, col, row, room, text, fg(Color::White));
    slice.put_str(col, row, " ", Style::new().reverse());
    slice.set_terminal_cursor_position(col, row);
    col + 1
}

/// As much of the end of `text` as fits in `room` cells.
fn put_end(
    slice: &mut GridSlice<'_>,
    col: u16,
    row: u16,
    room: u16,
    text: &str,
    style: Style,
) -> u16 {
    let mut shown = text;
    while display_width(shown) > room {
        let mut chars = shown.chars();
        chars.next();
        shown = chars.as_str();
    }
    slice.put_str(col, row, shown, style)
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
