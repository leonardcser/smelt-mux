//! Files dropped on a program. A terminal pastes the path of each, which means
//! nothing to a program on another machine. So smelt-mux copies them there, with
//! the smelt-mux of that machine, and pastes their paths there instead.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::machine::Machine;
use crate::terminal::private;

/// How long a machine keeps them.
const KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The files that a pasted text is made up of.
pub struct Files {
    /// Each with whether it has to be sent.
    paths: Vec<(String, bool)>,
    /// What follows the last one.
    end: &'static str,
}

impl Files {
    /// Nothing if some of `text` is no absolute path of a file here.
    pub fn named(text: &str) -> Option<Self> {
        let paths = shlex::split(text)?;
        let is_file = |path: &String| path.starts_with('/') && Path::new(path).is_file();
        let all = !paths.is_empty() && paths.iter().all(is_file);
        all.then(|| Self {
            paths: paths.into_iter().map(|path| (path, true)).collect(),
            end: if text.ends_with(' ') { " " } else { "" },
        })
    }

    /// Sends no images, whose paths stay as they are.
    pub fn keep_images(&mut self) {
        let is_image = |path: &str| {
            let kind = Path::new(path).extension().unwrap_or_default();
            let kind = kind.to_string_lossy().to_lowercase();
            ["png", "jpg", "jpeg", "gif", "webp"].contains(&&*kind)
        };
        for (path, sent) in &mut self.paths {
            *sent &= !is_image(path);
        }
    }

    fn sent(&self) -> impl Iterator<Item = &str> {
        let sent = self.paths.iter().filter(|(_, sent)| *sent);
        sent.map(|(path, _)| &**path)
    }

    /// Names what there is to send, if anything.
    pub fn about(&self) -> Option<String> {
        let first = file_name(self.sent().next()?);
        Some(match self.sent().count() {
            1 => first.to_owned(),
            count => format!("{count} files"),
        })
    }

    /// Copies them to `machine`, and returns what to paste there.
    pub async fn send(self, machine: &Machine) -> Result<String, String> {
        let (mut files, mut args) = (Vec::new(), vec!["receive".to_owned()]);
        for path in self.sent() {
            let failed = |error| format!("{}: {error}", file_name(path));
            let file = tokio::fs::File::open(path).await.map_err(failed)?;
            let size = file.metadata().await.map_err(failed)?.len();
            args.push(format!("{size}:{}", file_name(path)));
            files.push(file.take(size));
        }
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        let mut command = machine.command(&args)?;
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let mut child = child.map_err(|error| error.to_string())?;
        let mut input = child.stdin.take().expect("piped");
        let copy = async move {
            for mut file in files {
                // If the other side is gone, it says below why.
                if tokio::io::copy(&mut file, &mut input).await.is_err() {
                    break;
                }
            }
            let _ = input.shutdown().await;
        };
        let ((), output) = tokio::join!(copy, child.wait_with_output());
        let output = output.map_err(|error| error.to_string())?;
        // A login shell may print something first.
        let printed = String::from_utf8_lossy(&output.stdout);
        let received = printed.lines().last().unwrap_or_default();
        let Ok(received) = serde_json::from_str::<Vec<String>>(received) else {
            let errors = String::from_utf8_lossy(&output.stderr);
            let reason = errors.trim().lines().last().unwrap_or("no answer");
            return Err(reason.trim_start_matches("Error: ").to_owned());
        };
        let mut received = received.into_iter();
        let paths = self.paths.into_iter().map(|(path, sent)| {
            let there = sent.then(|| received.next()).flatten();
            escape(&there.unwrap_or(path))
        });
        Ok(paths.collect::<Vec<_>>().join(" ") + self.end)
    }
}

/// Writes the files that standard input holds one after the other, and prints
/// their paths. Each of `files` is a size and a name, as `12:notes.md`.
pub fn receive(files: &[String]) -> Result<()> {
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
    let cache = cache.filter(|cache| cache.is_absolute());
    let cache = cache.or_else(|| Some(std::env::home_dir()?.join(".cache")));
    let drops = private(cache.context("no home directory")?.join("smelt-mux/drops"))?;
    remove_old(&drops)?;
    let now = std::time::UNIX_EPOCH.elapsed()?;
    let drop = private(drops.join(format!("{:x}", now.as_nanos())))?;
    let written = write(files, &drop, std::io::stdin().lock());
    if written.is_err() {
        let _ = fs::remove_dir_all(&drop);
    }
    println!("{}", serde_json::to_string(&written?)?);
    Ok(())
}

fn write(files: &[String], drop: &Path, mut input: impl Read) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for (at, file) in files.iter().enumerate() {
        let (size, name) = file.split_once(':').context("no size")?;
        let size = size.parse()?;
        ensure!(name == file_name(name) && name != "..", "{name}: no name");
        let mut path = drop.join(name);
        if path.exists() {
            path = private(drop.join(format!("{at}")))?.join(name);
        }
        let mut file = File::create_new(&path)?;
        let copied = std::io::copy(&mut (&mut input).take(size), &mut file)?;
        ensure!(copied == size, "{name} did not arrive whole");
        file.flush()?;
        paths.push(path);
    }
    Ok(paths)
}

fn remove_old(drops: &Path) -> Result<()> {
    for drop in fs::read_dir(drops)? {
        let drop = drop?;
        let age = drop.metadata()?.modified()?.elapsed();
        if age.is_ok_and(|age| age > KEPT) {
            let _ = fs::remove_dir_all(drop.path());
        }
    }
    Ok(())
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `path` as a terminal pastes it, with a backslash before what a shell reads.
fn escape(path: &str) -> String {
    let is_read = |c: char| c.is_whitespace() || "\\()[]{}<>\"'`!#$&;|*?~".contains(c);
    let escaped = path.chars().flat_map(|c| {
        let slash = is_read(c).then_some('\\');
        slash.into_iter().chain([c])
    });
    escaped.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_paste_of_files_is_sent_and_a_preview_reads_images_itself() {
        let here = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = here.path().join(name);
            fs::write(&path, name).unwrap();
            escape(path.to_str().unwrap())
        };
        let (image, notes) = (file("it's (1).PNG"), file("todo.md"));
        for text in ["", "/no/such/file", "/etc", "'"] {
            assert!(Files::named(text).is_none(), "{text}");
        }
        assert!(Files::named(&format!("see {notes}")).is_none());

        let mut files = Files::named(&format!("{image} {notes} ")).unwrap();
        assert_eq!(files.about().as_deref(), Some("2 files"));
        files.keep_images();
        assert_eq!(files.about().as_deref(), Some("todo.md"));
        assert!(!files.paths[0].1 && files.paths[1].1);
        assert_eq!(files.end, " ");
    }

    #[test]
    fn files_arrive_whole_or_not_at_all() {
        let drop = tempfile::tempdir().unwrap();
        let names = ["3:a b.png", "0:empty", "2:a b.png"].map(str::to_owned);
        let paths = write(&names, drop.path(), &b"onetw"[..]).unwrap();
        let texts = paths.iter().map(|path| fs::read_to_string(path).unwrap());
        assert_eq!(texts.collect::<Vec<_>>(), ["one", "", "tw"]);
        assert!(paths.iter().all(|path| path.starts_with(drop.path())));

        let other = tempfile::tempdir().unwrap();
        for wrong in ["3:../up", "9:cut"] {
            assert!(write(&[wrong.to_owned()], other.path(), &b"one"[..]).is_err());
        }
    }
}
