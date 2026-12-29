//! What the app looks like.

mod charts;
mod keys;
mod light;
mod list;
mod machines;
mod status;
mod text;

use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;

use smelt_style::palette;
use smelt_style::style::{Color, Style};
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;
use smelt_term::layout::{Constraint, LayoutTree, NoopSizer, PaintId, SplitSize};
use smelt_term::{
    Axis, Cell, DividerStyles, Grid, HitRegistry, LayoutStyle, ResolvedLayout, Surface,
    TerminalSession, display_width,
};
use smelt_term::{Split, SplitOptions};

use super::overlay::Overlay;
use super::rows::Tab;
use super::space::{Key, Space, Window};
use super::{App, Hit, Screen, Station};
use text::shorten;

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

/// Marks a window without an agent.
const TERMINAL: char = '>';
const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb { r, g, b }
}

fn hidden_count(count: usize) -> String {
    match count {
        0 => String::new(),
        count => format!(" +{count}"),
    }
}

fn fg(color: Color) -> Style {
    Style::new().fg(color)
}

/// The style of what the app writes next to programs.
fn beside(color: Color) -> Style {
    match palette::terminal().is_light() {
        true => light::on_light(fg(color)),
        false => fg(color),
    }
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
        app.reading = None;
        app.under_keys = None;
    }
    let mut output = Output {
        terminal: session.writer(),
        is_used: false,
    };
    if let Some(reading) = &app.reading {
        surface
            .compositor_mut()
            .render_with(&mut output, |grid| reading.paint(grid))?;
        return Ok(if output.is_used {
            Frame::New
        } else {
            Frame::Same
        });
    }
    surface.set_layout(layout(app));
    let shown = surface.resolve_layout();
    // Resolve separately so dragging a preview divider cannot resize a real pane.
    let preview = shown.leaf_rect(PREVIEW).and_then(|area| {
        let windows = app.preview_windows()?;
        let layout = tiles(windows, area, &mut 0)?.resolve(area, &NoopSizer);
        let keys: Vec<_> = windows
            .iter()
            .flat_map(|w| w.panes.all())
            .map(|p| p.key.clone())
            .collect();
        Some((layout, keys))
    });
    if resize(app, &shown, preview.as_ref()) {
        return Ok(Frame::Held);
    }
    if let Some(rect) = surface.paint_rect(LIST) {
        if let Some(finder) = &mut app.finder {
            finder.scroll(finder_rows(rect.height).into());
        } else {
            // Keep the first group heading in view when its first item is selected.
            let top = if app.cursor <= 1 { 0 } else { app.top };
            let rows = usize::from(rect.height).saturating_sub(troubles(app).len());
            app.top = scrolled(app.rows.len(), app.cursor, rows, top);
        }
    }
    if let Some(page) = surface.paint_rect(PAGE) {
        let pages = keys::help_pages(app, page.width, page.height);
        if let Some(Overlay::Help(page)) = &mut app.overlay {
            page.turn_within(pages);
        }
    }
    let mut hits = HitRegistry::new();
    let mut painter = Painter {
        app,
        hits: &mut hits,
    };
    let style = LayoutStyle {
        dividers: DividerStyles {
            normal: beside(RULE),
            active: beside(ACTIVE_RULE),
        },
        ..LayoutStyle::default()
    };
    let (theme, active) = (Arc::clone(surface.theme()), surface.active_split());
    let grid = surface.compositor_mut();
    let mut under_keys = None;
    grid.render_with(&mut output, |grid| {
        shown.paint(grid, &theme, style, active, &mut |id, rect, grid| {
            if id == PREVIEW
                && let Some((layout, keys)) = &preview
            {
                layout.paint(grid, &theme, style, None, &mut |id, rect, grid| {
                    painter.program(&mut grid.slice_mut(rect), &keys[id.0 as usize], false);
                });
            } else {
                painter.paint(id, &mut grid.slice_mut(rect));
            }
        });
        if let Some(window) = painter.app.space().and_then(Space::window) {
            painter.mark_focus(grid, &shown, window);
        }
        if let Some(top) = painter.app.machine_top {
            painter.machine_panel(&mut grid.as_mut_slice(), top);
        } else if painter.app.overlay.is_none()
            && painter.app.next_keys_in() == Some(Duration::ZERO)
        {
            under_keys = Some(grid.clone());
            painter.prefix_keys(&mut grid.slice_mut(Rect::new(0, 0, width, height)));
        }
    })?;
    let frame = match output.is_used {
        true => Frame::New,
        false => Frame::Same,
    };
    app.under_keys = under_keys;
    app.layout = shown;
    app.hits = hits;
    Ok(frame)
}

