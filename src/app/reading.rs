//! Copy from the composed screen, without moving or selecting in a live program.

use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use smelt_pty::Line;
use smelt_style::style::{Color, Style};
use smelt_term::{Grid, Surface, display_width};

use super::{App, Screen};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Text,
    Rows,
    Block,
}

/// Rows in the focused pane's history come before the frozen screen.
pub struct Reading {
    screen: Grid,
    history: Vec<Line>,
    top: usize,
    row: usize,
    column: u16,
    anchor: Option<(usize, u16, Shape)>,
}

impl App {
    pub fn start_reading(&mut self, surface: &mut Surface) {
        let screen = self
            .under_keys
            .take()
            .unwrap_or_else(|| surface.compositor().previous().clone());
        if screen.width() == 0 || screen.height() == 0 {
            return;
        }
        let _ = surface.cancel_split_drag();
        self.finish_machine_drag();
        self.pointer = Default::default();
        let (mut column, mut row) = screen.terminal_cursor_position().unwrap_or_default();
        let mut history = Vec::new();
        if self.screen == Screen::Front
            && self.overlay.is_none()
            && self.machine_top.is_none()
            && let Some((_, rect)) = self.focused_leaf()
            && let Some(view) = self.target().and_then(|key| self.views.get(&key))
        {
            let terminal = view.terminal();
            let snapshot = terminal.snapshot();
            let first = snapshot.screen.saturating_sub(terminal.scrolled());
            history = snapshot.lines;
            history.truncate(first);
            column = rect.x + snapshot.cursor.1.min(rect.width.saturating_sub(1));
            row = rect.y
                + (snapshot.cursor.0.saturating_sub(first) as u16)
                    .min(rect.height.saturating_sub(1));
        }
        let top = history.len();
        self.reading = Some(Reading {
            column: column.min(screen.width() - 1),
            row: top + usize::from(row.min(screen.height() - 1)),
            screen,
            history,
            top,
            anchor: None,
        });
    }

