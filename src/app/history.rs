//! The agents of before, which the finder offers to go on with.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinSet;
use tokio::time::sleep;

use super::finder::{Candidate, Place, Scope};
use super::space::Key;
use super::state::now_ms;
use super::tree::starter_id;
use super::{App, Msg};
use crate::source::{Item, Kind, Past};

/// Shared out by how lately one ended. The last one gets an eighth, which is less
/// than what an agent that runs gets.
const LATELY: u32 = 80;
/// How many characters to type before the machines search what was said.
const SEARCHED: usize = 3;
/// How long nobody types before they do.
const PAUSE: Duration = Duration::from_millis(150);

impl App {
    /// Asks a machine for its agents of before.
    pub fn look_back(&self, machine: usize) {
        for (at, feed) in self.stations[machine].feeds.iter().enumerate() {
            let (source, tell) = (Arc::clone(&feed.source), self.tell.clone());
            tokio::spawn(async move {
                if let Ok(past) = source.past().await {
                    let _ = tell.send(Msg::Past(machine, at, past));
                }
            });
        }
    }

    pub fn learn_past(&mut self, machine: usize, feed: usize, past: Vec<Past>) {
        let station = &self.stations[machine];
        let source = station.feeds[feed].source.name();
        let is_ours = |key: &Key| key.machine == station.machine.name && key.source == source;
        let mut before = std::mem::take(&mut self.past);
        self.past = before.extract_if(.., |key, _| !is_ours(key)).collect();
        for mut past in past {
            let key = Key {
                machine: station.machine.name.clone(),
                source: source.to_owned(),
                id: past.item.id.clone(),
            };
            // The answer may be from just before it ended.
            if let Some(known) = before.get(&key) {
                past.ended_at_ms = past.ended_at_ms.max(known.ended_at_ms);
            }
            self.past.insert(key, past);
        }
        self.offer_places();
    }

    /// Remembers one that ends now, so it is the last one before its machine says
    /// so.
    pub fn note_past(&mut self, key: &Key, item: &Item) {
        let past = self.past.entry(key.clone()).or_insert_with(|| Past {
            item: item.clone(),
            title: item.name.clone(),
            ended_at_ms: 0,
        });
        past.item = item.clone();
        past.ended_at_ms = now_ms();
    }

    /// Those that ended, the last one first. One that hung below another agent shows
    /// only once something is typed.
    pub fn past_candidates(&self, scope: Scope) -> Vec<Candidate> {
        let mut past: Vec<_> = self.past.iter().collect();
        let runs: HashSet<_> = self.agents().map(|(key, _)| key).collect();
        let known = runs.iter().copied().chain(self.past.keys());
        let known: HashSet<_> = known.map(|key| &*key.id).collect();
        let is_below = |item: &Item| starter_id(item).is_some_and(|id| known.contains(id));
        past.retain(|(key, _)| !runs.contains(key));
        past.sort_by_key(|(_, past)| std::cmp::Reverse(past.ended_at_ms));
        let candidates = past.into_iter().enumerate().map(|(rank, (key, past))| {
            let project = self.prefix(&key.machine) + &past.item.project;
            Candidate {
                text: format!("{project}  {}", past.title),
                title: Some(project.len()),
                near: LATELY / (rank as u32 + 8),
                place: Place::Past(key.clone()),
                once_typed: scope == Scope::Places || is_below(&past.item),
            }
        });
        candidates.collect()
    }

    pub fn ended_at_ms(&self, key: &Key) -> Option<u64> {
        Some(self.past.get(key)?.ended_at_ms)
    }

    pub fn past_cwd(&self, key: &Key) -> Option<&str> {
        Some(&self.past.get(key)?.item.cwd)
    }

    /// Goes on with one that ended.
    pub fn reopen(&mut self, key: &Key) {
        let Some(item) = self.past.get(key).map(|past| past.item.clone()) else {
            return;
        };
        self.leave_finder();
        self.done.retain(|change| change.closed() != Some(key));
        self.bring_back(key, item);
        self.open(key);
        self.refresh();
    }

    /// Lets the machines search what was said, once the user stops to type.
    pub fn search_past(&mut self) {
        let Some(finder) = &mut self.finder else {
            return;
        };
        let text = finder.query.trim();
        if finder.scope != Scope::Past || finder.searched == text {
            return;
        }
        finder.searched = text.to_owned();
        // Dropping the ones before ends them.
        finder.searches = JoinSet::new();
        if text.chars().count() < SEARCHED {
            return;
        }
        for station in &self.stations {
            let feeds = station.feeds.iter();
            for feed in feeds.filter(|feed| feed.source.kind() == Kind::Agent) {
                let (source, tell) = (Arc::clone(&feed.source), self.tell.clone());
                let (machine, text) = (station.machine.name.clone(), text.to_owned());
                finder.searches.spawn(async move {
                    sleep(PAUSE).await;
                    let Ok(ids) = source.search(&text).await else {
                        return;
                    };
                    let keys = ids.into_iter().map(|id| Key {
                        machine: machine.clone(),
                        source: source.name().to_owned(),
                        id,
                    });
                    let _ = tell.send(Msg::Said(text, keys.collect()));
                });
            }
        }
    }

    pub fn learn_said(&mut self, text: &str, keys: Vec<Key>) {
        let finder = self.finder.as_mut();
        if let Some(finder) = finder.filter(|finder| finder.query.trim() == text) {
            finder.add_said(keys);
        }
    }
}
