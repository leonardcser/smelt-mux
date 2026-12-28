//! Runs the programs that show things, for what is in view and what may be next.

use std::time::{Duration, Instant};

use smelt_pty::Exit;

use super::draw;
use super::rows::Tab;
use super::space::{Key, Space};
use super::views::{self, Fate};
use super::{App, Link, Screen};

/// How long a row is selected before its program shows, so going through the
/// list does not start one for each.
pub const REST: Duration = Duration::from_millis(80);
/// How many programs run ahead for what may be in view next.
const NEAR: usize = 4;
/// How long something is in front before a shell gets ready in its directory, so
/// going past many does not start one for each.
const STAY: Duration = Duration::from_millis(500);
/// How long one may take to start before it says what it waits for.
const SLOW: Duration = Duration::from_secs(1);
/// How often to look whether a program shows something.
const LOOK: Duration = Duration::from_millis(8);
/// How long the user is away before a new version of the app takes over.
pub const AWAY: Duration = Duration::from_secs(60);

impl App {
    /// What is in view, and which of it has the focus.
    pub(super) fn in_view(&self) -> (Vec<Key>, Option<Key>) {
        if self.is_covered() {
            return Default::default();
        }
        match self.screen {
            Screen::Front => {
                let Some(window) = self.space().and_then(Space::window) else {
                    return Default::default();
                };
                let shown = window.shown().into_iter().map(|pane| pane.key.clone());
                (shown.collect(), Some(window.focus.clone()))
            }
            Screen::List => {
                if let Some(windows) = self.preview_windows() {
                    let panes = windows.iter().flat_map(|window| window.panes.all());
                    return (panes.map(|pane| pane.key.clone()).collect(), None);
                }
                let shown = self.target().filter(|_| self.tab != Tab::Usage);
                let typing = shown.clone().filter(|_| self.typing);
                (shown.into_iter().collect(), typing)
            }
        }
    }

    /// Runs the programs for what is in view. Returns when to look again, if
    /// nothing happens before.
    pub fn settle(&mut self) -> Option<Duration> {
        self.search_past();
        self.follow();
        self.drop_ended();
        let (visible, focus) = self.in_view();
        let ready = focus
            .as_ref()
            .filter(|key| self.feed(key).is_some_and(|feed| feed.link == Link::Up));
        if !self.is_covered() && self.last_focus.as_ref() != ready {
            self.last_focus = ready.cloned();
            if let Some(key) = ready.filter(|key| self.sleeping(key))
                && let Some(cwd) = self.cwd(key).map(str::to_owned)
            {
                self.lives.change(key, |life| life.failed = None);
                self.revive(key, cwd);
            }
        }
        let mut wait = None;
        let rest = REST.max(self.hold.pause());
        let rest = rest.saturating_sub(self.moved.elapsed());
        for key in &visible {
            if self.screen == Screen::List
                && !self.typing
                && self.views.get(key).is_none()
                && !rest.is_zero()
            {
                wait = Some(rest);
                continue;
            }
            self.show(key);
        }
        let focus = focus.filter(|_| self.focused);
        self.views.focus(focus.as_ref());
        let seen = focus.as_ref().map(|key| self.subject(key));
        if let Some(key) = seen
            && let Some(item) = self.items.get(key)
            && self.saved.see(&key.clone(), item)
        {
            self.unsaved = true;
            self.refresh();
        }
        let mut kept = visible;
        let mut blank = self.views.update();
        if !kept.is_empty() && wait.is_none() {
            let near = self.near();
            let room = views::MOST.saturating_sub(kept.len());
            kept.extend(near.into_iter().take(NEAR.min(room)));
            // One after the other, so they do not slow down what is in view.
            let is_new = |key: &&Key| self.views.get(key).is_none() && self.items.contains_key(key);
            let next = kept.iter().find(is_new).filter(|_| !blank).cloned();
            if let Some(next) = next {
                self.show(&next);
                self.give_likely_size(&next);
                blank |= self.views.get(&next).is_some();
            }
        }
        self.views.trim(&kept);
        self.catch_up();
        let starts = self.lives.iter().any(|(_, life)| life.starts());
        if !blank && wait.is_none() && !starts {
            wait = self.prepare();
        }
        let started = focus.and_then(|key| self.starts_for(&key));
        if let Some(rest) = started.and_then(|since| SLOW.checked_sub(since)) {
            wait = Some(wait.unwrap_or(Duration::MAX).min(rest));
        }
        if blank {
            wait = Some(wait.unwrap_or(Duration::MAX).min(LOOK));
        }
        if let Some(rest) = self.next_keys_in().filter(|rest| !rest.is_zero()) {
            wait = Some(wait.unwrap_or(Duration::MAX).min(rest));
        }
        wait
    }

    /// Whether the app can start again without its user noticing or losing
    /// anything.
    pub fn can_restart(&self) -> bool {
        let is_open = self.finder.is_some()
            || self.overlay.is_some()
            || self.reading.is_some()
            || self.machine_top.is_some();
        let is_busy = self.lives.is_busy() || self.awaited.is_some();
        !self.focused && self.left_at.elapsed() >= AWAY && !is_open && !is_busy
    }

