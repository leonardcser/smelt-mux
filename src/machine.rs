//! A machine that agents and terminals run on.

use std::process::Stdio;

use smelt_control::{Host, Program};
use tokio::process::Command;

/// Cheap to clone. Clones share the connection to it.
#[derive(Clone)]
pub struct Machine {
    pub name: String,
    /// The app runs on it.
    pub here: bool,
    pub host: Host,
}

impl Machine {
    pub fn here() -> Self {
        let name = sysinfo::System::host_name().unwrap_or_else(|_| "here".into());
        Self {
            name: name.split('.').next().unwrap_or(&name).to_owned(),
            here: true,
            // The installed smelt starts sessions and knows the saved ones.
            host: Host::through("here", || {
                let mut command = Command::new("smelt");
                command.args(["control", "--stdio"]);
                command
            }),
        }
    }

    /// The machine that `ssh` calls `name`. `a/b` is what `a` calls `b`.
    pub fn over_ssh(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            here: false,
            host: Host::here().host(name),
        }
    }

    /// How smelt on this machine names the session `id` of that one.
    pub fn address(&self, id: &str) -> String {
        if self.here {
            id.to_owned()
        } else {
            self.host.address(id)
        }
    }

    /// The program to run on a terminal here for `program` to run there.
    pub fn program(&self, program: Program) -> Result<Program, String> {
        if self.here {
            return Ok(program);
        }
        let program = self.host.program(program);
        program.map_err(|error| error.to_string())
    }

    /// The command that runs smelt-mux there, with pipes.
    pub fn command(&self, args: &[&str]) -> Result<Command, String> {
        if self.here {
            let exe = std::env::current_exe().map_err(|error| error.to_string())?;
            let mut command = Command::new(exe);
            command.args(args);
            return Ok(command);
        }
        let words = ["smelt-mux"].iter().chain(args);
        let program = Program {
            argv: words.map(|word| (*word).to_owned()).collect(),
            ..Program::default()
        };
        let command = self.host.command(program);
        command.map_err(|error| error.to_string())
    }

    /// What smelt-mux there prints for `args`.
    pub async fn ask(&self, args: &[&str]) -> Result<String, String> {
        let mut command = self.command(args)?;
        // An `ssh` that has the terminal takes the keys typed meanwhile.
        let output = command.stdin(Stdio::null()).output().await;
        let output = output.map_err(|error| error.to_string())?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        // A login shell may print something first.
        let printed = String::from_utf8_lossy(&output.stderr);
        Err(match printed.trim().lines().last() {
            Some(error) => error.trim_start_matches("Error: ").to_owned(),
            None => format!("smelt-mux failed: {}", output.status),
        })
    }
}
