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
    /// Machines allowed to list and read this machine's terminals while connected.
    pub read_terminals_from: Vec<String>,
    /// The app updates smelt and smelt-mux on every machine.
    pub auto_update: bool,
    /// The key that starts the ones for windows and splits.
    pub prefix: Option<String>,
    /// Keys that work in front of every program, and what they do.
    pub keys: BTreeMap<String, Bound>,
    /// The same for the list.
    pub list: BTreeMap<String, Bound>,
    /// Commands to run in the directory of what is selected, by key.
    pub actions: BTreeMap<String, Action>,
    pub find: Find,
}

/// What a key does.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "toml::Value")]
pub enum Bound {
    /// The command of this name.
    Command(String),
    /// Nothing, not even what it does by default.
    Nothing,
}

impl TryFrom<toml::Value> for Bound {
    type Error = &'static str;

    fn try_from(value: toml::Value) -> Result<Self, Self::Error> {
        match value {
            toml::Value::String(name) => Ok(Self::Command(name)),
            toml::Value::Boolean(false) => Ok(Self::Nothing),
            _ => Err("a key takes the name of a command, or false for none"),
        }
    }
}

/// Which directory of a repository to work in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Checkout {
    #[default]
    Selected,
    /// Of the repository that a linked worktree belongs to.
    Main,
}

/// A command that a key opens over everything else.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub cmd: String,
    #[serde(default)]
    pub description: String,
    /// Where it runs.
    #[serde(default)]
    pub checkout: Checkout,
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
            read_terminals_from: Vec::new(),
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
        for (setting, names) in [
            ("messages_from", &config.messages_from),
            ("read_terminals_from", &config.read_terminals_from),
        ] {
            if let Some(name) = names.iter().find(|name| !config.machines.contains(name)) {
                bail!(
                    "{}: {setting} has {name}, machines does not",
                    path.display()
                );
            }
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
