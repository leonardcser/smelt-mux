//! What keys and the mouse do.

use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use smelt_pty::{Snapshot, Unit};
use smelt_term::geometry::Rect;
use smelt_term::layout::SplitSize;
use smelt_term::{SplitPane, Surface, WheelLatch};

use super::draw::PANES;
use super::finder::Scope;
use super::keys::{Command, Match, Stroke};
use super::rows::{Row, Tab};
use super::space::{Direction, Key, Space, Window};
use super::state::Mark;
use super::{App, Ask, Hit, Prompt, Reading, Screen, Spot};
use crate::config::Checkout;
use crate::source::Kind;

/// How long the prefix still counts after a key that may repeat, like in tmux.
const REPEAT: Duration = Duration::from_millis(500);
/// How soon a click must follow another to count as one more.
const CLICKS: Duration = Duration::from_millis(400);
/// How often a count like in `5j` repeats a key at most.
const MOST_TIMES: u32 = 999;
/// How many cells a key moves an edge by.
const STEP: i32 = 5;
/// How many rows one wheel step scrolls.
const WHEEL: i32 = 3;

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
    fn step(&mut self, step: i32, now: Instant) -> i32 {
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

/// What the mouse is doing.
#[derive(Default)]
pub struct Pointer {
    held: Option<Held>,
    /// Where the last press was, when, and how many there were in a row.
    pressed: Option<((u16, u16), Instant, u8)>,
    /// What the wheel scrolls.
    wheel: WheelLatch<(Screen, Tab, Option<Hit>)>,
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
    pub fn input(&mut self, surface: &mut Surface, event: Event) {
        let is_use = match &event {
            Event::Key(key) => key.kind != KeyEventKind::Release,
            Event::Mouse(mouse) => mouse.kind != MouseEventKind::Moved,
            event => matches!(event, Event::Paste(_)),
        };
        if is_use {
            self.closed = None;
        }
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                self.message = None;
                self.key(key);
            }
            Event::Mouse(event) => self.mouse(surface, event),
            Event::Paste(text) => self.paste(&text),
            Event::FocusGained => {
                self.focused = true;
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
        if let Some(popup) = &self.popup {
            popup.terminal.paste(text);
        } else if self.question.is_some() {
            self.answer_question("");
        } else if let Some(prompt) = &mut self.prompt {
            prompt.text.push_str(text.trim());
        } else if let Some(finder) = &mut self.finder {
            if finder.typing {
                finder.change(|query| query.push_str(text.trim()));
            }
        } else if let Some(key) = self.typing_into() {
            self.type_into(&key, Event::Paste(text.to_owned()));
        }
    }

    fn key(&mut self, key: KeyEvent) {
        if let Some(popup) = &self.popup {
            if popup.terminal.is_running() {
                popup.terminal.key(key);
            } else {
                self.popup = None;
            }
        } else if self.question.is_some() {
            let answer = match key.code {
                KeyCode::Char(c) => c.to_string(),
                _ => String::new(),
            };
            self.answer_question(&answer);
        } else if self.help {
            self.help = false;
        } else if self.prompt.is_some() {
            self.answer(key);
        } else if self.strokes.is_empty() && self.search(key) {
        } else if self.reading.is_some() {
            self.read(key);
        } else {
            self.stroke(key);
        }
    }

    /// Whether keys are for the list, and not for what is typed.
    pub fn is_in_list(&self) -> bool {
        let types = self.typing || self.finder.as_ref().is_some_and(|finder| finder.typing);
        self.screen == Screen::List && !types
    }

    /// A key that may be part of a binding.
    fn stroke(&mut self, key: KeyEvent) {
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
            Command::Help => self.help = true,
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
        let machine = space.machine.clone();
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
                self.prompt = Some(Prompt {
                    ask: Ask::WindowName,
                    text: text.unwrap_or_default(),
                });
            }
            Command::MoveWindow => {
                self.prompt = Some(Prompt {
                    ask: Ask::WindowNumber,
                    text: String::new(),
                });
            }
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
                let what = format!("\"{}\"", space.project);
                self.close(&what, keys);
            }
            Command::ClosePane => {
                let Some(target) = target else { return };
                let what = format!("\"{}\"", self.name(self.subject(&target)));
                self.close(&what, vec![target]);
            }
            Command::BreakPane => space.break_out(),
            Command::Scroll => self.start_reading(),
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

    fn open_url(&mut self) {
        let Some(view) = self.target().and_then(|key| self.views.get(&key)) else {
            return;
        };
        let text = view.terminal().snapshot().text();
        let Some(url) = last_url(&text) else {
            self.message = Some("no link in sight".into());
            return;
        };
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        // Over SSH the browser is elsewhere.
        let opened = std::env::var_os("SSH_CONNECTION").is_none()
            && tokio::process::Command::new(opener)
                .arg(url)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok();
        if !opened {
            self.copied.push(url.to_owned());
            self.message = Some(format!("copied {url}"));
        }
    }
}

