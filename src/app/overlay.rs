//! What takes every key and paste until it is gone, whatever is below it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use smelt_pty::{Exit, Terminal};

use super::App;
use super::question::Question;
use super::space::Key;

pub enum Overlay {
    Popup(Popup),
    Question(Question),
    Prompt(Prompt),
    /// All the keys. Any key turns the page or leaves the last one, and
    /// `esc` and `q` leave at once.
    Help(Page),
}

/// Where the user is in the help, and how many pages that has at this size.
#[derive(Clone, Copy, Default)]
pub struct Page {
    pub at: usize,
    pages: usize,
}

impl Page {
    pub fn is_last(self) -> bool {
        self.at + 1 >= self.pages
    }

    pub fn turn_within(&mut self, pages: usize) {
        self.pages = pages;
        self.at = self.at.min(pages.saturating_sub(1));
    }
}

/// A command that covers everything until it ends.
pub struct Popup {
    pub terminal: Terminal,
    pub title: String,
}

/// A line of text that a command asks for.
pub struct Prompt {
    pub ask: Ask,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    WindowName,
    WindowNumber,
}

impl App {
    /// Whether the programs are out of sight.
    pub fn is_covered(&self) -> bool {
        matches!(self.overlay, Some(Overlay::Popup(_) | Overlay::Help(_)))
    }

    pub fn overlay_key(&mut self, key: KeyEvent) {
        match &mut self.overlay {
            Some(Overlay::Popup(popup)) if popup.terminal.is_running() => popup.terminal.key(key),
            Some(Overlay::Help(page))
                if !page.is_last() && !matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) =>
            {
                page.at += 1;
            }
            Some(Overlay::Popup(_) | Overlay::Help(_)) => self.overlay = None,
            Some(Overlay::Question(_)) => {
                let answer = match key.code {
                    KeyCode::Char(c) => c.to_string(),
                    _ => String::new(),
                };
                self.answer_question(&answer);
            }
            Some(Overlay::Prompt(prompt)) => match key.code {
                KeyCode::Esc => self.overlay = None,
                KeyCode::Enter => self.answer_prompt(),
                _ => {
                    edit(&mut prompt.text, key);
                }
            },
            None => {}
        }
    }

    pub fn overlay_paste(&mut self, text: &str) {
        match &mut self.overlay {
            Some(Overlay::Popup(popup)) => popup.terminal.paste(text),
            Some(Overlay::Question(_)) => self.answer_question(""),
            Some(Overlay::Prompt(prompt)) => prompt.text.push_str(text.trim()),
            Some(Overlay::Help(_)) | None => {}
        }
    }

    /// A popup whose command failed stays, so its user can read why.
    pub fn close_ended_popup(&mut self) {
        if let Some(Overlay::Popup(popup)) = &self.overlay
            && popup.terminal.exit() == Some(Exit::Code(0))
        {
            self.overlay = None;
        }
    }

    pub fn answer_question(&mut self, key: &str) {
        let is_question = |it: &mut Overlay| matches!(it, Overlay::Question(_));
        if let Some(Overlay::Question(question)) = self.overlay.take_if(is_question) {
            let ends: Vec<Key> = question.ends(key);
            self.end(&ends, true);
        }
    }

    pub fn prompt(&mut self, ask: Ask, text: String) {
        self.overlay = Some(Overlay::Prompt(Prompt { ask, text }));
    }

    fn answer_prompt(&mut self) {
        let is_prompt = |it: &mut Overlay| matches!(it, Overlay::Prompt(_));
        let Some(Overlay::Prompt(Prompt { ask, text })) = self.overlay.take_if(is_prompt) else {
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
}

/// Whether `key` edits a line of text.
pub fn edit(text: &mut String, key: KeyEvent) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
