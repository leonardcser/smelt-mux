//! Asks before something ends that cannot come back as it was.

use super::space::Key;
use super::{App, Screen};
use crate::source::Kind;

/// Covers the status line until it is answered. Any key but `y` means no.
pub struct Question {
    pub text: String,
    then: Then,
}

/// What a yes does.
enum Then {
    Close(Vec<Key>),
    /// Each says whether it has to end whatever it does.
    Stop(Vec<(Key, bool)>),
}

impl App {
    fn ask(&mut self, text: String, then: Then) {
        self.message = None;
        self.question = Some(Question { text, then });
    }

    pub fn answer_question(&mut self, yes: bool) {
        match self.question.take().filter(|_| yes).map(|it| it.then) {
            None => {}
            Some(Then::Close(keys)) => self.close(keys),
            Some(Then::Stop(keys)) => {
                for (key, now) in keys {
                    self.stop(&key, now);
                }
                self.refresh();
            }
        }
    }

    /// Closes panes, and asks before that ends or hides what runs. `what` names
    /// them all.
    pub fn ask_to_close(&mut self, what: &str, keys: Vec<Key>) {
        let runs = |key: &&Key| self.items.get(key).is_some_and(|item| !item.has_ended());
        let running: Vec<_> = keys.iter().filter(runs).collect();
        let is_terminal = |key: &&&Key| self.kind(key) == Some(Kind::Terminal);
        let terminals = running.iter().filter(is_terminal).count();
        let agents = running.len() - terminals;
        let what_happens = match (terminals, agents) {
            (0, 0) => return self.close(keys),
            (0, 1) => "the agent runs on".to_owned(),
            (0, _) => "the agents run on".to_owned(),
            (1, _) => "its terminal ends".to_owned(),
            (count, _) => format!("its {count} terminals end"),
        };
        self.ask(format!("close {what}? {what_happens}"), Then::Close(keys));
    }

    /// Stops agents, and asks first if that ends work.
    pub fn ask_to_stop(&mut self, keys: Vec<Key>) {
        let is_busy = |key: &Key| self.items.get(key).is_some_and(|item| item.is_busy());
        let keys = keys.into_iter().map(|key| {
            let busy = is_busy(&key);
            (key, busy)
        });
        let keys: Vec<_> = keys.collect();
        let busy = keys.iter().filter(|(_, busy)| *busy).count();
        let text = match (&keys[..], busy) {
            ([(key, _)], 1) => format!("stop {}? it still works", self.name(key)),
            (_, 0) => {
                for (key, _) in keys {
                    self.stop(&key, false);
                }
                return self.refresh();
            }
            (all, 1) => format!("stop {} agents? 1 still works", all.len()),
            (all, _) => format!("stop {} agents? {busy} still work", all.len()),
        };
        self.ask(text, Then::Stop(keys));
    }

    /// One did not stop, and says why.
    pub fn stopped(&mut self, key: &Key, now: bool, result: Result<(), String>) {
        let Err(error) = result else { return };
        self.stopping.remove(key);
        self.refresh();
        let text = format!("{} does not stop: {error}", self.name(key));
        // Only where keys go to the list. Elsewhere they are for a program.
        let in_list = self.screen == Screen::List && self.is_in_list();
        if now || !in_list || self.question.is_some() || self.prompt.is_some() {
            self.message = Some(text);
        } else {
            let then = Then::Stop(vec![(key.clone(), true)]);
            self.ask(format!("{text}. stop it anyway?"), then);
        }
    }

    fn name(&self, key: &Key) -> String {
        let item = self.items.get(key);
        item.map_or_else(|| "it".into(), |item| item.label())
    }
}
