//! Shows a directory in the app from a shell, on any machine that the app
//! watches. Each `smelt-mux watch` listens for that and passes it on.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use crate::app::{self, End};
use crate::terminal::state_dir;
use crate::{listener, places};

fn directory() -> Result<PathBuf> {
    Ok(state_dir()?.join("watchers"))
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
    for mut watcher in listener::connect(directory()?).await? {
        heard |= watcher.write_all(&bytes).await.is_ok();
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
pub fn listen() -> Result<listener::Listener> {
    listener::Listener::bind(directory()?)
}