    pub fn read(&mut self, key: KeyEvent) {
        let Some(at) = &mut self.reading else { return };
        let height = at.screen.height() as isize;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc if at.anchor.is_some() => at.anchor = None,
            KeyCode::Char('c') if ctrl => self.reading = None,
            KeyCode::Char('q') | KeyCode::Esc => self.reading = None,
            KeyCode::Char('y') | KeyCode::Enter => {
                self.copied
                    .extend(at.selected().filter(|text| !text.is_empty()));
                self.reading = None;
            }
            KeyCode::Char('a') if ctrl => {
                at.anchor = Some((at.top, 0, Shape::Rows));
                at.row = at.top + usize::from(at.screen.height() - 1);
            }
            KeyCode::Char('u') if ctrl => at.step(-height / 2),
            KeyCode::Char('d') if ctrl => at.step(height / 2),
            KeyCode::Char('b') if ctrl => at.step(-height),
            KeyCode::Char('f') if ctrl => at.step(height),
            KeyCode::PageUp => at.step(-height),
            KeyCode::PageDown => at.step(height),
            KeyCode::Char('k') | KeyCode::Up => at.step(-1),
            KeyCode::Char('j') | KeyCode::Down => at.step(1),
            KeyCode::Char('g') => at.step(isize::MIN),
            KeyCode::Char('G') => at.step(isize::MAX),
            KeyCode::Char('h') | KeyCode::Left => at.column = at.column.saturating_sub(1),
            KeyCode::Char('l') | KeyCode::Right => {
                at.column = (at.column + 1).min(at.screen.width() - 1)
            }
            KeyCode::Char('$' | 'w' | 'b') => {
                let line = at.text(at.row, 0..at.screen.width());
                at.column = match key.code {
                    KeyCode::Char('$') => display_width(&line).saturating_sub(1),
                    _ => word(&line, at.column, key.code == KeyCode::Char('w')),
                }
                .min(at.screen.width() - 1);
            }
            KeyCode::Char('0') => at.column = 0,
            KeyCode::Char(c @ ('v' | 'V' | ' ')) => {
                let shape = match c {
                    'V' => Shape::Rows,
                    'v' if ctrl => Shape::Block,
                    _ => Shape::Text,
                };
                at.anchor = match at.anchor {
                    Some((_, _, old)) if old == shape => None,
                    Some((row, column, _)) => Some((row, column, shape)),
                    None => Some((at.row, at.column, shape)),
                };
            }
            _ => {}
        }
    }

    pub fn open_url(&mut self) {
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

impl Reading {
    fn step(&mut self, by: isize) {
        let last = usize::from(self.screen.height() - 1);
        self.row = self
            .row
            .saturating_add_signed(by)
            .min(self.history.len() + last);
        self.top = self.top.clamp(self.row.saturating_sub(last), self.row);
    }

    pub fn mouse(&mut self, event: MouseEvent) {
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Drag(MouseButton::Left) => {
                self.column = event.column.min(self.screen.width() - 1);
                self.row = self.top + usize::from(event.row.min(self.screen.height() - 1));
                if matches!(event.kind, MouseEventKind::Down(_)) {
                    self.anchor = Some((self.row, self.column, Shape::Text));
                }
            }
            MouseEventKind::ScrollUp => self.step(-3),
            MouseEventKind::ScrollDown => self.step(3),
            _ => {}
        }
    }

    fn columns(&self, row: usize) -> Option<Range<u16>> {
        let (y, x, shape) = self.anchor?;
        let (a, b) = ((y, x), (self.row, self.column));
        let ((first, left), (last, right)) = (a.min(b), a.max(b));
        if !(first..=last).contains(&row) {
            return None;
        }
        let width = self.screen.width();
        Some(match shape {
            Shape::Rows => 0..width,
            Shape::Block => left.min(right)..left.max(right) + 1,
            Shape::Text => {
                let start = if row == first { left } else { 0 };
                let end = if row == last { right + 1 } else { width };
                start..end
            }
        })
    }

    fn text(&self, row: usize, columns: Range<u16>) -> String {
        let mut line;
        let cells = if let Some(saved) = self.history.get(row) {
            line = Grid::new(self.screen.width(), 1);
            line.as_mut_slice().put_str(0, 0, &saved.text, Style::new());
            line.row(0)
        } else {
            self.screen.row((row - self.history.len()) as u16)
        };
        let mut text = String::new();
        for x in columns {
            let mut symbol = cells[usize::from(x)].symbol;
            if symbol.is_continuation() {
                if x == 0 || !text.is_empty() {
                    continue;
                }
                symbol = cells[usize::from(x - 1)].symbol;
            }
            text.push_str(symbol.as_str());
        }
        text.truncate(text.trim_end().len());
        text
    }

    fn selected(&self) -> Option<String> {
        let (start, _, shape) = self.anchor?;
        let first = start.min(self.row);
        let mut text = String::new();
        for row in first..=start.max(self.row) {
            let wrapped =
                shape != Shape::Block && self.history.get(row).is_some_and(|line| line.continues);
            if row != first && !wrapped {
                text.push('\n');
            }
            text.push_str(&self.text(row, self.columns(row)?));
        }
        Some(text)
    }

    pub fn paint(&self, grid: &mut Grid) {
        grid.clone_from(&self.screen);
        let height = grid.height();
        let shift = (self.history.len() - self.top).min(usize::from(height)) as u16;
        if shift > 0 {
            grid.scroll_rows(0, height, -(shift as i16));
        }
        let mut slice = grid.as_mut_slice();
        let selected = Style::new().fg(Color::Black).bg(Color::Cyan);
        for y in 0..height {
            let row = self.top + usize::from(y);
            if let Some(line) = self.history.get(row) {
                slice.put_str(0, y, &line.text, Style::new());
                for (cols, style) in &line.spans {
                    for x in cols.clone() {
                        slice.restyle(x, y, *style);
                    }
                }
            }
            let lead = |x: u16| {
                if slice.cell(x, y).is_some_and(|c| c.symbol.is_continuation()) {
                    x.saturating_sub(1)
                } else {
                    x
                }
            };
            let cursor = lead(self.column);
            if let Some(cols) = self.columns(row) {
                for x in lead(cols.start)..cols.end {
                    slice.restyle(x, y, selected);
                }
            }
            if row == self.row {
                slice.restyle(cursor, y, Style::new().fg(Color::Black).bg(Color::Yellow));
                slice.set_terminal_cursor_position(cursor, y);
            }
        }
    }
}

/// The column of the next word of `line`, or of the one before.
pub fn word(line: &str, column: u16, forward: bool) -> u16 {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_can_copy_only_the_sidebar_in_reverse() {
        let mut screen = Grid::new(14, 2);
        screen
            .as_mut_slice()
            .put_str(0, 0, "漢字 │ preview", Style::new());
        screen
            .as_mut_slice()
            .put_str(0, 1, "docs │ content", Style::new());
        let reading = Reading {
            screen,
            history: vec![],
            top: 0,
            row: 0,
            column: 0,
            anchor: Some((1, 3, Shape::Block)),
        };
        assert_eq!(reading.selected().as_deref(), Some("漢字\ndocs"));
    }

    #[test]
    fn the_last_link_is_found_without_punctuation() {
        let text = "see https://a.b/c and\n(http://localhost:80/x?y=1). Done";
        assert_eq!(last_url(text), Some("http://localhost:80/x?y=1"));
        assert_eq!(last_url("nothing"), None);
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
