//! How agents and terminals end, and what happens to their panes.

use std::sync::Arc;

use smelt_pty::Exit;

use super::changes::Change;
use super::life::{Life, Stop};
use super::rows::{Row, Tab};
use super::space::Key;
use super::{App, Feed, Link, Msg, Screen};
use crate::machine::OFFLINE;
use crate::source::Kind;

impl App {
    /// Ends agents and terminals, and closes their panes. An agent that would lose
    /// something goes on, unless all have to end `now`.
    pub fn end(&mut self, keys: &[Key], now: bool) {
        let screen = self.screen;
        let next = self.after_removal(|key| keys.contains(key) && !self.is_out_of_hand(key));
        let target = self
            .target()
            .map(|key| self.home(self.subject(&key)).clone());
        for key in keys {
            let agent = self.subject(key).clone();
            if self.is_out_of_hand(&agent) {
                self.message = Some(self.out_of_hand(&agent));
                continue;
            }
            let home = self.home(&agent).clone();
            let asleep = self.item(&agent).filter(|_| self.sleeping(&agent)).cloned();
            self.saved.forget(&agent);
            if self.items.contains_key(&agent) || self.lives.is_fresh(&agent) {
                self.stop(&agent, now);
            } else if self.lives.get(&home).is_some_and(Life::comes) {
                // It stops once it has started.
                let window = self.window_of(&home);
                let stop = Stop { window };
                self.lives.change(&home, |life| life.stopping = Some(stop));
            } else {
                self.drop_view(&home);
                if let Some(item) = asleep.filter(|_| self.is_agent(&agent)) {
                    self.note_past(&agent, &item);
                    self.done.push(Change::Dropped(agent, Box::new(item)));
                    self.undone.clear();
                }
            }
            self.close_pane(&home);
            if target.as_ref() == Some(&home) {
                self.closed = Some((home, screen));
            }
        }
        if let Some(next) = next {
            self.select(&next);
        }
        self.refresh();
    }

    /// Stops an agent or a terminal. The terminal that shows an agent ends too.
    pub fn stop(&mut self, key: &Key, now: bool) {
        let Some(feed) = self.feed(key) else { return };
        let source = Arc::clone(&feed.source);
        let home = self.home(key).clone();
        let around = self.feed(&home).filter(|_| home != *key);
        let around = around.map(|feed| Arc::clone(&feed.source));
        let (tell, key) = (self.tell.clone(), key.clone());
        let before = self.lives.get(&home).and_then(|life| life.stopping?.window);
        let window = self.window_of(&home).or(before);
        for key in [&home, &key] {
            let stop = Stop { window };
            self.lives.change(key, |life| life.stopping = Some(stop));
        }
        // Nothing is left of one in which nothing was said.
        if let Some(item) = self.item(&key).filter(|item| !item.unused).cloned() {
            if self.is_agent(&key) {
                self.note_past(&key, &item);
            }
            self.done.push(Change::Stopped(key.clone(), Box::new(item)));
            self.undone.clear();
        }
        tokio::spawn(async move {
            let mut result = source.stop(&key.id, now).await;
            if let Some(around) = around {
                result = around.stop(&home.id, now).await;
            }
            let _ = tell.send(Msg::Stopped(key, now, result));
        });
    }

    /// One ended, or did not and says why. Unless it had to end `now`, that may be
    /// since something would be lost.
    pub fn stopped(&mut self, key: &Key, now: bool, result: Result<(), String>) {
        let home = self.home(key).clone();
        let Err(error) = result else {
            self.drop_view(&home);
            self.forget_untold(key);
            self.forget_untold(&home);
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
        if !now && was_at.is_some() && error != OFFLINE && self.overlay.is_none() {
            let ends = std::slice::from_ref(key);
            self.ask(format!("{error}, close \"{name}\"?"), &[("y", "yes", ends)]);
        } else {
            self.message = Some(format!("\"{name}\" did not close: {error}"));
        }
    }

    /// Something still runs that was to stop. It gets back the window it had,
    /// which `opens` if its user was there.
    fn take_back(&mut self, key: &Key, opens: bool) {
        self.done.retain(|change| change.closed() != Some(key));
        if self.is_agent(key)
            && let Some(item) = self.items.get(key).filter(|item| !item.unused)
        {
            self.unsaved |= self.saved.remember(key, item);
        }
        let home = self.home(key).clone();
        let window = self.lives.change(key, |life| life.stopping.take()?.window);
        self.lives.change(&home, |life| life.stopping = None);
        // Its machine may be away, which is no reason to look at it.
        let is_up = |feed: &Feed| feed.link == Link::Up;
        let Some(window) = window.filter(|_| self.feed(key).is_some_and(is_up)) else {
            return;
        };
        if self.window_of(&home).is_none()
            && let Some(at) = self.add_window(&home)
        {
            let space = &mut self.saved.spaces[at];
            let last = space.windows.len() - 1;
            space.shift(last, window.min(last));
            self.update_panes();
            if opens {
                self.open(&home);
            }
        }
    }

    /// A shell reports its own exit. A preview can exit successfully even when
    /// shutdown killed the agent, so its exit never closes the conversation.
    pub fn drop_ended(&mut self) {
        let shells = self.views.ended().filter(|(key, exit)| {
            matches!(exit, Exit::Code(_))
                && self.kind(key) == Some(Kind::Terminal)
                && !self.stays(key)
                && self.subject(key) == *key
                && !self
                    .panes()
                    .any(|pane| pane.key == **key && pane.resume.is_some())
        });
        let done: Vec<_> = shells.map(|(key, _)| key.clone()).collect();
        for key in &done {
            let stop = Stop { window: None };
            self.lives.change(key, |life| life.stopping = Some(stop));
            self.drop_pane(key);
            self.forget_untold(key);
        }
        if !done.is_empty() {
            self.refresh();
        }
    }

    /// One that its source told of is gone once it tells of it no more.
    fn forget_untold(&mut self, key: &Key) {
        if !self.items.contains_key(key) {
            self.lives.forget(key);
        }
    }

    pub fn stays(&self, key: &Key) -> bool {
        self.items.get(key).is_some_and(|item| item.stays)
    }

    /// Closes the pane of something that ended, or that nobody wants to see.
    pub fn drop_pane(&mut self, key: &Key) {
        self.drop_view(key);
        self.close_pane(key);
    }

    /// Ends the program that shows something, with all that was typed there.
    pub fn drop_view(&mut self, key: &Key) {
        self.views.remove(key);
        self.lives.change(key, |life| life.typed.clear());
        self.cancel_upload(key);
    }

    pub fn close_pane(&mut self, key: &Key) {
        self.lives.close(key);
        self.saved.close_panes(|pane| pane == key);
        self.unsaved = true;
        if self.saved.spaces.is_empty() && self.screen == Screen::Front {
            self.show_list(Tab::Agents);
        }
    }
}
