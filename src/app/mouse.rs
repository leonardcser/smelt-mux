//! What the mouse does.

use std::time::{Duration, Instant};

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use smelt_pty::Unit;
use smelt_term::geometry::Rect;
use smelt_term::{Surface, WheelLatch};

use super::overlay::Overlay;
use super::rows::{Row, Tab};
use super::space::{Key, Space};
use super::{App, Hit, Screen};

/// How soon a click must follow another to count as one more.
const CLICKS: Duration = Duration::from_millis(400);
/// How many rows one wheel step scrolls.
const WHEEL: i32 = 3;

/// What the mouse is doing.
#[derive(Default)]
pub struct Pointer {
    held: Option<Held>,
    /// Offset of the grab point from the panel's top left.
    machine_grab: Option<(u16, u16)>,
    /// Where the last press was, when, and how many there were in a row.
    pressed: Option<((u16, u16), Instant, u8)>,
    /// What the wheel scrolls.
    pub wheel: WheelLatch<(Screen, Tab, Option<Hit>)>,
}

/// Where a drag goes until the button is up.
#[derive(Clone)]
enum Held {
    /// To the program, which reads the mouse.
    Program(Key),
    /// It selects text. A plain click starts the selection when it moves.
    Text { key: Key, started: bool },
}

impl App {
    pub fn finish_machine_drag(&mut self) {
        if self.pointer.machine_grab.take().is_some() {
            self.unsaved = true;
        }
    }

