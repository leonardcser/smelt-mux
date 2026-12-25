//! Agents and terminals of all your machines, one at a time.

mod app;
mod config;
mod machine;
mod places;
mod report;
mod source;
mod terminal;

use anyhow::Result;
use clap::{Parser, Subcommand};

/// Show the agents and terminals of all your machines.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Use terminals that keep running
    #[command(subcommand)]
    Terminal(Terminal),
    /// Print how busy this machine is and its terminals, as JSON lines
    Watch,
    /// Print the directories that the finder offers
    Places {
        #[arg(long)]
        root: Vec<String>,
        #[arg(long, default_value_t = 4)]
        depth: usize,
        #[arg(long)]
        hidden: bool,
    },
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
    /// Talk to one over standard input and output, for a program that shows it
    #[command(hide = true)]
    Connect { id: String },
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
        None => app::run().await?,
        Some(Command::Watch) => report::watch().await?,
        Some(Command::Places {
            root: roots,
            depth,
            hidden,
        }) => places::print(&config::Find {
            roots,
            depth,
            hidden,
        })?,
        Some(Command::Terminal(terminal)) => match terminal {
            Terminal::Start(start) => println!("{}", terminal::start(start).await?),
            Terminal::List => println!("{}", serde_json::to_string_pretty(&terminal::list()?)?),
            Terminal::Text { id } => println!("{}", terminal::text(&id).await?),
            Terminal::Stop { id } => terminal::stop(&id).await?,
            Terminal::Connect { id } => terminal::connect(&id).await?,
            Terminal::Run { id, start } => terminal::run(id, start).await?,
        },
    }
    Ok(())
}
