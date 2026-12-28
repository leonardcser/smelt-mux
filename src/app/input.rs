//! What keys and commands do.

use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use smelt_term::geometry::Rect;
use smelt_term::{SplitPane, Surface};

use super::draw::PANES;
use super::finder::Scope;
use super::keys::{Command, Match, Stroke};
use super::overlay::{Ask, Overlay, Page, edit};
use super::rows::Tab;
use super::space::{Direction, Space};
use super::start::Spot;
use super::{App, Screen};
use crate::config::Checkout;
use crate::source::Kind;

/// How long the prefix still counts after a key that may repeat, like in tmux.
const REPEAT: Duration = Duration::from_millis(500);
/// How long after the prefix the keys show that can follow it.
const HESITATES: Duration = Duration::from_millis(500);
/// How often a count like in `5j` repeats a key at most.
const MOST_TIMES: u32 = 999;
/// How many cells a key moves an edge by.
const STEP: i32 = 5;
/// Keys that come faster than this are one key that is held.
const HELD: Duration = Duration::from_millis(110);
/// How many rows a second a held key moves at least. Many terminals repeat a
/// key only ten times a second.
const SPEED: f32 = 50.0;

/// A key that moves the cursor and is held.
#[derive(Default)]
pub struct Hold {
    /// The step, when it came last, and how often in a row.
    last: Option<(i32, Instant, u8)>,
}

impl Hold {
    /// How far a `step` goes that comes `now`.
    pub fn step(&mut self, step: i32, now: Instant) -> i32 {
        let held = self.last.filter(|(last, ..)| *last == step);
        let held = held.map(|(_, at, count)| (now - at, count));
        let held = held.filter(|(gap, _)| *gap < HELD);
        let count = held.map_or(0, |(_, count)| count.saturating_add(1));
        self.last = Some((step, now, count));
        match held {
            // A few may be fast fingers.
            Some((gap, _)) if count > 4 => {
                step * (gap.as_secs_f32() * SPEED).round().max(1.0) as i32
            }
            _ => step,
        }
    }

    /// How long to wait for the next one.
    pub fn pause(&self) -> Duration {
        match self.last {
            Some((_, _, 1..)) => HELD,
            _ => Duration::ZERO,
        }
    }
}