    /// Consume only events over the panel and drags that started there.
    pub fn machine_mouse(&mut self, surface: &Surface, event: MouseEvent) -> bool {
        let Some(top) = self.machine_top else {
            return false;
        };
        if self.pointer.held.is_some() || surface.active_split().is_some() {
            return false;
        }
        let size = surface.terminal_size();
        let area = self.machine_area(size);
        let (x, y) = (event.column, event.row);
        if let Some((dx, dy)) = self.pointer.machine_grab {
            match event.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    self.saved.machine_position = Some((
                        x.saturating_sub(dx).min(size.0 - area.width),
                        y.saturating_sub(dy).min(size.1 - area.height),
                    ));
                }
                MouseEventKind::Up(MouseButton::Left) => self.finish_machine_drag(),
                _ => {}
            }
            return true;
        }
        if !area.contains(x, y) {
            return false;
        }
        self.hovered = None;
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.pointer.machine_grab = Some((x - area.x, y - area.y));
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let rows = usize::from(area.height.saturating_sub(3).max(1));
                let last = self.stations.len().saturating_sub(rows);
                let step = if event.kind == MouseEventKind::ScrollDown {
                    1
                } else {
                    -1
                };
                self.machine_top = Some(top.min(last).saturating_add_signed(step).min(last));
            }
            _ => {}
        }
        true
    }

    pub fn mouse(&mut self, surface: &mut Surface, event: MouseEvent) {
        let hit = self.hits.hit(event.column, event.row).cloned();
        let over = || {
            let hit = match hit.clone() {
                Some(Hit::Row(_) | Hit::Expand(_) | Hit::Fold(_) | Hit::Found(_)) => {
                    Some(Hit::Sidebar)
                }
                hit => hit,
            };
            (self.screen, self.tab, hit)
        };
        if !self.pointer.wheel.admits(&event, Instant::now(), over) {
            return;
        }
        if let Some(response) = surface.handle_mouse(event) {
            if response.ended() && response.changed {
                self.keep_sidebar();
            }
            return;
        }
        if matches!(event.kind, MouseEventKind::Down(_)) {
            self.answer_question("");
        }
        let up = matches!(event.kind, MouseEventKind::Up(_));
        if let Some(held) = self.pointer.held.clone() {
            self.drag(held, event);
            if up {
                self.pointer.held = None;
            }
            return;
        }
        self.hovered = hit.clone();
        let Some(hit) = hit else { return };
        let pressed = matches!(event.kind, MouseEventKind::Down(MouseButton::Left));
        let wheel = match event.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            _ => 0,
        };
        match hit {
            Hit::Popup => {
                if let (Some(Overlay::Popup(popup)), Some(rect)) =
                    (&self.overlay, self.hit_rect(event))
                {
                    popup.terminal.mouse(local(event, rect));
                }
            }
            Hit::Pane(key) => self.pane_mouse(key, event),
            Hit::Sidebar | Hit::Row(_) | Hit::Expand(_) | Hit::Fold(_) | Hit::Found(_)
                if wheel != 0 =>
            {
                self.step(wheel, false)
            }
            _ if !pressed => {}
            Hit::Expand(at) => {
                if let Some(row) = self.rows.get(at).cloned() {
                    self.typing = false;
                    self.select(&row);
                    self.project_branch(false);
                }
            }
            Hit::Day(_) | Hit::Time(_) => {}
            Hit::Tab(tab) => self.show_list(tab),
            Hit::Sidebar => self.typing = false,
            Hit::Period(period) => self.period = period,
            Hit::Measure(measure) => self.measure = measure,
            Hit::Span(span) => self.span = span,
            Hit::Window(window) => {
                if let Some(space) = self.space_mut() {
                    space.select(window);
                }
                self.show_front();
            }
            Hit::Found(row) => {
                if let Some(finder) = &mut self.finder {
                    finder.cursor = row;
                    self.accept();
                }
            }
            Hit::Fold(key) => {
                let folded = self.saved.is_folded(&key);
                self.set_folded(&key, !folded);
            }
            Hit::Row(row) => {
                let again = row == self.cursor && !self.typing;
                self.typing = false;
                self.anchor = None;
                match self.rows.get(row).cloned() {
                    _ if again => self.open_row(),
                    Some(Row::Section(section, _)) => {
                        let mut stops = self.stops().into_iter();
                        let first = stops.find(|row| self.section_of(row) == Some(section));
                        if let Some(first) = first {
                            self.select(&first);
                        }
                    }
                    Some(row) => self.select(&row),
                    None => {}
                }
            }
        }
    }

    fn hit_rect(&self, event: MouseEvent) -> Option<Rect> {
        let mut hits = self.hits.entries();
        let hit = hits.find(|(rect, _)| rect.contains(event.column, event.row));
        hit.map(|(rect, _)| rect)
    }

    fn pane_rect(&self, key: &Key) -> Option<Rect> {
        let mut hits = self.hits.entries();
        let hit = hits.find(|(_, hit)| matches!(hit, Hit::Pane(pane) if pane == key));
        hit.map(|(rect, _)| rect)
    }

    fn pane_mouse(&mut self, key: Key, event: MouseEvent) {
        if self.preview_windows().is_some() {
            if event.kind == MouseEventKind::Down(MouseButton::Left) {
                self.open(&key);
            }
            return;
        }
        let pressed = matches!(event.kind, MouseEventKind::Down(_));
        if pressed {
            self.message = None;
            self.focus_pane(&key);
        }
        let (Some(rect), Some(view)) = (self.pane_rect(&key), self.views.get(&key)) else {
            return;
        };
        let terminal = view.terminal();
        let at = local(event, rect);
        if terminal.mouse(at) {
            if pressed {
                self.pointer.held = Some(Held::Program(key));
            }
            return;
        }
        match event.kind {
            MouseEventKind::ScrollUp => terminal.scroll(WHEEL),
            MouseEventKind::ScrollDown => terminal.scroll(-WHEEL),
            MouseEventKind::Down(MouseButton::Left) => {
                let place = (event.column, event.row);
                let clicks = match self.pointer.pressed {
                    Some((last, when, clicks)) if last == place && when.elapsed() < CLICKS => {
                        clicks % 3 + 1
                    }
                    _ => 1,
                };
                self.pointer.pressed = Some((place, Instant::now(), clicks));
                terminal.unselect();
                let unit = match clicks {
                    1 => None,
                    2 => Some(Unit::Word),
                    _ => Some(Unit::Line),
                };
                if let Some(unit) = unit {
                    terminal.select_from(at.column, at.row, unit);
                    terminal.select_to(at.column, at.row);
                }
                let started = unit.is_some();
                self.pointer.held = Some(Held::Text { key, started });
            }
            _ => {}
        }
    }

    fn focus_pane(&mut self, key: &Key) {
        if self.screen == Screen::List {
            self.typing = self.finder.is_none();
        } else if let Some(window) = self.space_mut().and_then(Space::window_mut)
            && window.focus != *key
        {
            window.focus = key.clone();
        }
    }

    fn drag(&mut self, held: Held, event: MouseEvent) {
        let (Held::Program(key) | Held::Text { key, .. }) = &held;
        let (Some(rect), Some(view)) = (self.pane_rect(key), self.views.get(key)) else {
            return;
        };
        let terminal = view.terminal();
        let at = local(event, rect);
        let Held::Text { started, .. } = held else {
            terminal.mouse(at);
            return;
        };
        match event.kind {
            MouseEventKind::Drag(_) => {
                if !started && let Some(((column, row), ..)) = self.pointer.pressed {
                    let from = (column.saturating_sub(rect.x), row.saturating_sub(rect.y));
                    terminal.select_from(from.0, from.1, Unit::Cell);
                    let key = key.clone();
                    self.pointer.held = Some(Held::Text { key, started: true });
                }
                if event.row < rect.y {
                    terminal.scroll(1);
                } else if event.row >= rect.bottom() {
                    terminal.scroll(-1);
                }
                terminal.select_to(at.column, at.row);
            }
            MouseEventKind::Up(_) if started => {
                let text = terminal.selected().filter(|text| !text.is_empty());
                self.copied.extend(text);
            }
            _ => {}
        }
    }
}

/// `event` in the cells of `rect`, at its edge if it is outside.
pub fn local(event: MouseEvent, rect: Rect) -> MouseEvent {
    let within = |at: u16, start: u16, size: u16| {
        let at = at.saturating_sub(start);
        at.min(size.saturating_sub(1))
    };
    MouseEvent {
        column: within(event.column, rect.x, rect.width),
        row: within(event.row, rect.y, rect.height),
        ..event
    }
}
