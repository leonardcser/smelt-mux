//! Brings smelt and smelt-mux up to date. Every machine downloads for itself.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use smelt_upgrade::{Program, main_build};
use tokio::process::Command;
use tokio::task::JoinSet;
use tokio::time::sleep;

use crate::config::Config;
use crate::installed;
use crate::machine::{Machine, retry_after};
use crate::report::BUILD;
use crate::terminal::cache_dir;

const NAME: &str = "smelt-mux";
const WEB: &str = "https://github.com/leonardcser/smelt-mux";
const REPO: &str = "https://github.com/leonardcser/smelt-mux.git";
/// The whole commit that this program was built from. Empty without Git.
const COMMIT: &str = env!("SMELT_MUX_COMMIT");
const TARGET: &str = env!("SMELT_MUX_TARGET");
/// GitHub built it for others to install, so it may replace itself.
const IS_PUBLISHED: bool = matches!(env!("SMELT_MUX_PUBLISHED").as_bytes(), b"1");

/// How often the app looks for a new version.
const LOOK: Duration = Duration::from_secs(60 * 60);
/// How long after it could not, such as while the machine was offline.
const RETRY: Duration = Duration::from_secs(5 * 60);

/// Updates this machine and all others, and prints how each went.
pub async fn everywhere(config: &Config) -> Result<()> {
    let here = Machine::here();
    let others: Vec<_> = config.others(&here).collect();
    let mut updates = JoinSet::new();
    for machine in std::iter::once(here).chain(others) {
        updates.spawn(async move {
            let done = machine.ask(&["update", "--here"]).await;
            (machine.name, done)
        });
    }
    let mut failed = false;
    while let Some(update) = updates.join_next().await {
        let (name, done) = update?;
        failed |= done.is_err();
        let text = done.unwrap_or_else(|error| error);
        for line in text.trim().lines() {
            println!("{name}: {line}");
        }
    }
    if failed {
        bail!("not every machine is up to date");
    }
    Ok(())
}

/// Updates this machine. By itself (`auto`), it does only what the settings of
/// smelt allow, and leaves a smelt-mux alone that someone built here.
pub async fn here(auto: bool) -> Result<()> {
    let smelt = smelt(auto).await;
    let own = own(auto).await;
    let mut errors = Vec::new();
    for (name, done) in [("smelt", smelt), (NAME, own)] {
        match done {
            Ok(text) => println!("{name} {text}"),
            Err(error) => errors.push(format!("{name}: {error:#}")),
        }
    }
    if !errors.is_empty() {
        // On one line, for the smelt-mux that shows it.
        bail!("{}", errors.join("; "));
    }
    Ok(())
}

/// What `smelt upgrade` tells. While another process installs, it is only
/// `current`.
#[derive(Deserialize)]
struct Report {
    current: String,
    latest: Option<String>,
    #[serde(default)]
    update: bool,
    installed: Option<String>,
}

async fn smelt(auto: bool) -> Result<String> {
    let mut command = Command::new("smelt");
    command.args(["upgrade", "--json"]);
    if auto {
        command.args(["--policy", "auto"]);
    }
    let output = command.stdin(Stdio::null()).output().await?;
    if !output.status.success() {
        let printed = String::from_utf8_lossy(&output.stderr);
        let error = printed.trim().lines().last().unwrap_or("it failed");
        bail!("{}", error.trim_start_matches("error: "));
    }
    let report: Report = serde_json::from_slice(&output.stdout)?;
    Ok(match (report.installed, report.latest) {
        (Some(version), _) => format!("updated to {version}"),
        (None, Some(latest)) if report.update => {
            format!("{}, {latest} is available", report.current)
        }
        (None, Some(_)) => format!("{} is up to date", report.current),
        (None, None) => format!("{}, an update runs already", report.current),
    })
}

async fn own(auto: bool) -> Result<String> {
    let text = |error: String| anyhow!(error);
    let commit = main_build::newest(WEB, NAME, TARGET).await.map_err(text)?;
    let is_newer = main_build::is_newer(&cache()?, REPO, COMMIT, &commit).await;
    if !is_newer.map_err(text)? {
        return Ok(format!("{BUILD} is up to date"));
    }
    if auto && !IS_PUBLISHED {
        return Ok(format!("{BUILD}, {} is available", &commit[..BUILD.len()]));
    }
    let program = Program {
        name: NAME,
        exe: installed::path().map_err(text)?.to_owned(),
    };
    let Some(lock) = program.try_lock().map_err(text)? else {
        return Ok(format!("{BUILD}, an update runs already"));
    };
    program.remove_stale_staging();
    let archive = main_build::archive(WEB, NAME, TARGET, &commit);
    let version = program.install(&lock, &archive, &mut |_| {}).await;
    Ok(format!("updated to {}", version.map_err(text)?))
}

fn cache() -> Result<PathBuf> {
    Ok(cache_dir()?.join("update"))
}

/// Keeps `machine` up to date for ever. Why it cannot shows in the list, as
/// that machine then has another version than the others.
pub async fn keep(machine: Machine) {
    loop {
        let done = machine.ask(&["update", "--here", "--auto"]).await;
        sleep(match done {
            Ok(_) => LOOK,
            Err(error) => retry_after(&error, RETRY),
        })
        .await;
    }
}
