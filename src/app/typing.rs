//! What is typed into a program. Some of it has to wait: until the program shows
//! something, or until the files dropped on it are on its machine.

use crossterm::event::Event;
use tokio::task::AbortHandle;

use super::space::Key;
use super::{App, Item, Msg};
use crate::drops;
use crate::source::State;

/// Files on their way to the machine of the pane they were dropped on.
pub struct Upload {
    pub key: Key,
    /// What it says while it goes on.
    pub about: String,
    task: AbortHandle,
}

impl App {
    /// Types a key or pastes text, now or once the program is ready for it.
    pub fn type_into(&mut self, key: &Key, event: Event) {
        // It may have no reason to refuse any more.
        let agent = self.subject(key).clone();
        self.refused.remove(&agent);
        // An answer to it is no talk.
        let asks = |item: &Item| item.state == State::NeedsYou;
        if self.starters.contains_key(&agent) && !self.items.get(&agent).is_some_and(asks) {
            self.unsaved |= self.saved.talk(&agent);
        }
        let waits = match self.views.get(key) {
            Some(view) => view.is_blank(),
            None => self.starting.contains_key(key),
        };
        if waits || self.reviving.contains(key) || self.upload(key).is_some() {
            self.typed.entry(key.clone()).or_default().push(event);
            return;
        }
        if let Event::Paste(text) = &event
            && self.send_files(key, text)
        {
            return;
        }
        let Some(view) = self.views.get(key) else {
            return;
        };
        match event {
            Event::Key(key) => view.terminal().key(key),
            Event::Paste(text) => view.terminal().paste(&text),
            _ => {}
        }
    }

    /// Types what had to wait.
    pub fn catch_up(&mut self) {
        let is_ready = |key: &&Key| {
            let view = self.views.get(key);
            view.is_some_and(|view| !view.is_blank()) && self.upload(key).is_none()
        };
        let ready: Vec<_> = self.typed.keys().filter(is_ready).cloned().collect();
        for key in ready {
            for event in self.typed.remove(&key).unwrap_or_default() {
                self.type_into(&key, event);
            }
        }
    }

    /// The upload that the pane of `key` waits for.
    pub fn upload(&self, key: &Key) -> Option<&Upload> {
        self.uploads.iter().find(|upload| upload.key == *key)
    }

    /// Sends the files that `text` names to the machine of a program, which cannot
    /// read them here. False if there is nothing to send.
    fn send_files(&mut self, key: &Key, text: &str) -> bool {
        let Some(station) = self.station(&key.machine) else {
            return false;
        };
        let machine = station.machine.clone();
        let Some(mut files) = drops::Files::named(text).filter(|_| !machine.here) else {
            return false;
        };
        if self.is_agent(key) {
            // The preview runs here, and attaches images itself.
            files.keep_images();
        }
        let Some(about) = files.about() else {
            return false;
        };
        let tell = self.tell.clone();
        let name = &machine.name;
        let about = format!("sending {about} to {name} - esc cancels");
        let task = tokio::spawn(async move {
            let result = files.send(&machine).await;
            let _ = tell.send(Msg::Uploaded(tokio::task::id(), result));
        });
        self.uploads.push(Upload {
            key: key.clone(),
            about,
            task: task.abort_handle(),
        });
        true
    }

    pub fn uploaded(&mut self, id: tokio::task::Id, result: Result<String, String>) {
        let mut uploads = self.uploads.iter();
        let Some(at) = uploads.position(|upload| upload.task.id() == id) else {
            return;
        };
        let Upload { key, .. } = self.uploads.remove(at);
        match (result, self.views.get(&key)) {
            (Ok(text), Some(view)) => view.terminal().paste(&text),
            (Ok(_), None) => {}
            (Err(error), _) => self.message = Some(format!("{}: {error}", key.machine)),
        }
    }

    /// Whether there was one to cancel.
    pub fn cancel_upload(&mut self, key: &Key) -> bool {
        let count = self.uploads.len();
        self.uploads.retain(|upload| {
            let stays = upload.key != *key;
            if !stays {
                upload.task.abort();
            }
            stays
        });
        self.uploads.len() < count
    }
}