/// Gives the programs in view their sizes. Returns whether one is about to draw
/// for a new one.
fn resize(
    app: &mut App,
    layout: &ResolvedLayout,
    preview: Option<&(ResolvedLayout, Vec<Key>)>,
) -> bool {
    let window = app.space().and_then(Space::window);
    let panes = window.map_or_else(Vec::new, Window::shown);
    let shown = layout.leaves().filter_map(|(id, rect)| {
        let key = match id {
            PREVIEW if preview.is_some() => return None,
            PREVIEW => app.target()?,
            PaintId(id) => {
                let at = id.checked_sub(PANES)?;
                panes.get(at as usize)?.key.clone()
            }
        };
        Some((key, (rect.width, rect.height)))
    });
    let mut shown: Vec<_> = shown.collect();
    if let Some((layout, keys)) = preview {
        shown.extend(
            layout
                .leaves()
                .map(|(id, rect)| (keys[id.0 as usize].clone(), (rect.width, rect.height))),
        );
    }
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
    if matches!(app.overlay, Some(Overlay::Popup(_))) {
        return LayoutTree::vbox(vec![fill(LayoutTree::leaf(POPUP)), row(STATUS)]);
    }
    let window = app.space().and_then(Space::window);
    let body = if app.is_covered() || app.screen == Screen::List && app.tab == Tab::Usage {
        LayoutTree::leaf(PAGE)
    } else if let (Screen::Front, Some(window)) = (app.screen, window) {
        return LayoutTree::vbox(vec![fill(window.layout(PANES)), row(STATUS)]);
    } else {
        let (list, preview) = (LayoutTree::leaf(LIST), LayoutTree::leaf(PREVIEW));
        LayoutTree::split(app.sidebar.clone(), list, preview)
    };
    LayoutTree::vbox(vec![fill(body), row(STATUS)])
}

/// Keep window order across rows, giving a short last row the full width.
fn tiles(windows: &[Window], area: Rect, next: &mut u64) -> Option<LayoutTree> {
    if windows.is_empty() {
        return None;
    }
    let aspect = f64::from(area.width) / f64::from(area.height.max(1));
    let count = windows.len();
    let columns = ((count as f64 * aspect / 3.0).sqrt().round() as usize).clamp(1, count);
    Some(tile_rows(windows, columns, next))
}

fn tile_rows(windows: &[Window], columns: usize, next: &mut u64) -> LayoutTree {
    if let [window] = windows {
        return window.panes.layout(next);
    }
    let rows = windows.len().div_ceil(columns);
    let (axis, units, stride) = if rows > 1 {
        (Axis::Vertical, rows, columns)
    } else {
        (Axis::Horizontal, windows.len(), 1)
    };
    let half = units / 2;
    let (first, second) = windows.split_at(half * stride);
    let rule = beside(ACTIVE_RULE);
    let options = SplitOptions {
        size: SplitSize::ratio(half as u16, units as u16).unwrap_or_default(),
        styles: Some(DividerStyles {
            normal: rule,
            active: rule,
        }),
        ..SplitOptions::default()
    };
    LayoutTree::split(
        Split::new(axis, options),
        tile_rows(first, columns, next),
        tile_rows(second, columns, next),
    )
}

/// The first row to show, so `cursor` is in view.
pub(super) fn scrolled(count: usize, cursor: usize, height: usize, offset: usize) -> usize {
    if height == 0 {
        return offset;
    }
    let first = (cursor + 1).saturating_sub(height);
    offset
        .clamp(first, cursor)
        .min(count.saturating_sub(height))
}

fn finder_rows(height: u16) -> u16 {
    // Reserve the separator and query line.
    height.saturating_sub(2)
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
    let old = app.is_old.then(|| {
        let text = "smelt-mux updated, restarts while you are away";
        (text.to_owned(), Color::Yellow)
    });
    let offline: Vec<_> = app
        .stations
        .iter()
        .filter(|s| s.is_offline())
        .map(|s| s.machine.name.as_str())
        .collect();
    let offline = (!offline.is_empty()).then(|| (format!("offline: {}", offline.join(", ")), DIM));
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
                } else if self.app.is_blank() {
                    self.welcome(slice);
                }
            }
            STATUS => self.status_line(slice),
            PAGE => match self.app.overlay {
                Some(Overlay::Help(page)) => self.help(slice, page),
                _ => self.usage(slice),
            },
            POPUP => {
                if let Some(Overlay::Popup(popup)) = &self.app.overlay {
                    self.hits.record(slice.grid_rect(), Hit::Popup);
                    let cursor = Some(Style::new().reverse());
                    popup.terminal.paint(slice, Style::new(), cursor);
                }
            }
            PaintId(id) => self.pane(slice, (id - PANES) as usize),
        }
        if matches!(id, LIST | STATUS | PAGE) {
            light::adapt(slice);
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
            let shown = (focused && terminal.scrolled() == 0).then_some(Style::new().reverse());
            terminal.paint(slice, Style::new(), shown);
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
            slice.put_str(1, row, &text, beside(QUIET));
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
                    cell.restyle(0, 0, beside(ACTIVE_RULE));
                }
            }
        }
    }
}

