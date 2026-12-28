//! A machine that agents and terminals run on.

use std::process::Stdio;
use std::time::Duration;

use smelt_control::{Host, Program};
use tokio::io::AsyncReadExt;
use tokio::process::{ChildStderr, Command};

use crate::installed;

/// How long to wait before the next login where the last one was refused.
const REFUSED: Duration = Duration::from_secs(120);

/// Why nothing works on a machine that is off, asleep or out of reach.
pub const OFFLINE: &str = "offline";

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
            let mut command = Command::new(installed::path()?);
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
        let printed = String::from_utf8_lossy(&output.stderr);
        Err(last_words(&printed).unwrap_or_else(|| format!("smelt-mux failed: {}", output.status)))
    }
}

/// Why a program ended, from what it printed as errors.
pub fn last_words(printed: &str) -> Option<String> {
    // A login shell may print something first.
    let error = printed.trim().lines().last()?;
    Some(reason(error.trim_start_matches("Error: ")))
}

/// Why a program ended, as it says itself.
pub async fn last_line(errors: Option<ChildStderr>) -> String {
    let mut printed = String::new();
    if let Some(errors) = errors {
        let _ = errors.take(4096).read_to_string(&mut printed).await;
    }
    last_words(&printed).unwrap_or_else(|| "the connection ended".into())
}

/// What to say about `error`, which is [`OFFLINE`] if the machine did not
/// answer. One that did but let nobody in needs its user.
pub fn reason(error: impl ToString) -> String {
    let error = error.to_string();
    match error.lines().any(is_out_of_reach) {
        true => OFFLINE.into(),
        false => error,
    }
}

/// How long to wait after `error` before connecting again, which is usually
/// `usual`. An SSH server locks out who keeps failing to log in.
pub fn retry_after(error: &str, usual: Duration) -> Duration {
    let is_refused = [
        "Permission denied",
        "Host key verification failed",
        "Too many authentication failures",
        // What it says to who is locked out.
        "Connection closed by ",
        "Connection reset by ",
    ]
    .iter()
    .any(|part| error.contains(part));
    if is_refused {
        usual.max(REFUSED)
    } else {
        usual
    }
}

/// Whether `line` is how `ssh` or smelt says that a machine is out of reach.
fn is_out_of_reach(line: &str) -> bool {
    let line = line.trim_start_matches("ssh: ");
    [
        "connect to host ",
        "Could not resolve hostname ",
        "Connection timed out",
        "Timeout, server ",
        "client_loop: send disconnect",
    ]
    .iter()
    .any(|start| line.starts_with(start))
        || line.contains("Connection to ") && line.contains(" closed by remote host")
        || line.ends_with(" is not connected to this machine now")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_out_of_reach_is_offline_and_one_that_refuses_says_why() {
        for error in [
            "ssh: connect to host 192.0.2.1 port 22: Connection timed out",
            "ssh: Could not resolve hostname dev: nodename nor servname provided",
            "Timeout, server dev not responding.\r",
            "a warning\nConnection to dev closed by remote host.",
        ] {
            assert_eq!(reason(error), OFFLINE);
        }
        for error in [
            "Host key verification failed.",
            "me@dev: Permission denied (publickey).",
            "Connection closed by 192.0.2.1 port 22",
        ] {
            assert_eq!(reason(error), error);
            assert_eq!(retry_after(error, Duration::ZERO), REFUSED);
        }
        assert_eq!(retry_after(OFFLINE, Duration::ZERO), Duration::ZERO);
    }
}
