//! Shows a directory in the app from a shell, on any machine that the app
//! watches. Each `smelt-mux watch` listens for that and passes it on.

use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::app::{self, End};
use crate::places;
use crate::terminal::{private, state_dir};

/// Longer than any path.
const LONGEST: u64 = 16 * 1024;

fn directory() -> Result<PathBuf> {
    private(state_dir()?.join("watchers"))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Open(String),
    Focus(String),
}

/// Shows `place` in the apps that watch this machine, or in a new one here.
pub async fn open(place: &str) -> Result<End> {
    let place = resolve(place)?;
    if notify(Request::Open(place.clone())).await? {
        return Ok(End::Done(0));
    }
    if !std::io::stdout().is_terminal() {
        bail!("no smelt-mux shows this machine");
    }
    app::run(Some(place), None).await
}

pub async fn focus(id: String) -> Result<()> {
    if !notify(Request::Focus(id)).await? {
        bail!("no smelt-mux shows this machine");
    }
    Ok(())
}

async fn notify(request: Request) -> Result<bool> {
    let bytes = serde_json::to_vec(&request)?;
    let mut heard = false;
    for entry in fs::read_dir(directory()?)? {
        let path = entry?.path();
        match UnixStream::connect(&path).await {
            Ok(mut watcher) => heard |= watcher.write_all(&bytes).await.is_ok(),
            // Its process is gone.
            Err(_) => drop(fs::remove_file(path)),
        }
    }
    Ok(heard)
}

/// The full path of a directory here. `machine:dir` stays, as only the app
/// knows the machine.
fn resolve(place: &str) -> Result<String> {
    let machine = place.split_once(':').map(|(machine, _)| machine);
    let elsewhere = machine.is_some_and(|name| !name.is_empty() && !name.contains('/'));
    if elsewhere && !Path::new(place).exists() {
        return Ok(place.to_owned());
    }
    let directory = places::directory(Path::new(place))?;
    Ok(directory.display().to_string())
}

/// Hears what `open` wants from the app that watches.
pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
}

impl Listener {
    pub fn new() -> Result<Self> {
        let path = directory()?.join(format!("{}.sock", std::process::id()));
        // Left by a process that had the same ID.
        let _ = fs::remove_file(&path);
        let socket = UnixListener::bind(&path)?;
        Ok(Self { socket, path })
    }

    pub async fn next(&self) -> Result<Request> {
        loop {
            let (stream, _) = self.socket.accept().await?;
            let mut bytes = Vec::new();
            if stream.take(LONGEST).read_to_end(&mut bytes).await.is_ok()
                && let Ok(request) = serde_json::from_slice(&bytes)
            {
                return Ok(request);
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
