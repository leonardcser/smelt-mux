//! Asks before something ends that cannot come back as it was.

use super::App;
use super::space::Key;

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

    /// Ends agents and terminals with their panes, and asks first if that ends
    /// work, or if they started agents that would run on. `what` says what the
    /// user does.
    pub fn ask_to_end(&mut self, what: &str, keys: Vec<Key>) {
        let mut keys: Vec<_> = keys.iter().map(|key| self.subject(key).clone()).collect();
        keys.sort();
        keys.dedup();
        let (mut works, mut refused, mut terminals) = (0, None, 0);
        for key in &keys {
            let Some(item) = self.items.get(key) else {
                continue;
            };
            if self.is_agent(key) {
                refused = refused.or(self.refused.get(key));
                works += usize::from(item.is_busy());
            } else {
                terminals += usize::from(!item.has_ended());
            }
        }
        let why = [
            match works {
                0 => refused.cloned(),
                1 => Some("the agent still works".to_owned()),
                count => Some(format!("{count} agents still work")),
            },
            match terminals {
                0 => None,
                1 => Some("a terminal ends".to_owned()),
                count => Some(format!("{count} terminals end")),
            },
        ];
        let below = self.agents().filter(|(key, _)| self.is_below(key, &keys));
        let below: Vec<_> = below.filter(|(key, _)| !keys.contains(key)).collect();
        let busy = below.iter().filter(|(_, item)| item.is_busy()).count();
        let started = match (below.len(), busy) {
            (0, _) => None,
            (1, 0) => Some("an agent it started runs on".to_owned()),
            (1, _) => Some("an agent it started still works".to_owned()),
            (count, 0) => Some(format!("{count} agents it started run on")),
            (count, 1) => Some(format!("1 of the {count} agents it started still works")),
            (count, busy) => Some(format!(
                "{busy} of the {count} agents it started still work"
            )),
        };
        let why: Vec<_> = why.into_iter().chain([started]).flatten().collect();
        let text = format!("{what}? {}", why.join(", "));
        let below: Vec<_> = below.into_iter().map(|(key, _)| key.clone()).collect();
        if why.is_empty() {
            self.end(&keys, false);
        } else if below.is_empty() {
            self.ask(text, &[("y", "yes", &keys)]);
        } else {
            let all = [&keys[..], &below].concat();
            self.ask(text, &[("a", "end all", &all), ("o", "only this", &keys)]);
        }
    }

    /// One did not stop, and says why.
    pub fn stopped(&mut self, key: &Key, now: bool, result: Result<(), String>) {
        let Err(error) = result else {
            self.drop_view(&self.home(key).clone());
            return;
        };
        self.take_back(key);
        self.refresh();
        let text = format!("{} does not stop: {error}", self.name(key));
        if !now {
            self.refused.insert(key.clone(), error);
        }
        // Only where keys go to the list. Elsewhere they are for a program.
        let in_list = self.is_in_list();
        if now || !in_list || self.question.is_some() || self.prompt.is_some() {
            self.message = Some(text);
        } else {
            let key = std::slice::from_ref(key);
            self.ask(format!("{text}. stop it anyway?"), &[("y", "yes", key)]);
        }
    }

    pub fn name(&self, key: &Key) -> String {
        let item = self.items.get(key);
        item.map_or_else(|| "it".into(), |item| item.label())
    }
}