    /// Lets every machine have ready what it shows next. Returns when to do so
    /// again, if nothing happens before.
    fn prepare(&mut self) -> Option<Duration> {
        let place = self.directory();
        if self.stay.as_ref().map(|(place, _)| place) != place.as_ref() {
            self.stay = place.map(|place| (place, Instant::now()));
        }
        let rest = self.stay.as_ref();
        let rest = rest.map(|(_, since)| STAY.saturating_sub(since.elapsed()));
        let rest = rest.filter(|rest| !rest.is_zero());
        // The line at the bottom is below what a whole window shows.
        let status = self.layout.leaf_rect(draw::STATUS)?;
        let size = (status.width, status.y);
        for station in &self.stations {
            let stay = self.stay.as_ref();
            let stay = stay.filter(|_| rest.is_none() && self.focused);
            let cwd = stay.filter(|((machine, _), _)| *machine == station.machine.name);
            let cwd = cwd.map(|((_, cwd), _)| cwd.as_str());
            for feed in station.feeds.iter().filter(|feed| feed.link == Link::Up) {
                let events = Box::new(self.events());
                feed.source.prepare(size, cwd, events);
            }
        }
        rest
    }

    /// What the user may well look at next and that shows without a doubt, the
    /// likeliest first.
    pub fn near(&self) -> Vec<Key> {
        let keys: Vec<_> = match self.screen {
            _ if self.finder.is_some() => Vec::new(),
            Screen::List => {
                let steps = [1, -1, 2, 3].into_iter();
                let rows = steps.filter_map(|step| {
                    let at = self.cursor.checked_add_signed(step)?;
                    self.row_key(self.rows.get(at)?)
                });
                rows.collect()
            }
            Screen::Front => {
                let calls = self.agents();
                let calls = calls.filter(|(key, item)| self.status(key, item).calls());
                let calls = calls.map(|(key, _)| self.home(key).clone());
                let windows = self.space().into_iter().flat_map(|space| {
                    let count = space.windows.len();
                    let others = (1..count).map(move |step| (space.active + step) % count);
                    others.map(|at| space.windows[at].focus.clone())
                });
                windows.chain(calls).collect()
            }
        };
        let shows = |key: &Key| {
            let runs = self.items.get(key).is_some_and(|item| !item.has_ended());
            let feed = self.feed(key).filter(|feed| feed.link == Link::Up);
            runs && feed.is_some() && self.lives.failure(key).is_none() && !self.ends(key)
        };
        keys.into_iter().filter(shows).collect()
    }

    /// The size that one will have once it is in view. A terminal gets its size
    /// from whoever uses it, so it keeps the one it has until then.
    fn give_likely_size(&mut self, key: &Key) {
        let leaf = match self.screen {
            Screen::List => self.layout.leaf_rect(draw::PREVIEW),
            Screen::Front => self.focused_leaf().map(|(_, rect)| rect),
        };
        if let Some(rect) = leaf
            && self.is_agent(key)
        {
            self.views.resize(key, (rect.width, rect.height));
        }
    }

    pub fn show(&mut self, key: &Key) {
        let shown = self.views.touch(key);
        let lost = self.views.get(key).map(|view| view.fate()) == Some(Fate::Lost);
        let is_over = self.lives.failure(key).is_some() || self.ends(key);
        if shown && !lost || is_over || self.lives.is_reviving(key) {
            return;
        }
        let Some(feed) = self.feed(key).filter(|feed| feed.link == Link::Up) else {
            return;
        };
        if self.items.contains_key(key) || self.lives.is_fresh(key) {
            match feed.source.show(&key.id, Box::new(self.events())) {
                Ok(terminal) => self.views.insert(key.clone(), terminal),
                Err(error) => {
                    self.lives.change(key, |life| life.failed = Some(error));
                }
            }
        }
    }

    /// Shows again what ended or failed. False when it runs.
    pub fn retry(&mut self, key: &Key) -> bool {
        if self.begin_again(key) {
            return true;
        }
        if self.sleeping(key) {
            self.last_focus = None;
            return true;
        }
        let fate = self.views.get(key).map(|view| view.fate());
        let ended = matches!(fate, Some(Fate::Ended(_)));
        if ended {
            self.views.remove(key);
        }
        let failed = self.lives.change(key, |life| life.failed.take());
        failed.is_some() || ended
    }

    /// Why a pane cannot show anything for now.
    pub fn trouble(&self, key: &Key) -> Option<String> {
        if let Some(error) = self.lives.failure(key) {
            return Some(format!("{error} - enter tries again"));
        }
        if let Some(Fate::Ended(exit)) = self.views.get(key).map(|view| view.fate()) {
            let reason = match exit {
                Exit::Failed(error) => error,
                // Its last screen says it all.
                _ if self.stays(key) => return None,
                Exit::Code(code) => format!("ended with code {code}"),
                Exit::Signal(signal) => format!("ended by signal {signal}"),
                Exit::Lost => "lost".into(),
            };
            return Some(format!("{reason} - enter opens it again"));
        }
        match self.feed(key).map(|feed| &feed.link) {
            None => Some(format!("{} is not in the config", key.machine)),
            Some(Link::Waiting) => Some(format!("connecting to {}", key.machine)),
            Some(Link::Down(error)) => Some(format!("{}: {error}", key.machine)),
            Some(Link::Up) if self.sleeping(key) => Some("sleeping - enter to resume".into()),
            Some(Link::Up) => {
                let is_slow = self.starts_for(key).is_some_and(|since| since >= SLOW);
                is_slow.then(|| format!("waiting for {}", key.machine))
            }
        }
    }
}
