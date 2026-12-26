//! Asks before something ends that cannot come back as it was.

use super::App;
use super::space::Key;

/// Covers the status line until it is answered. Any key but `y` means no.
pub struct Question {
    pub text: String,
    /// What a yes ends, whatever it does.
    ends: Vec<Key>,
}

impl App {
    fn ask(&mut self, text: String, ends: Vec<Key>) {
        self.message = None;
        self.question = Some(Question { text, ends });
    }

    pub fn answer_question(&mut self, yes: bool) {
        if let Some(question) = self.question.take().filter(|_| yes) {
            self.end(&question.ends, true);
        }
    }

    /// Ends agents and terminals with their panes, and asks first if that ends
    /// work. `what` says what the user does.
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
        let why: Vec<_> = why.into_iter().flatten().collect();
        match why.is_empty() {
            true => self.end(&keys, false),
            false => self.ask(format!("{what}? {}", why.join(", ")), keys),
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
            self.ask(format!("{text}. stop it anyway?"), vec![key.clone()]);
        }
    }

    pub fn name(&self, key: &Key) -> String {
        let item = self.items.get(key);
        item.map_or_else(|| "it".into(), |item| item.label())
    }
}