/// How busy a machine is, after its name in `width` cells. The numbers
/// take the same room whatever they are.
fn load(station: &Station, width: u16) -> Vec<(String, Style)> {
    let color = station.color.unwrap_or(QUIET);
    let name = shorten(&station.machine.name, width);
    let gap = width.saturating_sub(display_width(&name)).into();
    let mut parts = vec![(format!(" {name}{:gap$} ", ""), fg(color))];
    parts.extend(readings(station));
    parts
}

fn readings(station: &Station) -> Vec<(String, Style)> {
    let mut parts = Vec::new();
    let Some(load) = station.load else {
        return parts;
    };
    let gpu = load.gpu.map(|gpu| ("gpu", gpu));
    let used = [("cpu", load.cpu), ("mem", load.memory), ("disk", load.disk)];
    for (name, used) in used.into_iter().chain(gpu) {
        parts.push((format!(" {name}"), fg(DIM)));
        parts.push((format!(" {used:>3}% "), level(used)));
    }
    parts
}

const CRITICAL: u8 = 95;

/// How to show that `used` percent of something are.
fn level(used: u8) -> Style {
    match used {
        CRITICAL.. => fg(Color::Red).bold(),
        80.. => fg(Color::Yellow),
        _ => fg(QUIET),
    }
}

#[tokio::test]
async fn the_list_shows_key_hints_and_the_focused_pane_warns_about_disk_space() {
    use crate::load::Load;
    use crate::source::{Item, News};

    let mut app = super::tests::app();
    let machine = app.stations[0].machine.name.clone();
    let source = app.stations[0].feeds[1].source.name().to_owned();
    let item = Item {
        id: "one".into(),
        project: "project".into(),
        ..Item::default()
    };
    app.learn(0, 1, News::Items(vec![item]));
    app.stations[0].load = Some(Load {
        cpu: 99,
        memory: 98,
        gpu: Some(97),
        disk: 94,
        ..Load::default()
    });
    let render = |app: &App, id, height| {
        let mut grid = Grid::new(120, height);
        let mut hits = HitRegistry::new();
        Painter {
            app,
            hits: &mut hits,
        }
        .paint(id, &mut grid.slice_mut(Rect::new(0, 0, 120, height)));
        let mut text = String::new();
        for row in 0..height {
            for cell in grid.row(row) {
                text.push_str(cell.symbol.as_str());
            }
        }
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    app.show_list(Tab::Agents);
    assert!(!render(&app, LIST, 20).contains("cpu 99%"));
    let hints = render(&app, STATUS, 1);
    assert!(hints.ends_with("? keys"), "{hints}");
    app.show_list(Tab::Usage);
    assert!(!render(&app, STATUS, 1).contains('%'));
    app.open(&Key {
        machine,
        source,
        id: "one".into(),
    });
    let status = render(&app, STATUS, 1);
    assert!(!status.contains('%'));
    assert!(!status.contains("C-a j"));
    app.hear(0, crate::monitor::About::Latency(Some(24)));
    assert_eq!(render(&app, STATUS, 1), status);
    app.stations[0].machine.here = false;
    assert!(render(&app, STATUS, 1).ends_with("● 24ms"));
    app.stations[0].load.as_mut().unwrap().disk = 95;
    let status = render(&app, STATUS, 1);
    assert!(status.ends_with("disk 95% ● 24ms"), "{status}");
    assert_eq!(status.matches('%').count(), 1);

    app.learn(0, 1, News::Lost(crate::machine::OFFLINE.into()));
    assert!(!render(&app, STATUS, 1).contains("24ms"));
    app.show_list(Tab::Agents);
    let notice = format!("offline: {}", app.stations[0].machine.name);
    assert!(render(&app, LIST, 20).ends_with(&notice));
    assert_eq!(render(&app, STATUS, 1), hints);
}

#[test]
fn tiles_fill_the_preview_with_only_internal_dividers() {
    let pane = |id: &str| crate::app::space::Pane {
        key: Key {
            machine: "local".into(),
            source: "shell".into(),
            id: id.into(),
        },
        resume: None,
        cwd: String::new(),
        name: String::new(),
    };
    let mut window = Window::from(pane("one"));
    window.split(Axis::Vertical, pane("two"));
    window.zoomed = true;
    let windows = [window, pane("three").into()];
    let area = Rect::new(30, 0, 101, 21);
    let layout = tiles(&windows, area, &mut 0)
        .unwrap()
        .resolve(area, &NoopSizer);
    assert_eq!(layout.leaf_rect(PaintId(0)), Some(Rect::new(30, 0, 50, 10)));
    assert_eq!(
        layout.leaf_rect(PaintId(1)),
        Some(Rect::new(30, 11, 50, 10))
    );
    assert_eq!(layout.leaf_rect(PaintId(2)), Some(Rect::new(81, 0, 50, 21)));
}
