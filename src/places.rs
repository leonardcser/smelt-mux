//! The directories of a machine that the finder offers.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::config::Find;

/// More than anyone looks through, so a huge tree does not take for ever.
const MOST: usize = 20_000;

/// Prints the directories under the roots, one a line. Skips what Git ignores.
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
    use std::io::Write;
    std::io::stdout().write_all(printed.as_bytes())?;
    Ok(())
}

/// `path` with the home directory for a `~` at its start.
pub fn expand(path: &str, home: &Path) -> PathBuf {
    match Path::new(path).strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.into(),
    }
}
