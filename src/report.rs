//! What a machine tells the ones that watch it: how busy it is and which
//! terminals it runs.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::sleep;

use crate::history::{self, Sample};
use crate::installed::{self, Installed};
use crate::load::{Load, Meter};
use crate::open;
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
    /// Reply to a ping on standard input.
    Pong,
    /// How busy it was: at first all it knows, and then what is new.
    Past(Vec<Sample>),
    #[serde(untagged)]
    Request(crate::open::Request),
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
    async fn now() -> Self {
        let smelt = Command::new("smelt").arg("--version").output().await;
        let smelt = smelt.map_or_else(|_| Vec::new(), |output| output.stdout);
        let smelt = String::from_utf8_lossy(&smelt);
        Self {
            smelt_mux: BUILD.into(),
            smelt: smelt.trim().trim_start_matches("smelt ").to_owned(),
        }
    }
}

/// The smelt that runs when nobody says which.
fn smelt() -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let mut programs = std::env::split_paths(&paths).map(|path| path.join("smelt"));
    programs.find(|program| program.is_file())
}

/// Prints a report now and after each change, until standard input ends. The
/// load is recorded from then on. Goes on as the version that is installed
/// meanwhile.
pub async fn watch() -> Result<()> {
    let mut installed = Installed::now();
    let mut meter = Meter::new()?;
    let mut measured = Instant::now();
    let smelt = smelt();
    let smelt_since = || installed::since(smelt.as_deref()?);
    let mut told_since = smelt_since();
    let mut report = Report {
        builds: Builds::now().await,
        home: std::env::home_dir()
            .unwrap_or_default()
            .display()
            .to_string(),
        load: meter.read(),
        terminals: terminal::list()?,
    };
    let listener = open::listen()?;
    let opened = async {
        loop {
            let (request, _) = listener.next().await?;
            print(&Line::Request(request))?;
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
                if installed.is_new() {
                    return Ok(true);
                }
                let since = smelt_since();
                if since.is_some() && since != told_since {
                    report.builds = Builds::now().await;
                    told_since = since;
                }
            }
        }
    };
    let gone = async {
        let mut input = tokio::io::stdin();
        let mut byte = [0];
        while input.read_exact(&mut byte).await.is_ok() {
            if byte == [b'?'] {
                print(&Line::Pong)?;
            }
        }
        Ok(false)
    };
    let is_new: Result<bool> = tokio::select! {
        result = changes => result,
        result = opened => result,
        result = past => result,
        result = gone => result,
    };
    if is_new? {
        drop(listener);
        return Err(installed::restart(&["watch"]).into());
    }
    Ok(())
}

fn print(line: &Line) -> Result<()> {
    let mut line = serde_json::to_vec(line)?;
    line.push(b'\n');
    let mut output = std::io::stdout().lock();
    output.write_all(&line)?;
    Ok(output.flush()?)
}
