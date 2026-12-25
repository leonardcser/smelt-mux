//! What a machine tells the ones that watch it: how busy it is and which
//! terminals it runs.

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::sleep;

use crate::history::{self, Sample};
use crate::load::{Load, Meter};
use crate::open::Listener;
use crate::terminal::{self, Record};

/// How often to look at the terminals.
const TICK: Duration = Duration::from_millis(250);
/// How often to measure the load.
const MEASURE: Duration = Duration::from_secs(2);
/// How often to look for new samples of the past.
const PAST: Duration = Duration::from_secs(30);

/// The commit that this program was built from.
pub const BUILD: &str = env!("SMELT_MUX_BUILD");

/// One line of what `smelt-mux watch` prints.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Line {
    Report(Report),
    /// How busy it was: at first all it knows, and then what is new.
    Past(Vec<Sample>),
    /// Someone on the machine wants to see a directory.
    Open(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    #[serde(flatten)]
    pub builds: Builds,
    /// The home directory.
    pub home: String,
    pub load: Load,
    pub terminals: Vec<Record>,
}

/// What is installed on a machine. Older ones tell less.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Builds {
    #[serde(rename = "version")]
    pub smelt_mux: String,
    /// Empty if it is not known.
    #[serde(default)]
    pub smelt: String,
}

impl Builds {
    async fn installed() -> Self {
        let smelt = Command::new("smelt").arg("--version").output().await;
        let smelt = smelt.map_or_else(|_| Vec::new(), |output| output.stdout);
        let smelt = String::from_utf8_lossy(&smelt);
        Self {
            smelt_mux: BUILD.into(),
            smelt: smelt.trim().trim_start_matches("smelt ").to_owned(),
        }
    }
}

/// Prints a report now and after each change, until standard input ends. The
/// load is recorded from then on.
pub async fn watch() -> Result<()> {
    let mut meter = Meter::new()?;
    let mut measured = Instant::now();
    let mut report = Report {
        builds: Builds::installed().await,
        home: std::env::home_dir()
            .unwrap_or_default()
            .display()
            .to_string(),
        load: meter.read(),
        terminals: terminal::list()?,
    };
    let listener = Listener::new()?;
    let opened = async {
        loop {
            print(&Line::Open(listener.next().await?))?;
        }
    };
    history::keep_recording()?;
    let past = async {
        let mut last_ms = 0;
        loop {
            let samples = history::since(last_ms)?;
            if let Some(sample) = samples.last() {
                last_ms = sample.at_ms;
                print(&Line::Past(samples))?;
            }
            sleep(PAST).await;
        }
    };
    let mut told = None;
    let changes = async {
        loop {
            if told.as_ref() != Some(&report) {
                print(&Line::Report(report.clone()))?;
                told = Some(report.clone());
            }
            sleep(TICK).await;
            report.terminals = terminal::list()?;
            if measured.elapsed() >= MEASURE {
                report.load = meter.read();
                measured = Instant::now();
            }
        }
    };
    let gone = async {
        let mut input = tokio::io::stdin();
        while input.read(&mut [0; 64]).await.is_ok_and(|count| count > 0) {}
    };
    tokio::select! {
        result = changes => result,
        result = opened => result,
        result = past => result,
        () = gone => Ok(()),
    }
}

fn print(line: &Line) -> Result<()> {
    let mut line = serde_json::to_vec(line)?;
    line.push(b'\n');
    let mut output = std::io::stdout().lock();
    output.write_all(&line)?;
    Ok(output.flush()?)
}
