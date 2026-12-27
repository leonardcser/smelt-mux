//! Brings smelt and smelt-mux up to date. Every machine downloads for itself.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Error, Result, bail};
use serde::Deserialize;
use smelt_upgrade::{Program, main_build};
use tokio::process::Command;
use tokio::task::JoinSet;
use tokio::time::sleep;

use crate::config::Config;
use crate::installed;
use crate::machine::{Machine, OFFLINE, retry_after};
use crate::report::BUILD;
use crate::terminal::cache_dir;

const NAME: &str = "smelt-mux";
const WEB: &str = "https://github.com/leonardcser/smelt-mux";
const TARGET: &str = env!("SMELT_MUX_TARGET");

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
    let own = match Own::installed() {
        Ok(own) => own.update(auto).await.map_err(Error::msg),
        Err(error) => Err(Error::msg(error)),
    };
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

/// An installed smelt-mux and where newer ones come from.
struct Own {
    exe: PathBuf,
    /// The whole commit that it was built from. Empty without Git.
    commit: String,
    /// GitHub built it for others to install, so it may replace itself.
    is_published: bool,
    /// The page of its repository, and what Git calls that.
    web: String,
    repo: String,
    cache: PathBuf,
}

impl Own {
    fn installed() -> Result<Self, String> {
        let cache = cache_dir().map_err(|error| error.to_string())?;
        Ok(Self {
            exe: installed::path()?.to_owned(),
            commit: env!("SMELT_MUX_COMMIT").into(),
            is_published: env!("SMELT_MUX_PUBLISHED") == "1",
            web: WEB.into(),
            repo: format!("{WEB}.git"),
            cache: cache.join("update"),
        })
    }

    async fn update(self, auto: bool) -> Result<String, String> {
        let commit = main_build::newest(&self.web, NAME, TARGET).await?;
        if !main_build::is_newer(&self.cache, &self.repo, &self.commit, &commit).await? {
            return Ok(format!("{BUILD} is up to date"));
        }
        let archive = main_build::archive(&self.web, NAME, TARGET, &commit);
        let program = Program {
            name: NAME,
            exe: self.exe,
        };
        if auto && (!self.is_published || program.has_failed(&archive)) {
            return Ok(format!("{BUILD}, {} is available", &commit[..9]));
        }
        let Some(lock) = program.try_lock()? else {
            return Ok(format!("{BUILD}, an update runs already"));
        };
        program.remove_stale_staging();
        let version = program.install(&lock, &archive, &mut |_| {}).await?;
        Ok(format!("updated to {version}"))
    }
}

/// Keeps `machine` up to date for ever. Tells why it cannot.
pub async fn keep(machine: Machine, tell: impl Fn(String)) {
    let mut told = None;
    loop {
        let done = machine.ask(&["update", "--here", "--auto"]).await;
        let mut pause = LOOK;
        if let Err(error) = done {
            pause = retry_after(&error, RETRY);
            if error != OFFLINE && told.as_ref() != Some(&error) {
                tell(format!("{} cannot update: {error}", machine.name));
                told = Some(error);
            }
        }
        sleep(pause).await;
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn run(directory: &Path, script: &str) -> String {
        let mut command = Command::new("sh");
        for role in ["AUTHOR", "COMMITTER"] {
            command.env(format!("GIT_{role}_NAME"), "test");
            command.env(format!("GIT_{role}_EMAIL"), "test@example.org");
        }
        let output = command
            .args(["-ec", script])
            .current_dir(directory)
            .output();
        let output = output.unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// Serves a build of `commit` that says it is `says`.
    async fn publish(server: &MockServer, commit: &str, says: &str) {
        let directory = tempfile::tempdir().unwrap();
        let file = format!("{NAME}-{TARGET}-{commit}.tar.gz");
        let script = format!(
            "printf '#!/bin/sh\necho {NAME} {says}\n' > {NAME}; chmod +x {NAME}
             tar -czf {file} {NAME}
             if command -v sha256sum >/dev/null; then sha256sum {file}; else shasum -a 256 {file}; fi > SHA256SUMS"
        );
        run(directory.path(), &script);
        server.reset().await;
        for name in ["SHA256SUMS", &file] {
            let data = fs::read(directory.path().join(name)).unwrap();
            Mock::given(path(format!("/releases/download/unstable/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(data))
                .mount(server)
                .await;
        }
    }

    #[tokio::test]
    async fn only_a_published_build_replaces_itself_and_a_broken_one_is_tried_once() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        let commits = run(
            directory,
            "git init -qb main
             git -c commit.gpgsign=false commit -q --allow-empty -m old
             git -c commit.gpgsign=false commit -q --allow-empty -m new
             git rev-parse HEAD~ HEAD",
        );
        let (old, new) = commits.split_once('\n').unwrap();
        let server = MockServer::start().await;
        let exe = directory.join(NAME);
        fs::write(&exe, "old").unwrap();
        let update = |commit: &str, is_published, auto| {
            let own = Own {
                exe: exe.clone(),
                commit: commit.into(),
                is_published,
                web: server.uri(),
                repo: directory.display().to_string(),
                cache: directory.join("cache"),
            };
            own.update(auto)
        };
        let available = Ok(format!("{BUILD}, {} is available", &new[..9]));

        publish(&server, new, "another").await;
        assert_eq!(update(old, false, true).await, available);
        let error = update(old, true, true).await.unwrap_err();
        assert!(error.contains("self-check"), "{error}");
        assert_eq!(update(old, true, true).await, available);
        assert_eq!(fs::read_to_string(&exe).unwrap(), "old");

        publish(&server, new, &new[..9]).await;
        let updated = update(old, true, false).await;
        assert_eq!(updated, Ok(format!("updated to {}", &new[..9])));
        assert!(fs::read_to_string(&exe).unwrap().contains(&new[..9]));
        let done = update(new, true, true).await;
        assert_eq!(done, Ok(format!("{BUILD} is up to date")));
    }
}