impl App {
    pub fn input(&mut self, surface: &mut Surface, event: Event) {
        let is_use = match &event {
            Event::Key(key) => key.kind != KeyEventKind::Release,
            Event::Mouse(mouse) => mouse.kind != MouseEventKind::Moved,
            event => matches!(event, Event::Paste(_)),
        };
        if is_use {
            self.pending_focus = None;
            self.closed = None;
        }
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                self.message = None;
                self.key(surface, key);
            }
            Event::Mouse(event) => match &mut self.reading {
                Some(reading) => reading.mouse(event),
                None if self.machine_top.is_some() => match event.kind {
                    MouseEventKind::ScrollUp => self.scroll_machines(surface, -1),
                    MouseEventKind::ScrollDown => self.scroll_machines(surface, 1),
                    MouseEventKind::Down(_) => self.machine_top = None,
                    _ => {}
                },
                None => self.mouse(surface, event),
            },
            Event::Paste(text) if self.reading.is_none() && self.machine_top.is_none() => {
                self.paste(&text)
            }
            Event::FocusGained => {
                self.focused = true;
                // Another app may have changed what both remember.
                self.unsaved = true;
                self.pointer.wheel.enter(Instant::now());
            }
            Event::FocusLost => {
                self.focused = false;
                self.left_at = Instant::now();
                let _ = surface.cancel_split_drag();
            }
            _ => {}
        }
    }

    fn paste(&mut self, text: &str) {
        if self.overlay.is_some() {
            self.overlay_paste(text);
        } else if let Some(finder) = &mut self.finder {
            if finder.typing {
                finder.change(|query| query.push_str(text.trim()));
            }
        } else if let Some(key) = self.typing_into() {
            self.type_into(&key, Event::Paste(text.to_owned()));
        }
    }

    fn key(&mut self, surface: &mut Surface, key: KeyEvent) {
        if self.reading.is_some() {
            self.read(key);
            return;
        }
        let prefix = Stroke::from(key) == self.keys.prefix;
        if self.overlay.is_some() || self.machine_top.is_some() {
            // These layers can open over a dialog without dismissing it.
            self.strokes.push(key.into());
            if self.strokes[0] == self.keys.prefix
                && self
                    .keys
                    .after(false, &self.strokes)
                    .any(|b| matches!(b.command, Command::Scroll | Command::Machines))
            {
                match self.keys.find(false, &self.strokes) {
                    Match::Run(Command::Scroll) => self.start_reading(surface),
                    Match::Run(Command::Machines) => self.toggle_machines(surface),
                    _ => return,
                }
                self.strokes.clear();
                return;
            }
            if self.machine_top.is_some() {
                self.strokes.clear();
                match key.code {
                    KeyCode::Char('j') | KeyCode::Down => self.scroll_machines(surface, 1),
                    KeyCode::Char('k') | KeyCode::Up => self.scroll_machines(surface, -1),
                    KeyCode::Char('q' | 'm') | KeyCode::Esc | KeyCode::Enter => {
                        self.machine_top = None
                    }
                    _ => {}
                }
                return;
            }
            let pending = std::mem::take(&mut self.strokes);
            for stroke in &pending[..pending.len() - 1] {
                self.overlay_key(stroke.event());
            }
            self.overlay_key(key);
        } else if prefix || !self.strokes.is_empty() || !self.search(key) {
            self.stroke(surface, key);
        }
    }

    fn toggle_machines(&mut self, surface: &mut Surface) {
        let _ = surface.cancel_split_drag();
        self.pointer = Default::default();
        self.machine_top = self.machine_top.is_none().then_some(0);
    }

    fn scroll_machines(&mut self, surface: &Surface, step: isize) {
        if let Some(top) = &mut self.machine_top {
            let rows = usize::from(surface.terminal_size().1.saturating_sub(3).max(1));
            *top = top
                .saturating_add_signed(step)
                .min(self.stations.len().saturating_sub(rows));
        }
    }

    /// Whether keys are for the list, and not for what is typed.
    pub fn is_in_list(&self) -> bool {
        let types = self.typing || self.finder.as_ref().is_some_and(|finder| finder.typing);
        self.screen == Screen::List && !types
    }

    /// How long until the keys show that can follow the prefix, if it was pressed.
    pub fn next_keys_in(&self) -> Option<Duration> {
        let waits = self.strokes.first() == Some(&self.keys.prefix) && self.repeat.is_none();
        waits.then(|| HESITATES.saturating_sub(self.struck.elapsed()))
    }

    /// A key that may be part of a binding.
    fn stroke(&mut self, surface: &mut Surface, key: KeyEvent) {
        let is_ctrl = |c| key.code == KeyCode::Char(c) && key.modifiers == KeyModifiers::CONTROL;
        if self.typing && self.strokes.is_empty() && is_ctrl('g') {
            self.typing = false;
            return;
        }
        let in_list = self.is_in_list();
        if in_list && self.tab == Tab::Usage && self.strokes.is_empty() && self.usage_key(key) {
            return;
        }
        if in_list
            && self.strokes.is_empty()
            && let KeyCode::Char(digit) = key.code
            && let Some(digit) = digit.to_digit(10)
            && (digit > 0 || self.count.is_some())
            && self.keys.find(in_list, &[key.into()]) == Match::None
        {
            let count = self.count.unwrap_or(0) * 10 + digit;
            self.count = Some(count.min(MOST_TIMES));
            return;
        }
        let repeats = self.repeat.take();
        self.strokes.push(key.into());
        self.struck = Instant::now();
        let mut found = self.keys.find(in_list, &self.strokes);
        let resizes = matches!(found, Match::Run(Command::Resize(_)));
        if repeats.is_some_and(|until| Instant::now() > until || !resizes) {
            // The prefix no longer counts.
            self.strokes.drain(..1);
            found = self.keys.find(in_list, &self.strokes);
        }
        match found {
            Match::Longer => {}
            Match::Run(command) => {
                self.strokes.clear();
                let count = self.count.take();
                match (&command, count) {
                    (Command::Scroll, _) => self.start_reading(surface),
                    (Command::Machines, _) => self.toggle_machines(surface),
                    (Command::Move(step), Some(count)) => self.step(step * count as i32, true),
                    (command, count) if command.repeats() => {
                        (0..count.unwrap_or(1)).for_each(|_| self.command(command));
                    }
                    _ => self.command(&command),
                }
                if matches!(command, Command::Resize(_)) {
                    self.strokes.push(self.keys.prefix);
                    self.repeat = Some(Instant::now() + REPEAT);
                }
            }
            Match::None => {
                self.count = None;
                let alone = self.strokes.len() == 1;
                self.strokes.clear();
                if let Some(target) = self.typing_into().filter(|_| alone) {
                    let again = key.code == KeyCode::Enter && self.retry(&target);
                    let cancels = key.code == KeyCode::Esc && self.cancel_upload(&target);
                    if !again && !cancels {
                        self.type_into(&target, Event::Key(key));
                    }
                }
            }
        }
    }

    /// Whether the usage page takes the key.
    fn usage_key(&mut self, key: KeyEvent) -> bool {
        let key = Stroke::from(key).event();
        if !key.modifiers.is_empty() {
            return false;
        }
        match key.code {
            KeyCode::Char('H') => self.span = self.span.step(false),
            KeyCode::Char('L') => self.span = self.span.step(true),
            KeyCode::Char('l') | KeyCode::Right => self.period = self.period.step(true),
            KeyCode::Char('h') | KeyCode::Left => self.period = self.period.step(false),
            KeyCode::Char('j' | 'k') | KeyCode::Down | KeyCode::Up => {
                self.measure = self.measure.other();
            }
            _ => return false,
        }
        true
    }

    pub fn command(&mut self, command: &Command) {
        match command {
            command if self.finder_command(command) => {}
            Command::Agents => self.toggle_list(Tab::Agents),
            Command::Projects => self.toggle_list(Tab::Projects),
            Command::Usage => self.toggle_list(Tab::Usage),
            Command::Find => self.start_finder(Scope::Places),
            Command::History => self.start_finder(Scope::Past),
            Command::NextCall(forward) => self.next_call(*forward),
            Command::LastProject => match self.saved.spaces.len().checked_sub(2) {
                Some(last) => self.go(last),
                None => self.message = Some("no last project".into()),
            },
            Command::Work(job, checkout) => self.work(*job, *checkout),
            Command::Help => self.overlay = Some(Overlay::Help(Page::default())),
            Command::Quit => self.quit = true,
            Command::Close => {
                if self.anchor.take().is_none() {
                    self.show_front();
                    self.quit = self.screen == Screen::List;
                }
            }
            Command::OpenUrl => self.open_url(),
            command if self.list_command(command) => {}
            command => self.window_command(command),
        }
    }

    /// Whether the finder has its own way with `command`.
    fn finder_command(&mut self, command: &Command) -> bool {
        let Some(finder) = &mut self.finder else {
            return false;
        };
        match command {
            Command::Find | Command::History => {
                let scope = match command {
                    Command::History => Scope::Past,
                    _ => Scope::Places,
                };
                if finder.scope != scope {
                    return false;
                }
                finder.change(String::clear);
                finder.typing = true;
            }
            Command::Type => finder.typing = true,
            Command::Open => self.accept(),
            Command::Close => self.leave_finder(),
            // Its rows have an order of their own, and no groups.
            Command::MoveGroup(_)
            | Command::NextCall(_)
            | Command::SelectMany
            | Command::Shift(_)
            | Command::Fold(_)
            | Command::FoldAll(_)
            | Command::SwitchView(_) => {}
            _ => return false,
        }
        true
    }

    fn toggle_list(&mut self, tab: Tab) {
        let shown = self.screen == Screen::List && self.tab == tab;
        if shown && !self.typing && self.finder.is_none() {
            self.show_front();
        } else {
            self.show_list(tab);
        }
    }

    /// What `command` does with the project in front.
    fn window_command(&mut self, command: &Command) {
        if self.saved.spaces.is_empty() {
            return;
        }
        self.show_front();
        let target = self.target();
        let Some(space) = self.space_mut() else {
            return;
        };
        let dir = space.dir.clone();
        let machine = space.project.machine.clone();
        match command {
            Command::NewWindow { at_end } => {
                let spot = Spot::Window {
                    project: space.project.clone(),
                    at_end: *at_end,
                };
                let (_, cwd) = self.directory().unwrap_or((machine.clone(), dir));
                self.start(Kind::Terminal, &machine, (cwd, Checkout::Selected), spot);
            }
            Command::Split(direction) => {
                if let (Some(key), Some((_, cwd))) = (target, self.directory()) {
                    let spot = Spot::Beside(key, *direction);
                    self.start(Kind::Terminal, &machine, (cwd, Checkout::Selected), spot);
                }
            }
            Command::SelectWindow(index) => space.select(*index),
            Command::NextWindow(forward) => space.select_next(*forward),
            Command::LastWindow => {
                if !space.select_last() {
                    self.message = Some("no last window".into());
                }
            }
            Command::RenameWindow => {
                let window = space.window();
                let text = window.and_then(|window| window.name.clone());
                self.prompt(Ask::WindowName, text.unwrap_or_default());
            }
            Command::MoveWindow => self.prompt(Ask::WindowNumber, String::new()),
            Command::CloseWindow => {
                let window = self.space().and_then(Space::window);
                let Some(window) = window else { return };
                let panes = window.panes.all().into_iter();
                let keys = panes.map(|pane| pane.key.clone()).collect();
                let what = self.all_in(window);
                self.close(&what, keys);
            }
            Command::CloseProject => {
                let keys = space.panes().map(|pane| pane.key.clone()).collect();
                let what = format!("\"{}\"", space.project.name);
                self.close(&what, keys);
            }
            Command::ClosePane => {
                let Some(target) = target else { return };
                let what = format!("\"{}\"", self.name(self.subject(&target)));
                self.close(&what, vec![target]);
            }
            Command::BreakPane => space.break_out(),
            Command::Focus(direction) => self.focus_beside(*direction),
            Command::Resize(direction) => self.resize(*direction),
            Command::SendPrefix => {
                let view = target.and_then(|key| self.views.get(&key));
                if let Some(view) = view {
                    view.terminal().key(self.keys.prefix.event());
                }
            }
            command => {
                let Some(window) = space.window_mut() else {
                    return;
                };
                match command {
                    Command::NextPane => window.focus_next(),
                    Command::SwapPane(forward) => window.swap(*forward),
                    Command::Zoom => window.zoomed = !window.zoomed && window.panes.all().len() > 1,
                    _ => {}
                }
            }
        }
    }

    /// Where the focused pane is, with its number in the layout.
    pub fn focused_leaf(&self) -> Option<(smelt_term::PaintId, Rect)> {
        let window = self.space()?.window()?;
        let mut shown = window.shown().into_iter();
        let at = shown.position(|pane| pane.key == window.focus)?;
        let id = smelt_term::PaintId(PANES + at as u64);
        Some((id, self.layout.leaf_rect(id)?))
    }

    fn focus_beside(&mut self, direction: Direction) {
        let Some((_, from)) = self.focused_leaf() else {
            return;
        };
        let overlap = |rect: Rect| match direction {
            Direction::Left | Direction::Right => from
                .bottom()
                .min(rect.bottom())
                .saturating_sub(from.y.max(rect.y)),
            Direction::Up | Direction::Down => from
                .right()
                .min(rect.right())
                .saturating_sub(from.x.max(rect.x)),
        };
        let distance = |rect: Rect| match direction {
            Direction::Left => from.x.checked_sub(rect.right()),
            Direction::Right => rect.x.checked_sub(from.right()),
            Direction::Up => from.y.checked_sub(rect.bottom()),
            Direction::Down => rect.y.checked_sub(from.bottom()),
        };
        let beside = self
            .layout
            .leaves()
            .filter(|(id, rect)| id.0 >= PANES && overlap(*rect) > 0)
            .filter_map(|(id, rect)| {
                let far = distance(rect)?;
                Some((far, std::cmp::Reverse(overlap(rect)), id.0 - PANES))
            })
            .min();
        if let Some((_, _, at)) = beside
            && let Some(window) = self.space_mut().and_then(Space::window_mut)
        {
            let key = window.shown().get(at as usize).map(|pane| pane.key.clone());
            window.focus = key.unwrap_or_else(|| window.focus.clone());
        }
    }

    /// Moves the edge of the focused pane that is on the right or below, or
    /// the other one if that is the edge of the window.
    fn resize(&mut self, direction: Direction) {
        let Some((id, _)) = self.focused_leaf() else {
            return;
        };
        let axis = direction.axis();
        let mut splits = self.layout.splits().rev();
        let split = splits
            .find(|split| {
                split.split.axis() == axis && split.pane_for_leaf(id) == Some(SplitPane::First)
            })
            .or_else(|| Some(self.layout.split_for_leaf(id, axis)?.0));
        if let Some(split) = split {
            let step = if direction.forward() { STEP } else { -STEP };
            self.unsaved |= split.resize(SplitPane::First, step);
        }
    }

    /// Whether the key goes to the finder's query.
    fn search(&mut self, key: KeyEvent) -> bool {
        let Some(finder) = self.finder.as_mut().filter(|finder| finder.typing) else {
            return false;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => finder.typing = false,
            KeyCode::Char('c') if ctrl => self.leave_finder(),
            KeyCode::Enter => self.accept(),
            KeyCode::Char('y') if ctrl => self.copy_found(),
            KeyCode::Char('t') if ctrl => self.start_in_found(),
            KeyCode::Up => finder.step(-1),
            KeyCode::Down => finder.step(1),
            KeyCode::Char('p' | 'k') if ctrl => finder.step(-1),
            KeyCode::Char('n' | 'j') if ctrl => finder.step(1),
            _ => {
                let mut query = finder.query.clone();
                if !edit(&mut query, key) {
                    return false;
                }
                finder.change(|known| *known = query);
            }
        }
        self.moved = Instant::now();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_key_is_fast_however_slowly_it_repeats() {
        let rows = |gap: u64, count: u32| -> i32 {
            let (mut hold, start) = (Hold::default(), Instant::now());
            let gap = Duration::from_millis(gap);
            (0..count).map(|at| hold.step(1, start + gap * at)).sum()
        };
        // For a second each.
        assert_eq!(rows(200, 5), 5);
        assert_eq!(rows(90, 11), 5 + 6 * 5);
        assert_eq!(rows(30, 33), 5 + 28 * 2);
        assert_eq!(rows(10, 100), 100);
    }
}
