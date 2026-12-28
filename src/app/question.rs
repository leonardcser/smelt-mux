//! Asks before something ends that would lose anything.

use super::App;
use super::overlay::Overlay;
use super::space::Key;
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

impl Question {
    /// What the answer `key` ends, which is nothing for any other key.
    pub fn ends(self, key: &str) -> Vec<Key> {
        let mut answers = self.answers.into_iter();
        let answer = answers.find(|answer| answer.key == key);
        answer.map(|answer| answer.ends).unwrap_or_default()
    }
}

impl App {
    pub fn ask(&mut self, text: String, answers: &[(&'static str, &'static str, &[Key])]) {
        let answers = answers.iter().map(|(key, text, ends)| Answer {
            key,
            text,
            ends: ends.to_vec(),
        });
        self.message = None;
        self.overlay = Some(Overlay::Question(Question {
            text,
            answers: answers.collect(),
        }));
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
        let life = self.lives.get(key);
        let has_text = life.is_some_and(|life| !life.typed.is_empty());
        !self.is_agent(key) || self.home(key) != key || has_text || is_busy
    }

    /// Whether it runs in a terminal elsewhere and lets nobody else end it.
    pub fn is_out_of_hand(&self, key: &Key) -> bool {
        self.home(key) == key && self.item(key).is_some_and(|item| item.locked)
    }

    pub fn out_of_hand(&self, key: &Key) -> String {
        let name = self.name(key);
        format!("\"{name}\" can only be closed in its own terminal")
    }

    pub fn name(&self, key: &Key) -> String {
        let item = self.item(key);
        item.map_or_else(|| "it".into(), |item| item.label())
    }
}
