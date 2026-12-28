//! One private socket per process for short local requests.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use serde::de::DeserializeOwned;
use tokio::io::AsyncReadExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::timeout;

/// Longer than any path.
const LONGEST: u64 = 16 * 1024;

pub async fn connect(directory: PathBuf) -> Result<Vec<UnixStream>> {
    let mut streams = Vec::new();
    if !directory.try_exists()? {
        return Ok(streams);
    }
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        match UnixStream::connect(&path).await {
            Ok(stream) => streams.push(stream),
            Err(error) => match error.kind() {
                ErrorKind::NotFound => continue,
                ErrorKind::ConnectionRefused => drop(fs::remove_file(path)),
                _ => return Err(error.into()),
            },
        }
    }
    Ok(streams)
}

pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
}

impl Listener {
    pub fn bind(directory: PathBuf) -> Result<Self> {
        let path =
            crate::terminal::private(directory)?.join(format!("{}.sock", std::process::id()));
        // Left by a process that had the same ID.
        let _ = fs::remove_file(&path);
        let socket = UnixListener::bind(&path)?;
        Ok(Self { socket, path })
    }

    pub async fn next<T: DeserializeOwned>(&self) -> Result<(T, UnixStream)> {
        loop {
            let (mut stream, _) = self.socket.accept().await?;
            let mut bytes = Vec::new();
            let mut input = (&mut stream).take(LONGEST + 1);
            if let Ok(Ok(n)) = timeout(Duration::from_secs(1), input.read_to_end(&mut bytes)).await
                && n <= LONGEST as usize
                && let Ok(request) = serde_json::from_slice(&bytes)
            {
                return Ok((request, stream));
            }
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
