//! Asks before something ends, always in the same way.

use super::rows::Row;
use super::space::Key;
use super::{App, Screen};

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
            self.end(&answer.ends);
        }
    }

    /// Asks whether to end agents and terminals with their panes, and all that
    /// they started. `what` names them.
    pub fn ask_to_close(&mut self, what: &str, keys: Vec<Key>) {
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

    /// Whether it runs in a terminal elsewhere and lets nobody else end it.
    pub fn is_out_of_hand(&self, key: &Key) -> bool {
        self.home(key) == key && self.item(key).is_some_and(|item| item.locked)
    }

    pub fn out_of_hand(&self, key: &Key) -> String {
        let name = self.name(key);
        format!("\"{name}\" can only be closed in its own terminal")
    }

    /// One ended, or did not and says why.
    pub fn stopped(&mut self, key: &Key, result: Result<(), String>) {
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
        self.message = Some(format!("\"{}\" did not close: {error}", self.name(key)));
    }

    pub fn name(&self, key: &Key) -> String {
        let item = self.item(key);
        item.map_or_else(|| "it".into(), |item| item.label())
    }
}
