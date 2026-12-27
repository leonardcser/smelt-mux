//! `~/.config/smelt-mux/config.toml`. Everything in it is optional.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::machine::Machine;

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The other machines, by the names `ssh` knows them by.
    pub machines: Vec<String>,
    /// The ones whose agents may message the agents here while the app runs.
    pub messages_from: Vec<String>,
    /// The app updates smelt and smelt-mux on every machine.
    pub auto_update: bool,
    /// The key that starts the ones for windows and splits.
    pub prefix: Option<String>,
    /// Keys that work in front of every program, and what they do.
    pub keys: BTreeMap<String, String>,
    /// The same for the list.
    pub list: BTreeMap<String, String>,
    /// Commands to run in the directory of what is selected, by key.
    pub actions: BTreeMap<String, Action>,
    pub find: Find,
}

/// A command that a key opens over everything else.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub cmd: String,
    #[serde(default)]
    pub description: String,
}

/// Which directories the finder offers besides the projects.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Find {
    pub roots: Vec<String>,
    pub depth: usize,
    pub hidden: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            machines: Vec::new(),
            messages_from: Vec::new(),
            auto_update: true,
            prefix: None,
            keys: BTreeMap::new(),
            list: BTreeMap::new(),
            actions: BTreeMap::new(),
            find: Find::default(),
        }
    }
}

impl Default for Find {
    fn default() -> Self {
        Self {
            roots: vec!["~".into()],
            depth: 4,
            hidden: false,
        }
    }
}

impl Config {
    /// The other machines. The same config works on each of them.
    pub fn others(&self, here: &Machine) -> impl Iterator<Item = Machine> {
        let names = self.machines.iter().filter(|name| **name != here.name);
        names.map(|name| Machine::over_ssh(name))
    }

    pub fn load() -> Result<Self> {
        let path = path()?;
        let text = match std::fs::read_to_string(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            text => text.with_context(|| path.display().to_string())?,
        };
        let config: Self = toml::from_str(&text).with_context(|| path.display().to_string())?;
        let mut heard = config.messages_from.iter();
        if let Some(name) = heard.find(|name| !config.machines.contains(name)) {
            bail!(
                "{}: messages_from has {name}, machines does not",
                path.display()
            );
        }
        Ok(config)
    }
}

fn path() -> Result<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|config| config.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".config")))
        .context("no home directory")?;
    Ok(config.join("smelt-mux/config.toml"))
}
