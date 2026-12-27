//! This program on disk. An update replaces it while the old one runs.

use std::io::Error;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime};

/// How often to look for a new one, at most.
const LOOK: Duration = Duration::from_secs(1);

/// Linux names a file that was replaced otherwise, so the first one counts.
static PATH: LazyLock<Result<PathBuf, String>> =
    LazyLock::new(|| std::env::current_exe().map_err(|error| error.to_string()));

/// Where this program is installed.
pub fn path() -> Result<&'static Path, String> {
    PATH.as_deref().map_err(Clone::clone)
}

/// When `program` was installed. Nothing in the moment that it is replaced.
pub fn since(program: &Path) -> Option<SystemTime> {
    program.metadata().ok()?.modified().ok()
}

/// Tells when another version of this program is installed.
pub struct Installed {
    since: Option<SystemTime>,
    looked: Instant,
    is_new: bool,
}

impl Installed {
    /// To call when the program starts.
    pub fn now() -> Self {
        Self {
            since: path().ok().and_then(since),
            looked: Instant::now(),
            is_new: false,
        }
    }

    /// Whether another version is installed since.
    pub fn is_new(&mut self) -> bool {
        if !self.is_new && self.looked.elapsed() >= LOOK {
            self.looked = Instant::now();
            let now = path().ok().and_then(since);
            self.is_new = now.is_some() && now != self.since;
        }
        self.is_new
    }
}

/// Goes on as the version that is installed now. Returns only if it cannot.
pub fn restart(args: &[&str]) -> Error {
    match path() {
        Ok(program) => Command::new(program).args(args).exec(),
        Err(error) => Error::other(error),
    }
}
