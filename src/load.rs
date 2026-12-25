//! How busy this machine is.

use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sysinfo::{DiskRefreshKind, Disks, System};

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

pub struct Meter {
    system: System,
    disks: Disks,
    /// Whether the last look found one. Looking runs a program.
    gpu: bool,
}

impl Meter {
    pub fn new() -> Result<Self> {
        let mut system = System::new()?;
        system.refresh_cpu_usage();
        Ok(Self {
            system,
            disks: Disks::new()?,
            gpu: true,
        })
    }

    /// The load since the last call. The first one knows no processor use yet.
    pub fn read(&mut self) -> Load {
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
