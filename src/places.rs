//! The directories of a machine that the finder offers.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tokio::task::JoinSet;

use crate::config::{Config, Find};
use crate::machine::Machine;

/// How many directories a machine offers, so a huge tree does not take for ever.
pub const MOST: usize = 20_000;

/// Prints the directories under the roots of this machine, one a line.
pub fn print(find: &Find) -> Result<()> {
    let home = std::env::home_dir().unwrap_or_default();
    let mut printed = String::new();
    let places = search(find, &home, MOST);
    for path in &places {
        printed.push_str(&shorten(path, &home));
        printed.push('\n');
    }
    write(&printed)?;
    note_cut("this machine", places.len());
    Ok(())
}

/// At most `most` directories, without the ones that Git or a `.ignore` file
/// ignores. The ones near a root come first, so what is left out is deep.
fn search(find: &Find, home: &Path, most: usize) -> Vec<PathBuf> {
    let roots = find.roots.iter().map(|root| expand(root, home));
    let mut roots = roots.filter(|root| root.is_dir());
    let Some(first) = roots.next() else {
        return Vec::new();
    };
    let mut walk = ignore::WalkBuilder::new(first);
    for root in roots {
        walk.add(root);
    }
    walk.hidden(!find.hidden).filter_entry(|entry| {
        entry.file_type().is_some_and(|kind| kind.is_dir()) && entry.file_name() != ".git"
    });
    let mut places = Vec::new();
    for depth in 0..=find.depth {
        let level = walk.max_depth(Some(depth)).build();
        let level = level.flatten().filter(|entry| entry.depth() == depth);
        let room = most - places.len();
        let before = places.len();
        places.extend(level.take(room).map(ignore::DirEntry::into_path));
        if places.len() == before {
            break;
        }
    }
    places
}

/// Tells when a machine has more directories than it offers.
fn note_cut(machine: &str, count: usize) {
    if count >= MOST {
        eprintln!("{machine}: only {MOST} directories, name big ones in a .ignore file");
    }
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
                note_cut(&name, places.len());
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

/// Asks a machine for the main checkout of a directory there.
pub async fn main_checkout_of(machine: &Machine, path: &str) -> Result<String, String> {
    let printed = machine.ask(&["main-checkout", path]).await?;
    // A login shell may print something first.
    let path = printed.lines().rfind(|line| line.starts_with('/'));
    let path = path.ok_or("smelt-mux there prints no directory")?;
    Ok(path.to_owned())
}

/// The main checkout of the repository that `path` is in, or `path` itself.
pub fn main_checkout(path: &Path) -> Result<PathBuf> {
    let path = directory(path)?;
    let mut placer = smelt_worktree::Placer::new(&path, None);
    Ok(placer.lookup(&path).0.project.clone())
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

/// `path` with a `~` for the home directory at its start.
pub fn shorten(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(_) if home.as_os_str().is_empty() => path.display().to_string(),
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_huge_directory_leaves_room_for_the_ones_beside_it() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        for at in 0..20 {
            std::fs::create_dir_all(home.join(format!("dev/huge/{at}/deep"))).unwrap();
        }
        std::fs::create_dir_all(home.join("dev/small/one")).unwrap();
        std::fs::create_dir_all(home.join("notes")).unwrap();
        let find = Find {
            roots: vec!["~/dev".into(), "~/gone".into(), "~/notes".into()],
            depth: 4,
            hidden: false,
        };
        let show = |most| -> Vec<String> {
            let places = search(&find, home, most).into_iter();
            let mut places: Vec<_> = places
                .map(|path| path.strip_prefix(home).unwrap().display().to_string())
                .collect();
            places.sort();
            places
        };
        assert_eq!(show(4), ["dev", "dev/huge", "dev/small", "notes"]);
        assert_eq!(show(100).len(), 4 + 20 + 1 + 20);
        std::fs::write(home.join("dev/.ignore"), "huge\n").unwrap();
        let small = ["dev", "dev/small", "dev/small/one", "notes"];
        assert_eq!(show(100), small);
    }
}
