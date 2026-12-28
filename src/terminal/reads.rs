//! Terminal inspection. Only the CLI routes requests. A machine answering a
//! shared request always reads its own terminals.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Error, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use smelt_control::GuestName;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::time::timeout;

use crate::listener;
use crate::machine::{Machine, last_line};

const WAIT: Duration = Duration::from_secs(15);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Read {
    List,
    Text {
        id: String,
        screen: bool,
        ansi: bool,
    },
}

impl Read {
    async fn local(&self) -> Result<String> {
        match self {
            Self::List => Ok(serde_json::to_string_pretty(&super::list()?)?),
            Self::Text { id, screen, ansi } => super::text(id, *screen, *ansi).await,
        }
    }

    pub async fn run(self, host: Option<&str>) -> Result<String> {
        let Some(host) = host else {
            return self.local().await;
        };
        if let Some(name) = host.strip_prefix('@') {
            let name = name.parse::<GuestName>().map_err(Error::msg)?;
            return timeout(WAIT, self.shared(&name))
                .await
                .context("terminal read timed out")?;
        }
        ensure!(!host.is_empty(), "missing machine name");
        let mut args = vec!["terminal"];
        match &self {
            Self::List => args.push("list"),
            Self::Text { id, screen, ansi } => {
                ensure!(super::valid_id(id), "invalid terminal ID");
                args.extend(["text", id]);
                if *screen {
                    args.push("--screen");
                }
                if *ansi {
                    args.push("--ansi");
                }
            }
        }
        let mut output = Machine::over_ssh(host)
            .ask(&args)
            .await
            .map_err(Error::msg)?;
        if output.ends_with('\n') {
            output.pop();
        }
        Ok(output)
    }

    async fn shared(&self, name: &GuestName) -> Result<String> {
        let mut streams = listener::connect(directory(name)?).await?;
        let mut stream = streams
            .pop()
            .with_context(|| format!("@{name} is not sharing terminals"))?;
        ensure!(
            streams.is_empty(),
            "multiple apps share terminals as @{name}"
        );
        stream.write_all(&serde_json::to_vec(self)?).await?;
        stream.shutdown().await?;
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).await?;
        let answer: Result<String, String> =
            serde_json::from_slice(&reply).context("terminal sharing disconnected")?;
        answer.map_err(Error::msg)
    }
}

fn directory(name: &GuestName) -> Result<PathBuf> {
    Ok(super::state_dir()?.join("reads").join(name.to_string()))
}

/// Only started for a machine granted terminal reads. Never route a peer's request.
pub async fn share(other: &Machine, name: &GuestName) -> Result<()> {
    let mut child = other
        .command(&["terminal", "accept", &name.to_string()])
        .map_err(Error::msg)?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child.stdin.take().expect("piped");
    let mut requests = BufReader::new(child.stdout.take().expect("piped")).lines();
    while let Some(line) = requests.next_line().await? {
        let request: Read = serde_json::from_str(&line)?;
        let answer = request.local().await.map_err(|error| error.to_string());
        let mut bytes = serde_json::to_vec(&answer)?;
        bytes.push(b'\n');
        timeout(WAIT, input.write_all(&bytes)).await??;
    }
    bail!("{}", last_line(child.stderr.take()).await)
}

/// Consume each reply even if its client went away. On timeout end the
/// connection rather than risk sending a late reply to the wrong client.
pub async fn accept(name: &GuestName) -> Result<()> {
    let listener = listener::Listener::bind(directory(name)?)?;
    let mut replies = BufReader::new(tokio::io::stdin());
    loop {
        let (request, mut client) = tokio::select! {
            _ = replies.fill_buf() => return Ok(()),
            next = listener.next::<Read>() => next?,
        };
        println!("{}", serde_json::to_string(&request)?);
        let mut reply = Vec::new();
        let Ok(Ok(_)) = timeout(WAIT, replies.read_until(b'\n', &mut reply)).await else {
            return Ok(());
        };
        if !reply.ends_with(b"\n") {
            return Ok(());
        }
        let _ = timeout(WAIT, client.write_all(&reply)).await;
    }
}
