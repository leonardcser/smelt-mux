//! Agents and terminals of all your machines, one at a time.

mod app;
mod config;
mod drops;
#[cfg_attr(not(target_os = "linux"), path = "gpu_unsupported.rs")]
mod gpu;
mod history;
mod load;
mod machine;
mod open;
mod places;
mod report;
mod share;
mod source;
mod terminal;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

/// Show the agents and terminals of all your machines.
#[derive(Parser)]
#[command(version = report::BUILD)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Show a directory in smelt-mux
    Open {
        /// A directory here, or `machine:dir`
        #[arg(default_value = ".")]
        place: String,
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
    List,
    /// Print what one shows, with its scrollback
    Text { id: String },
    /// End one
    Stop { id: String },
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

#[tokio::main]
async fn main() {
    let code = match run(Cli::parse()).await {
        Ok(()) => 0,
        Err(error) => {
            // On one line, for a smelt-mux elsewhere that shows it.
            eprintln!("Error: {error:#}");
            1
        }
    };
    // A read of standard input still waits in a thread of its own.
    std::process::exit(code);
}

async fn run(cli: Cli) -> Result<()> {
    match cli.command {
        None => app::run(None).await?,
        Some(Command::Open { place }) => open::open(&place).await?,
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
            Terminal::List => println!("{}", serde_json::to_string_pretty(&terminal::list()?)?),
            Terminal::Text { id } => println!("{}", terminal::text(&id).await?),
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
    Ok(())
}
