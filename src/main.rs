//! Agents and terminals of all your machines, one at a time.

mod app;
mod config;
mod drops;
#[cfg_attr(not(target_os = "linux"), path = "gpu_unsupported.rs")]
mod gpu;
mod history;
mod installed;
mod listener;
mod load;
mod machine;
mod monitor;
mod open;
mod places;
mod report;
mod share;
mod source;
mod terminal;
mod update;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use app::End;
use clap::{Parser, Subcommand, ValueEnum};

/// Show the agents and terminals of all your machines.
#[derive(Parser)]
#[command(version = report::BUILD)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Go on where the app was that this one replaces, whose user is away
    #[arg(long, hide = true)]
    away: Option<app::Screen>,
}

#[derive(Subcommand)]
enum Command {
    /// Show a directory in smelt-mux
    Open {
        /// A directory here, or `machine:dir`
        #[arg(default_value = ".")]
        place: String,
    },
    /// Update smelt and smelt-mux on all machines
    Update {
        /// Only on this machine
        #[arg(long)]
        here: bool,
        /// Only what may update by itself
        #[arg(long, hide = true, requires = "here")]
        auto: bool,
    },
    /// Use terminals that keep running
    #[command(subcommand)]
    Terminal(Terminal),
    /// Print how busy this machine is and its terminals, as JSON lines
    Watch,
    /// Record how busy this machine is, for the usage page
    #[command(hide = true)]
    Record,
    /// Print the directories that the finder offers, on all machines
    Places {
        /// Only the ones under this directory, on this machine
        #[arg(long)]
        root: Vec<String>,
        #[arg(long, default_value_t = 4, requires = "root")]
        depth: usize,
        #[arg(long, requires = "root")]
        hidden: bool,
    },
    /// Keep files from standard input for a while and print their paths
    #[command(hide = true)]
    Receive {
        /// Each as its size and name, `12:notes.md`
        files: Vec<String>,
    },
    /// Print the main checkout of the repository that a directory is in
    #[command(hide = true)]
    MainCheckout { path: PathBuf },
}

#[derive(Subcommand)]
enum Terminal {
    /// Start one and print its ID
    Start(terminal::Start),
    /// List them as JSON
    List {
        /// SSH machine or @name of a machine sharing its terminals
        #[arg(long)]
        host: Option<String>,
    },
    /// Print what one shows, with its scrollback
    Text {
        /// Terminal ID, host/ID or @name/ID
        id: String,
        /// Only the current screen, without scrollback
        #[arg(long)]
        screen: bool,
        /// Preserve colors and attributes as ANSI escapes
        #[arg(long)]
        ansi: bool,
    },
    /// Send standard input (up to 1 MiB) verbatim at EOF, without adding Enter
    Send { id: String },
    /// Stream new raw output until the program ends, returning its exit status
    Follow { id: String },
    /// Wait for the program and return its exit status
    Wait { id: String },
    /// Show this terminal in the apps watching this machine
    Focus { id: String },
    /// End one
    Stop { id: String },
    #[command(hide = true)]
    Accept { name: smelt_control::GuestName },
    /// Start or find one as the first line of standard input asks, and talk to
    /// it from then on, for a program that shows it
    #[command(hide = true)]
    Attach {
        /// Where to have a shell ready
        #[arg(long)]
        shell: Option<PathBuf>,
        /// Its columns and rows
        #[arg(long, num_args = 2, requires = "shell")]
        size: Option<Vec<u16>>,
    },
    #[command(hide = true)]
    Run {
        id: String,
        #[command(flatten)]
        start: terminal::Start,
    },
}

fn main() {
    // Before an update can replace it.
    let _ = installed::path();
    let code = match start(Cli::parse()) {
        Ok(code) => code,
        Err(error) => {
            // On one line, for a smelt-mux elsewhere that shows it.
            eprintln!("Error: {error:#}");
            1
        }
    };
    // A read of standard input still waits in a thread of its own.
    std::process::exit(code);
}

fn start(cli: Cli) -> Result<i32> {
    let runtime = tokio::runtime::Runtime::new()?;
    let screen = match runtime.block_on(run(cli))? {
        End::Replaced(screen) => screen,
        End::Done(code) => {
            // A read of standard input may still wait in a thread of its own.
            runtime.shutdown_background();
            return Ok(code);
        }
    };
    runtime.shutdown_timeout(Duration::from_secs(1));
    let screen = screen.to_possible_value().expect("none is skipped");
    Err(installed::restart(&["--away", screen.get_name()]).into())
}

async fn run(cli: Cli) -> Result<End> {
    match cli.command {
        None => return app::run(None, cli.away).await,
        Some(Command::Open { place }) => return open::open(&place).await,
        Some(Command::Update { here: true, auto }) => update::here(auto).await?,
        Some(Command::Update { .. }) => update::everywhere(&config::Config::load()?).await?,
        Some(Command::Watch) => report::watch().await?,
        Some(Command::Record) => history::record().await?,
        Some(Command::Places { root, .. }) if root.is_empty() => {
            places::print_all(&config::Config::load()?).await?;
        }
        Some(Command::Places {
            root: roots,
            depth,
            hidden,
        }) => places::print(&config::Find {
            roots,
            depth,
            hidden,
        })?,
        Some(Command::Receive { files }) => drops::receive(&files)?,
        Some(Command::MainCheckout { path }) => {
            println!("{}", places::main_checkout(&path)?.display());
        }
        Some(Command::Terminal(terminal)) => match terminal {
            Terminal::Start(start) => println!("{}", terminal::start(start).await?),
            Terminal::List { host } => {
                println!("{}", terminal::Read::List.run(host.as_deref()).await?)
            }
            Terminal::Text { id, screen, ansi } => {
                let (host, id) = id
                    .rsplit_once('/')
                    .map_or((None, id.as_str()), |(host, id)| (Some(host), id));
                let read = terminal::Read::Text {
                    id: id.to_owned(),
                    screen,
                    ansi,
                };
                println!("{}", read.run(host).await?);
            }
            Terminal::Accept { name } => terminal::accept(&name).await?,
            Terminal::Focus { id } => terminal::focus(id).await?,
            Terminal::Send { id } => terminal::send(&id).await?,
            Terminal::Wait { id } => return Ok(End::Done(terminal::wait(&id, false).await?)),
            Terminal::Follow { id } => return Ok(End::Done(terminal::wait(&id, true).await?)),
            Terminal::Stop { id } => terminal::stop(&id).await?,
            Terminal::Attach { shell, size } => {
                let shell = shell.map(|cwd| terminal::Start {
                    cwd: Some(cwd),
                    size,
                    ..terminal::Start::default()
                });
                terminal::attach(shell).await?;
            }
            Terminal::Run { id, start } => terminal::run(id, start).await?,
        },
    }
    Ok(End::Done(0))
}
