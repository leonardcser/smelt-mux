//! The process that runs the program of one terminal.

use std::fs::File;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use smelt_pty::{Command, Event, Exit, Terminal};
use smelt_worktree::Placer;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::{Files, Record, Size, Start};

/// The size until someone shows it, if whoever starts it knows none.
const SIZE: (u16, u16) = (120, 32);
/// How long to wait for the clients to hear that the program ended.
const FAREWELL: Duration = Duration::from_secs(2);

/// Runs the terminal `id` until its program ends. A program that is no shell
/// leaves its last screen until someone stops the terminal.
///
/// Nobody else knows of it until whoever started it [keeps](super::Fresh::keep)
/// it. If they never do, it ends with them.
pub async fn run(id: String, start: Start) -> Result<()> {
    let files = Files::of(&id)?;
    let lock = File::create(&files.lock)?;
    lock.try_lock().context("the terminal runs already")?;
    let cwd = std::env::current_dir()?;
    let mut places = Placer::new(&cwd, None);
    let mut record = Record {
        pid: std::process::id(),
        cwd: cwd.display().to_string(),
        project: places.lookup(&cwd).0.project_name.clone(),
        name: start.name,
        title: String::new(),
        command: start.command,
        program: String::new(),
        process: None,
        created_at_ms: 0,
        exit: None,
        id,
    };

    let mut stopped = signal(SignalKind::terminate())?;
    let listener = UnixListener::bind(&files.socket)?;
    let (tell, mut events) = mpsc::unbounded_channel();
    let terminal = Terminal::spawn(program(&record), move |event| {
        let _ = tell.send(event);
    });
    let terminal = Arc::new(terminal);
    let (columns, rows) = match start.size.as_deref() {
        Some(&[columns, rows]) if columns > 0 && rows > 0 => (columns, rows),
        _ => SIZE,
    };
    terminal.resize(columns, rows);

    let mut keeper = std::pin::pin!(kept());
    let mut is_kept = false;
    let mut clients = JoinSet::new();
    let mut stopping = false;
    loop {
        tokio::select! {
            kept = &mut keeper, if !is_kept && !stopping => {
                if let Some(size) = kept {
                    is_kept = true;
                    if let Some((columns, rows)) = size {
                        terminal.resize(columns, rows);
                    }
                    let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
                    record.created_at_ms = now.as_millis() as u64;
                    files.write(&record)?;
                } else if terminal.is_running() {
                    stopping = true;
                    terminal.stop();
                } else {
                    break;
                }
            }
            client = listener.accept() => {
                let terminal = Arc::clone(&terminal);
                let (stream, _) = client?;
                clients.spawn(async move { terminal.serve(stream).await });
            }
            Some(_) = clients.join_next() => {}
            Some(event) = events.recv() => match event {
                Event::Title => {
                    record.title = terminal.title();
                    if is_kept {
                        files.write(&record)?;
                    }
                }
                Event::Exited => {
                    if stopping || record.command.is_empty() {
                        break;
                    }
                    record.exit = terminal.exit().map(describe);
                    if is_kept {
                        files.write(&record)?;
                    }
                }
                _ => {}
            },
            _ = stopped.recv() => {
                if !terminal.is_running() {
                    break;
                }
                stopping = true;
                terminal.stop();
            }
        }
    }
    files.remove();
    let leave = async { while clients.join_next().await.is_some() {} };
    let _ = timeout(FAREWELL, leave).await;
    Ok(())
}

/// Waits for the word to keep the terminal, which may come with a size. Nothing
/// when whoever could say it is gone.
async fn kept() -> Option<Option<Size>> {
    let mut line = String::new();
    let mut input = BufReader::new(tokio::io::stdin());
    input.read_line(&mut line).await.ok()?;
    serde_json::from_str(&line).ok()
}

fn program(record: &Record) -> Command {
    let shell = || std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let (program, args) = match record.command.as_slice() {
        [] => (shell(), vec!["-l".into()]),
        [line] => (shell(), vec!["-lc".into(), line.clone()]),
        [program, args @ ..] => (program.clone(), args.to_vec()),
    };
    Command {
        program,
        args,
        cwd: Some(record.cwd.clone().into()),
        env: vec![("SMELT_MUX_TERMINAL".into(), record.id.clone())],
    }
}

fn describe(exit: Exit) -> String {
    match exit {
        Exit::Code(code) => format!("exit code {code}"),
        Exit::Signal(signal) => format!("signal {signal}"),
        Exit::Failed(error) => error,
        Exit::Lost => "lost".into(),
    }
}
