//! How often and how lately the user went to each project.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::history::{DAY_MS, HOUR_MS};

const WEEK_MS: u64 = 7 * DAY_MS;

/// How many it remembers.
const MOST: usize = 1000;

/// The directories of the projects, by machine.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Visits(BTreeMap<String, BTreeMap<String, Visit>>);

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Visit {
    count: u32,
    last_ms: u64,
}

impl Visit {
    /// The count, which weighs less the longer ago the last one was.
    fn score(self, now_ms: u64) -> u64 {
        let weight = match now_ms.saturating_sub(self.last_ms) {
            0..HOUR_MS => 16,
            HOUR_MS..DAY_MS => 8,
            DAY_MS..WEEK_MS => 2,
            WEEK_MS.. => 1,
        };
        u64::from(self.count) * weight
    }
}

impl Visits {
    pub fn add(&mut self, machine: &str, path: String, now_ms: u64) {
        let there = self.0.entry(machine.to_owned()).or_default();
        let visit = there.entry(path).or_insert(Visit {
            count: 0,
            last_ms: now_ms,
        });
        visit.count = visit.count.saturating_add(1);
        visit.last_ms = now_ms;
        let least = self.ranked(now_ms).into_iter().nth(MOST);
        if let Some((machine, path)) = least.map(|(at, path)| (at.to_owned(), path.to_owned()))
            && let Some(there) = self.0.get_mut(&machine)
        {
            there.remove(&path);
        }
    }

    /// The place of each directory, by machine and path. The one used most is 0.
    pub fn ranks(&self, now_ms: u64) -> HashMap<(&str, &str), u32> {
        self.ranked(now_ms).into_iter().zip(0..).collect()
    }

    fn ranked(&self, now_ms: u64) -> Vec<(&str, &str)> {
        let all = self.0.iter().flat_map(|(machine, there)| {
            let there = there.iter();
            there.map(move |(path, visit)| ((&**machine, &**path), visit))
        });
        let mut all: Vec<_> = all.collect();
        all.sort_by_key(|(_, visit)| Reverse((visit.score(now_ms), visit.last_ms)));
        all.into_iter().map(|(at, _)| at).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_used_often_and_lately_is_first_and_the_least_used_goes() {
        let mut visits = Visits::default();
        for _ in 0..5 {
            visits.add("m", "~/old".into(), 0);
        }
        let now = 8 * DAY_MS;
        visits.add("m", "~/once".into(), now);
        visits.add("n", "~/twice".into(), now);
        visits.add("n", "~/twice".into(), now);
        let order = [("n", "~/twice"), ("m", "~/once"), ("m", "~/old")];
        assert_eq!(visits.ranked(now), order);
        for at in 0..MOST {
            visits.add("m", format!("~/{at}"), now);
        }
        let ranks = visits.ranks(now);
        assert_eq!(ranks.len(), MOST);
        assert!(!ranks.contains_key(&("m", "~/old")));
        assert_eq!(ranks[&("n", "~/twice")], 0);
    }
}
