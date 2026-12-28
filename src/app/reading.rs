//! Reads what a terminal shows: scrolls back in it and copies, with the keys of
//! vi, and opens links.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use smelt_pty::{Snapshot, Unit};

use super::App;

/// Looking back in a terminal, to copy from it.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub column: u16,
    pub row: u16,
    pub selecting: bool,
}

impl App {
    pub fn start_reading(&mut self) {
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

    pub fn read(&mut self, key: KeyEvent) {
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

/// The text of a row in view.
fn row_text(snapshot: &Snapshot, scrolled: usize, row: u16) -> String {
    let at = (snapshot.screen + usize::from(row)).checked_sub(scrolled);
    let line = at.and_then(|at| snapshot.lines.get(at));
    line.map_or_else(String::new, |line| line.text.clone())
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
