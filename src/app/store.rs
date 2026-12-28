//! The file with what the app remembers. Several apps may run on a machine, and
//! each writes only what it changed.

use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

use super::state::Saved;
use crate::terminal::state_dir;

pub struct Store {
    path: PathBuf,
    /// What the file and the app agreed on last.
    base: Value,
}

impl Store {
    pub fn open() -> Result<(Self, Saved)> {
        Self::at(state_dir()?.join("state.json"))
    }

    fn at(path: PathBuf) -> Result<(Self, Saved)> {
        let saved = match read(&path)? {
            Some(known) => serde_json::from_value(known).with_context(|| named(&path))?,
            None => Saved::default(),
        };
        let base = serde_json::to_value(&saved)?;
        Ok((Self { path, base }, saved))
    }

    /// Writes what changed in `saved`, and takes in what other apps changed. The
    /// open projects stay as they are here. Returns whether there was any.
    pub fn sync(&mut self, saved: &mut Saved) -> Result<bool> {
        let lock = File::create(self.path.with_extension("lock"))?;
        lock.lock()?;
        let ours = serde_json::to_value(&*saved)?;
        let theirs = read(&self.path)?;
        let merged = match &theirs {
            Some(theirs) => merge(Some(&self.base), Some(&ours), Some(theirs)),
            None => Some(ours.clone()),
        };
        let merged = merged.unwrap_or_default();
        if theirs.as_ref() != Some(&merged) {
            let staged = self.path.with_extension("new");
            fs::write(&staged, serde_json::to_vec_pretty(&merged)?)?;
            fs::rename(staged, &self.path)?;
        }
        let is_news = merged != ours;
        if is_news {
            let mut known: Saved =
                serde_json::from_value(merged).with_context(|| named(&self.path))?;
            known.spaces = std::mem::take(&mut saved.spaces);
            *saved = known;
        }
        self.base = serde_json::to_value(&*saved)?;
        Ok(is_news)
    }
}

fn named(path: &Path) -> String {
    path.display().to_string()
}

fn read(path: &Path) -> Result<Option<Value>> {
    match fs::read(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        text => Ok(Some(
            serde_json::from_slice(&text?).with_context(|| named(path))?,
        )),
    }
}

/// `theirs` with what changed from `base` to `ours`. Nothing stands for what is
/// not there.
fn merge(base: Option<&Value>, ours: Option<&Value>, theirs: Option<&Value>) -> Option<Value> {
    let (Some(Value::Object(ours)), Some(Value::Object(theirs))) = (ours, theirs) else {
        return if ours == base { theirs } else { ours }.cloned();
    };
    let base = base.and_then(Value::as_object);
    let others = theirs.keys().filter(|name| !ours.contains_key(*name));
    let merged = ours.keys().chain(others).filter_map(|name| {
        let before = base.and_then(|base| base.get(name));
        let value = merge(before, ours.get(name), theirs.get(name))?;
        Some((name.clone(), value))
    });
    Some(Value::Object(merged.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::space::{Key, Project, Space};
    use crate::app::state::Mark;
    use crate::source::Item;

    #[test]
    fn two_apps_keep_what_each_of_them_changed() {
        let directory = tempfile::tempdir().unwrap();
        let open = || Store::at(directory.path().join("state.json")).unwrap();
        let key = |id: &str| Key {
            machine: "m".into(),
            source: "smelt".into(),
            id: id.into(),
        };
        let item = Item::default();
        let stashed = |saved: &Saved, id| saved.status(&key(id), &item).stashed;

        let (mut first_store, mut first) = open();
        first.set(&key("a"), &item, Mark::Stashed, true);
        first.remember(&key("gone"), &item);
        first_store.sync(&mut first).unwrap();
        let (mut second_store, mut second) = open();

        first.set(&key("b"), &item, Mark::Stashed, true);
        let project = Project {
            machine: "m".into(),
            name: "first".into(),
        };
        first.spaces.push(Space::new(project, "/"));
        first_store.sync(&mut first).unwrap();
        second.set(&key("a"), &item, Mark::Stashed, false);
        second.forget(&key("gone"));
        second_store.sync(&mut second).unwrap();
        assert!(!stashed(&second, "a") && stashed(&second, "b"));
        assert!(second.spaces.is_empty());

        first_store.sync(&mut first).unwrap();
        assert!(!stashed(&first, "a") && stashed(&first, "b"));
        assert!(first.agent(&key("gone")).is_none());
        let (_, next) = open();
        assert_eq!(next.spaces[0].project.name, "first");
        assert!(!stashed(&next, "a") && stashed(&next, "b"));
    }
}
