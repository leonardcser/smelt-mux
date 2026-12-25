//! The directories of a machine that the finder offers.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tokio::task::JoinSet;

use crate::config::{Config, Find};
use crate::machine::Machine;

/// More than anyone looks through, so a huge tree does not take for ever.
const MOST: usize = 20_000;

/// Prints the directories under the roots of this machine, one a line. Skips
/// what Git ignores.
pub fn print(find: &Find) -> Result<()> {
    let home = std::env::home_dir().unwrap_or_default();
    let mut printed = String::new();
    let roots = find.roots.iter().map(|root| expand(root, &home));
    for root in roots.filter(|root| root.is_dir()) {
        let walk = ignore::WalkBuilder::new(&root)
            .max_depth(Some(find.depth))
            .hidden(!find.hidden)
            .filter_entry(|entry| {
                entry.file_type().is_some_and(|kind| kind.is_dir()) && entry.file_name() != ".git"
            })
            .build();
        for entry in walk.flatten().take(MOST) {
            let path = entry.path();
            match path.strip_prefix(&home) {
                Ok(rest) if rest.as_os_str().is_empty() => printed.push('~'),
                Ok(rest) => printed.push_str(&format!("~/{}", rest.display())),
                Err(_) => printed.push_str(&path.display().to_string()),
            }
            printed.push('\n');
        }
    }
    write(&printed)
}

/// Prints the ones of all machines, each as soon as it answers.
pub async fn print_all(config: &Config) -> Result<()> {
    print(&config.find)?;
    let mut answers = JoinSet::new();
    for machine in config.others(&Machine::here()) {
        let find = config.find.clone();
        answers.spawn(async move {
            let places = of(&machine, &find).await;
            (machine.name, places)
        });
    }
    while let Some(answer) = answers.join_next().await {
        match answer? {
            (name, Ok(places)) => {
                let lines = places.iter().map(|place| format!("{name}:{place}\n"));
                write(&lines.collect::<String>())?;
            }
            (name, Err(error)) => eprintln!("{name}: {error}"),
        }
    }
    Ok(())
}

/// Whoever reads may have what it wants already and be gone.
fn write(lines: &str) -> Result<()> {
    match std::io::stdout().write_all(lines.as_bytes()) {
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        written => Ok(written?),
    }
}

/// Asks a machine for its directories.
pub async fn of(machine: &Machine, find: &Find) -> Result<Vec<String>, String> {
    let mut args = vec!["places".to_owned(), format!("--depth={}", find.depth)];
    args.extend(find.roots.iter().map(|root| format!("--root={root}")));
    args.extend(find.hidden.then(|| "--hidden".to_owned()));
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let printed = machine.ask(&args).await?;
    // A login shell may print something first.
    let places = printed.lines().filter(|line| line.starts_with(['~', '/']));
    Ok(places.map(str::to_owned).collect())
}

/// The full path of a directory that exists.
pub fn directory(path: &Path) -> Result<PathBuf> {
    let home = std::env::home_dir().unwrap_or_default();
    let path = expand(&path.to_string_lossy(), &home);
    let directory = path
        .canonicalize()
        .with_context(|| format!("no such directory: {}", path.display()))?;
    if !directory.is_dir() {
        bail!("not a directory: {}", directory.display());
    }
    Ok(directory)
}

/// `path` with the home directory for a `~` at its start.
pub fn expand(path: &str, home: &Path) -> PathBuf {
    match Path::new(path).strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.into(),
    }
}
