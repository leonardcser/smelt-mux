//! What the user does in a directory.

use std::path::Path;

use smelt_control::Program;
use smelt_pty::Terminal;

use super::keys::Job;
use super::overlay::{Overlay, Popup};
use super::space::Key;
use super::start::Spot;
use super::{App, Msg};
use crate::config::Checkout;
use crate::places;
use crate::source::Kind;

impl App {
    /// The machine and directory of what is selected or in front.
    pub fn directory(&self) -> Option<(String, String)> {
        if self.finder.is_some() {
            return self.found_directory();
        }
        let key = self.target().or_else(|| {
            let window = self.space()?.window()?;
            Some(window.focus.clone())
        });
        if let Some(key) = key {
            let cwd = self.cwd(&key)?.to_owned();
            return Some((key.machine, cwd));
        }
        let here = &self.stations[0].machine;
        let cwd = std::env::current_dir().ok()?;
        Some((here.name.clone(), cwd.display().to_string()))
    }

    /// Opens a directory, or `machine:dir`, as the machine `from` calls it.
    pub fn open_place(&mut self, from: usize, place: &str) {
        let (at, path) = self.locate(from, place);
        match path.starts_with(['~', '/']) {
            true => self.open_directory(at, path.to_owned()),
            false => self.message = Some(format!("cannot open {place}")),
        }
    }

    /// The machine that `place` names, or else `from`, and the path there.
    pub fn locate<'a>(&self, from: usize, place: &'a str) -> (usize, &'a str) {
        let named = place.split_once(':').and_then(|(name, path)| {
            let mut stations = self.stations.iter();
            Some((stations.position(|at| at.machine.name == name)?, path))
        });
        named.unwrap_or((from, place))
    }

    /// Shows what an open project has in a directory, or a new terminal there.
    pub fn open_directory(&mut self, at: usize, path: String) {
        self.message = None;
        let station = &self.stations[at];
        let name = station.machine.name.clone();
        if station.home.is_empty() {
            self.message = Some(format!("waiting for {name}"));
            self.awaited = Some((at, path));
            return;
        }
        let path = places::expand(&path, station.home.as_ref());
        match self.pane_in(&name, &path, |_| true) {
            Some(key) => self.open(&key),
            None => {
                let path = path.display().to_string();
                let there = (path, Checkout::Selected);
                self.start(Kind::Terminal, &name, there, Spot::Own);
            }
        }
    }

    /// Does something in the checkout of what is selected, or the main one.
    pub fn work(&mut self, job: Job, checkout: Checkout) {
        let Some((machine, cwd)) = self.directory() else {
            return;
        };
        let mut stations = self.stations.iter();
        let Some(at) = stations.position(|at| at.machine.name == machine) else {
            self.message = Some(format!("{machine} is not in the config"));
            return;
        };
        if job == Job::NewAgent {
            self.start(Kind::Agent, &machine, (cwd, checkout), Spot::Own);
            return;
        }
        if checkout == Checkout::Selected {
            self.work_in(at, job, cwd);
            return;
        }
        let (machine, tell) = (self.stations[at].machine.clone(), self.tell.clone());
        tokio::spawn(async move {
            let main = places::main_checkout_of(&machine, &cwd).await;
            let _ = tell.send(Msg::Main(at, job, main));
        });
    }

    /// Does something in a directory of a machine.
    pub fn work_in(&mut self, at: usize, job: Job, path: String) {
        let machine = self.stations[at].machine.name.clone();
        match job {
            Job::NewAgent => {
                let there = (path, Checkout::Selected);
                self.start(Kind::Agent, &machine, there, Spot::Own);
            }
            Job::Terminal => {
                // One that shows an agent is not free.
                let is_terminal = |key: &Key| !self.is_agent(self.subject(key));
                match self.pane_in(&machine, path.as_ref(), is_terminal) {
                    Some(key) => self.open(&key),
                    None => {
                        let there = (path, Checkout::Selected);
                        self.start(Kind::Terminal, &machine, there, Spot::Own);
                    }
                }
            }
            Job::CopyPath => self.copy_path(path),
            Job::Act(action) => self.act(action, at, path),
        }
    }

    pub fn copy_path(&mut self, path: String) {
        self.message = Some(format!("copied {path}"));
        self.copied.push(path);
    }

    /// What an open project has in a directory, the one used last first.
    fn pane_in(&self, machine: &str, path: &Path, is: impl Fn(&Key) -> bool) -> Option<Key> {
        let spaces = self.saved.spaces.iter().rev();
        let mut panes = spaces.flat_map(|space| {
            let focus = space.window().map(|window| &window.focus);
            focus.into_iter().chain(space.panes().map(|pane| &pane.key))
        });
        let is_there = |key: &&Key| {
            let cwd = self.cwd(key).map(Path::new);
            key.machine == machine && cwd == Some(path) && is(key)
        };
        panes.find(is_there).cloned()
    }

    /// Runs a command of the config in a directory of a machine.
    fn act(&mut self, action: usize, at: usize, cwd: String) {
        let action = &self.keys.actions[action];
        let title = match &*action.description {
            "" => action.cmd.clone(),
            about => about.to_owned(),
        };
        let program = self.stations[at].machine.program(Program {
            argv: ["sh", "-c", &action.cmd].map(str::to_owned).to_vec(),
            cwd: Some(cwd),
            ..Program::default()
        });
        let program = match program {
            Ok(program) => program,
            Err(error) => {
                self.message = Some(error);
                return;
            }
        };
        let mut argv = program.argv.into_iter();
        let command = smelt_pty::Command {
            program: argv.next().unwrap_or_default(),
            args: argv.collect(),
            cwd: program.cwd.map(Into::into),
            env: program.env,
        };
        let terminal = Terminal::spawn(command, self.events());
        self.overlay = Some(Overlay::Popup(Popup { terminal, title }));
    }
}