/// The list.
impl App {
    /// Whether `command` was one for the list.
    fn list_command(&mut self, command: &Command) -> bool {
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

    fn keep_sidebar(&mut self) {
        if let SplitSize::Cells(width) = self.sidebar.preferred_size() {
            self.saved.sidebar = width;
            self.unsaved = true;
        }
    }

    /// Moves the cursor by selectable rows, and into the sections. At an end it
    /// stays there or goes on at the other one. In the finder it stays.
    fn step(&mut self, by: i32, loops: bool) {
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
            Some(Row::Agent(key)) => self.open(&key),
            Some(Row::Space(space)) => self.go(space),
            Some(Row::Window(space, window)) => {
                self.saved.spaces[space].select(window);
                self.go(space);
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
    fn all_in(&self, window: &Window) -> String {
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
                Row::Agent(key) => {
                    names.push(self.name(key));
                    keys.push(key.clone());
                }
                Row::Space(space) => {
                    let space = &self.saved.spaces[*space];
                    names.push(space.project.clone());
                    keys.extend(space.panes().map(|pane| pane.key.clone()));
                }
                Row::Window(space, window) => {
                    let window = &self.saved.spaces[*space].windows[*window];
                    names.push(self.window_name(window));
                    let panes = window.panes.all();
                    keys.extend(panes.into_iter().map(|pane| pane.key.clone()));
                }
                _ => {}
            }
        }
        self.anchor = None;
        let what = match &names[..] {
            [name] => match &rows[..] {
                [Row::Window(space, window)] => {
                    self.all_in(&self.saved.spaces[*space].windows[*window])
                }
                _ => format!("\"{name}\""),
            },
            names if rows.iter().all(|row| row.agent().is_some()) => {
                format!("{} agents", names.len())
            }
            names => format!("{} of these", names.len()),
        };
        self.close(&what, keys);
    }

    /// Goes to the next agent that wants the user to look.
    fn next_call(&mut self, forward: bool) {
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
        let Some(next) = keys.iter().find(calls).cloned() else {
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

/// Lines of text.
impl App {
    fn answer(&mut self, key: KeyEvent) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.prompt = None,
            KeyCode::Enter => {
                let Some(Prompt { ask, text }) = self.prompt.take() else {
                    return;
                };
                let Some(space) = self.space_mut() else {
                    return;
                };
                match ask {
                    Ask::WindowName => {
                        if let Some(window) = space.window_mut() {
                            window.name = Some(text).filter(|text| !text.is_empty());
                        }
                    }
                    Ask::WindowNumber => match text.parse::<usize>() {
                        Ok(number) if number > 0 => space.move_to(number - 1),
                        _ => self.message = Some("windows count from 1".into()),
                    },
                }
            }
            _ => {
                edit(&mut prompt.text, key);
            }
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

/// Whether `key` edits a line of text.
fn edit(text: &mut String, key: KeyEvent) -> bool {
    let plain = !key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char(c) if plain => text.push(c),
        KeyCode::Char('u') if ctrl => text.clear(),
        KeyCode::Char('w') if ctrl => cut_word(text),
        KeyCode::Backspace if !plain => cut_word(text),
        KeyCode::Backspace => {
            text.pop();
        }
        _ => return false,
    }
    true
}

fn cut_word(text: &mut String) {
    let between = [' ', '/', ':'];
    let word = text.trim_end_matches(between);
    text.truncate(word.rfind(between).map_or(0, |at| at + 1));
}

/// Scrolling back and copying, with the keys of vi.
impl App {
    fn start_reading(&mut self) {
        let Some((_, rect)) = self.focused_leaf() else {
            return;
        };
        let Some(view) = self.target().and_then(|key| self.views.get(&key)) else {
            return;
        };
        let snapshot = view.terminal().snapshot();
        let (row, column) = snapshot.cursor;
        let row = row.saturating_sub(snapshot.screen) as u16;
        self.reading = Some(Reading {
            column: column.min(rect.width.saturating_sub(1)),
            row: row.min(rect.height.saturating_sub(1)),
            selecting: false,
        });
    }

    fn read(&mut self, key: KeyEvent) {
        let view = self.target().and_then(|key| self.views.get(&key));
        let (Some(mut at), Some(view), Some((_, rect))) = (self.reading, view, self.focused_leaf())
        else {
            self.reading = None;
            return;
        };
        let terminal = view.terminal();
        let height = rect.height.max(1);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let line = |row: u16| row_text(&terminal.snapshot(), terminal.scrolled(), row);
        // Moves by rows, and scrolls at the edges.
        let step = |at: &mut Reading, rows: i32| {
            let to = i32::from(at.row) + rows;
            let row = to.clamp(0, i32::from(height) - 1);
            terminal.scroll(row - to);
            at.row = row as u16;
        };
        match key.code {
            KeyCode::Char('c') if ctrl => return self.stop_reading(None),
            KeyCode::Esc if at.selecting => {
                at.selecting = false;
                terminal.unselect();
            }
            KeyCode::Char('q') | KeyCode::Esc => return self.stop_reading(None),
            KeyCode::Char('y') | KeyCode::Enter => {
                return self.stop_reading(terminal.selected());
            }
            KeyCode::Char('u') if ctrl => step(&mut at, -i32::from(height / 2)),
            KeyCode::Char('d') if ctrl => step(&mut at, i32::from(height / 2)),
            KeyCode::Char('b') if ctrl => step(&mut at, -i32::from(height)),
            KeyCode::Char('f') if ctrl => step(&mut at, i32::from(height)),
            KeyCode::PageUp => step(&mut at, -i32::from(height)),
            KeyCode::PageDown => step(&mut at, i32::from(height)),
            KeyCode::Char('k') | KeyCode::Up => step(&mut at, -1),
            KeyCode::Char('j') | KeyCode::Down => step(&mut at, 1),
            KeyCode::Char('g') => {
                terminal.scroll(i32::MAX);
                at.row = 0;
            }
            KeyCode::Char('G') => {
                terminal.scroll_to_end();
                at.row = height - 1;
            }
            KeyCode::Char('h') | KeyCode::Left => at.column = at.column.saturating_sub(1),
            KeyCode::Char('l') | KeyCode::Right => at.column += 1,
            KeyCode::Char('0') => at.column = 0,
            KeyCode::Char('$') => {
                let width = smelt_term::display_width(&line(at.row));
                at.column = width.saturating_sub(1);
            }
            KeyCode::Char('w') => at.column = word(&line(at.row), at.column, true),
            KeyCode::Char('b') => at.column = word(&line(at.row), at.column, false),
            KeyCode::Char(c @ ('v' | 'V' | ' ')) => {
                at.selecting = c == 'V' || !at.selecting;
                terminal.unselect();
                if at.selecting {
                    let unit = if c == 'V' { Unit::Line } else { Unit::Cell };
                    terminal.select_from(at.column, at.row, unit);
                }
            }
            _ => {}
        }
        at.column = at.column.min(rect.width.saturating_sub(1));
        if at.selecting {
            terminal.select_to(at.column, at.row);
        }
        self.reading = Some(at);
    }

    fn stop_reading(&mut self, copied: Option<String>) {
        self.reading = None;
        if let Some(view) = self.target().and_then(|key| self.views.get(&key)) {
            view.terminal().unselect();
            view.terminal().scroll_to_end();
        }
        self.copied.extend(copied.filter(|text| !text.is_empty()));
    }
}

/// The text of a row in view.
fn row_text(snapshot: &Snapshot, scrolled: usize, row: u16) -> String {
    let at = (snapshot.screen + usize::from(row)).checked_sub(scrolled);
    let line = at.and_then(|at| snapshot.lines.get(at));
    line.map_or_else(String::new, |line| line.text.clone())
}

/// The column of the next word of `line`, or of the one before.
fn word(line: &str, column: u16, forward: bool) -> u16 {
    let mut starts = Vec::new();
    let (mut at, mut between) = (0, true);
    for c in line.chars() {
        if between && !c.is_whitespace() {
            starts.push(at);
        }
        between = c.is_whitespace();
        at += smelt_term::display_width(c.encode_utf8(&mut [0; 4]));
    }
    let mut starts = starts.into_iter();
    match forward {
        true => starts
            .find(|start| *start > column)
            .unwrap_or(at.saturating_sub(1)),
        false => starts
            .take_while(|start| *start < column)
            .last()
            .unwrap_or(0),
    }
}

/// The last link in a text, without what usually follows one.
fn last_url(text: &str) -> Option<&str> {
    let at = text.rfind("https://").max(text.rfind("http://"))?;
    let end = |c: char| c.is_whitespace() || c.is_control() || "\"'<>`│".contains(c);
    let url = text[at..].split(end).next()?;
    Some(url.trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '!', '?']))
}

/// The mouse.
impl App {
    fn mouse(&mut self, surface: &mut Surface, event: MouseEvent) {
        let hit = self.hits.hit(event.column, event.row).cloned();
        let over = || {
            let hit = match hit.clone() {
                Some(Hit::Row(_) | Hit::Fold(_) | Hit::Found(_)) => Some(Hit::Sidebar),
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
                if let (Some(popup), Some(rect)) = (&self.popup, self.hit_rect(event)) {
                    popup.terminal.mouse(local(event, rect));
                }
            }
            Hit::Pane(key) => self.pane_mouse(key, event),
            Hit::Sidebar | Hit::Row(_) | Hit::Fold(_) | Hit::Found(_) if wheel != 0 => {
                self.step(wheel, false)
            }
            _ if !pressed => {}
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
        // While one reads, the program does not get the mouse.
        if self.reading.is_none() && terminal.mouse(at) {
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
            self.reading = None;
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
fn local(event: MouseEvent, rect: Rect) -> MouseEvent {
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

    #[test]
    fn the_last_link_is_found_without_punctuation() {
        let text = "see https://a.b/c and\n(http://localhost:80/x?y=1). Done";
        assert_eq!(last_url(text), Some("http://localhost:80/x?y=1"));
        assert_eq!(last_url("nothing"), None);
    }

    #[test]
    fn a_line_is_edited_by_letters_and_words() {
        let mut text = String::from("~/dev/smelt");
        let key = |code, modifiers| KeyEvent::new(code, modifiers);
        edit(&mut text, key(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(text, "~/dev/");
        edit(&mut text, key(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(text, "~/");
        edit(&mut text, key(KeyCode::Char('é'), KeyModifiers::NONE));
        edit(&mut text, key(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(text, "~/");
    }

    #[test]
    fn words_are_found_in_both_directions() {
        let line = "ab  漢字 cd";
        assert_eq!(word(line, 0, true), 4);
        assert_eq!(word(line, 4, true), 9);
        assert_eq!(word(line, 9, false), 4);
        assert_eq!(word(line, 9, true), 10);
    }
}
