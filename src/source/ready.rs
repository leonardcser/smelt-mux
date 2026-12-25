//! Something that is ready before anyone asks for it.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long to wait before replacing one that ended while it waited, so one that
/// cannot run is not started over and over.
const REPLACE: Duration = Duration::from_secs(10);

pub trait Waits {
    fn runs(&mut self) -> bool;
}

/// Holds one until someone takes it.
pub struct Ready<T> {
    slot: Mutex<Option<(T, Instant)>>,
    /// How old one may get.
    lasts: Duration,
}

impl<T: Waits> Ready<T> {
    pub fn new(lasts: Duration) -> Self {
        Self {
            slot: Mutex::new(None),
            lasts,
        }
    }

    fn slot(&self) -> MutexGuard<'_, Option<(T, Instant)>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has one ready that `fits`, a new one if need be.
    pub fn prepare(&self, fits: impl FnOnce(&T) -> bool, new: impl FnOnce() -> Option<T>) {
        let mut slot = self.slot();
        let stays = slot.as_mut().is_some_and(|(one, since)| {
            let age = since.elapsed();
            fits(one) && age < self.lasts && (age < REPLACE || one.runs())
        });
        if !stays {
            *slot = new().map(|one| (one, Instant::now()));
        }
    }

    pub fn look(&self, at: impl FnOnce(&T)) {
        if let Some((one, _)) = &*self.slot() {
            at(one);
        }
    }

    /// Takes the one that is ready, if it `fits`.
    pub fn take(&self, fits: impl FnOnce(&T) -> bool) -> Option<T> {
        let (mut one, since) = self.slot().take_if(|(one, _)| fits(one))?;
        (since.elapsed() < self.lasts && one.runs()).then_some(one)
    }

    pub fn dismiss(&self) {
        *self.slot() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct One(&'static str, bool);

    impl Waits for One {
        fn runs(&mut self) -> bool {
            self.1
        }
    }

    #[test]
    fn one_is_replaced_when_it_does_not_fit_or_is_old_but_not_when_it_just_ended() {
        let ready = Ready::new(Duration::MAX);
        let is = |name: &'static str| move |one: &One| one.0 == name;
        ready.prepare(is("a"), || Some(One("a", true)));
        ready.prepare(is("a"), || unreachable!());
        assert!(ready.take(is("b")).is_none());
        ready.prepare(is("b"), || Some(One("b", false)));
        ready.prepare(is("b"), || unreachable!());
        assert!(ready.take(is("b")).is_none());

        let old = Ready::new(Duration::ZERO);
        old.prepare(is("a"), || Some(One("a", true)));
        assert!(old.take(is("a")).is_none());
    }
}
