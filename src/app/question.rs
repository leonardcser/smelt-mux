//! Asks before something ends that would lose anything.

use super::rows::Row;
use super::space::Key;
use super::{App, Screen};
use crate::machine::OFFLINE;
use crate::source::State;

/// Covers the status line until it is answered. Any other key means no.
pub struct Question {
    pub text: String,
    pub answers: Vec<Answer>,
}

pub struct Answer {
    pub key: &'static str,
    pub text: &'static str,
    /// What it ends, whatever that does.
    ends: Vec<Key>,
}

impl App {
    fn ask(&mut self, text: String, answers: &[(&'static str, &'static str, &[Key])]) {
        let answers = answers.iter().map(|(key, text, ends)| Answer {
            key,
            text,
            ends: ends.to_vec(),
        });
        self.message = None;
        self.question = Some(Question {
            text,
            answers: answers.collect(),
        });
    }

    pub fn answer_question(&mut self, key: &str) {
        let answers = self.question.take().map(|question| question.answers);
        let mut answers = answers.into_iter().flatten();
        if let Some(answer) = answers.find(|answer| answer.key == key) {
            self.end(&answer.ends, true);
        }
    }

    /// Ends agents and terminals with their panes, and all that they started.
    /// Asks first if that may lose anything. `what` names them.
    pub fn close(&mut self, what: &str, keys: Vec<Key>) {
        let mut keys: Vec<_> = keys.iter().map(|key| self.subject(key).clone()).collect();
        keys.sort();
        keys.dedup();
        let Some(first) = keys.first() else { return };
        if keys.iter().all(|key| self.is_out_of_hand(key)) {
            self.message = Some(self.out_of_hand(first));
            return;
        }
        let below = self.agents().map(|(key, _)| key);
        let below = below.filter(|key| self.is_below(key, &keys) && !keys.contains(key));
        let below = below.filter(|key| !self.is_out_of_hand(key));
        let all: Vec<_> = keys.iter().chain(below).cloned().collect();
        if all.len() == keys.len() && !keys.iter().any(|key| self.loses(key)) {
            self.end(&keys, false);
            return;
        }
        let text = match all.len() - keys.len() {
            0 => format!("close {what}?"),
            1 => format!("close {what} and 1 sub-agent?"),
            count => format!("close {what} and {count} sub-agents?"),
        };
        let mut answers = vec![("y", "yes", &all[..])];
        if all.len() > keys.len() {
            answers.push(("o", "without sub-agents", &keys));
        }
        self.ask(text, &answers);
    }

    /// Whether something is lost for sure when it ends. The conversation of an
    /// agent stays, but not what it does, nor the terminal it runs in.
    fn loses(&self, key: &Key) -> bool {
        let is_busy = self.item(key).is_some_and(|item| {
            item.background || item.state.is_under_way() || item.state == State::NeedsYou
        });
        !self.is_agent(key) || self.home(key) != key || self.typed.contains_key(key) || is_busy
    }

    /// Whether it runs in a terminal elsewhere and lets nobody else end it.
    pub fn is_out_of_hand(&self, key: &Key) -> bool {
        self.home(key) == key && self.item(key).is_some_and(|item| item.locked)
    }

    pub fn out_of_hand(&self, key: &Key) -> String {
        let name = self.name(key);
        format!("\"{name}\" can only be closed in its own terminal")
    }

    /// One ended, or did not and says why. Unless it had to end `now`, that may be
    /// since something would be lost.
    pub fn stopped(&mut self, key: &Key, now: bool, result: Result<(), String>) {
        let home = self.home(key).clone();
        let Err(error) = result else {
            self.drop_view(&home);
            return;
        };
        // Unless the user went on with something else.
        let was_at = self.closed.take_if(|(closed, _)| *closed == home);
        let was_at = was_at.map(|(_, screen)| screen);
        self.take_back(key, was_at == Some(Screen::Front));
        self.refresh();
        let row = Row::Agent(key.clone());
        if was_at == Some(Screen::List) && self.stops().contains(&row) {
            self.select(&row);
        }
        let name = self.name(key);
        if !now && was_at.is_some() && error != OFFLINE {
            let ends = std::slice::from_ref(key);
            self.ask(format!("{error}, close \"{name}\"?"), &[("y", "yes", ends)]);
        } else {
            self.message = Some(format!("\"{name}\" did not close: {error}"));
        }
    }

    pub fn name(&self, key: &Key) -> String {
        let item = self.item(key);
        item.map_or_else(|| "it".into(), |item| item.label())
    }
}
