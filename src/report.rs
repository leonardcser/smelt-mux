//! What a machine tells the ones that watch it: how busy it is and which
//! terminals it runs.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sysinfo::{DiskRefreshKind, Disks, System};
use tokio::io::AsyncReadExt;
use tokio::time::sleep;

use crate::open::Listener;
use crate::terminal::{self, Record};

/// How often to look at the terminals.
const TICK: Duration = Duration::from_millis(250);
/// How often to measure the load.
const MEASURE: Duration = Duration::from_secs(2);

/// One line of what `smelt-mux watch` prints.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Line {
    Report(Report),
    /// Someone on the machine wants to see a directory.
    Open(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub version: String,
    /// The home directory.
    pub home: String,
    pub load: Load,
    pub terminals: Vec<Record>,
}

/// The used part of each, in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Load {
    pub cpu: u8,
    pub memory: u8,
    /// Of the disk with the user's home directory.
    pub disk: u8,
    /// The busiest one, on a machine with NVIDIA's tools.
    #[serde(default)]
    pub gpu: Option<u8>,
}

/// Prints a report now and after each change, until standard input ends.
pub async fn watch() -> Result<()> {
    let mut meter = Meter::new()?;
    let mut measured = Instant::now();
    let mut report = Report {
        version: env!("CARGO_PKG_VERSION").into(),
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

struct Meter {
    system: System,
    disks: Disks,
    /// Whether the last look found one. Looking runs a program.
    gpu: bool,
}

impl Meter {
    fn new() -> Result<Self> {
        let mut system = System::new()?;
        system.refresh_cpu_usage();
        Ok(Self {
            system,
            disks: Disks::new()?,
            gpu: true,
        })
    }

    /// The load since the last call. The first one knows no processor use yet.
    fn read(&mut self) -> Load {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        let storage = DiskRefreshKind::nothing().with_storage();
        self.disks.refresh_specifics(true, storage);
        let home = std::env::home_dir().unwrap_or_default();
        let disk = self
            .disks
            .iter()
            .filter(|disk| home.starts_with(disk.mount_point()))
            .max_by_key(|disk| depth(disk.mount_point()));
        let used = |total: u64, free: u64| {
            let used = total.saturating_sub(free) * 100;
            used.checked_div(total).unwrap_or(0) as u8
        };
        let gpu = self.gpu.then(gpu).flatten();
        self.gpu = gpu.is_some();
        Load {
            gpu,
            cpu: self.system.global_cpu_usage().round() as u8,
            memory: used(self.system.total_memory(), self.system.available_memory()),
            disk: disk.map_or(0, |disk| used(disk.total_space(), disk.available_space())),
        }
    }
}

fn gpu() -> Option<u8> {
    let output = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=utilization.gpu",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    let printed = String::from_utf8(output.stdout).ok()?;
    printed
        .lines()
        .filter_map(|used| used.trim().parse().ok())
        .max()
}

fn depth(path: &Path) -> usize {
    path.components().count()
}
