//! How busy this machine is.

use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sysinfo::{DiskRefreshKind, Disks, System};

use crate::gpu::Gpus;

/// The used part of each, in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Load {
    pub cpu: u8,
    pub memory: u8,
    /// Of the disk with the user's home directory.
    pub disk: u8,
    /// The busiest one, on a machine with NVIDIA's driver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<u8>,
    /// Of the GPU with the fullest memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_memory: Option<u8>,
}

impl Load {
    /// The mean of each part, if there are any `loads`.
    pub fn mean(loads: &[Self]) -> Option<Self> {
        Self::join(loads, |values| {
            let sum: usize = values.iter().map(|value| usize::from(*value)).sum();
            ((sum + values.len() / 2) / values.len()) as u8
        })
    }

    /// The most of each part, if there are any `loads`.
    pub fn most(loads: &[Self]) -> Option<Self> {
        Self::join(loads, |values| values.iter().copied().max().unwrap_or(0))
    }

    /// Makes each part from what is known of it, which is never nothing.
    pub fn join(loads: &[Self], with: impl Fn(&[u8]) -> u8) -> Option<Self> {
        let of = |part: fn(&Self) -> Option<u8>| {
            let values: Vec<_> = loads.iter().filter_map(part).collect();
            (!values.is_empty()).then(|| with(&values))
        };
        Some(Self {
            cpu: of(|load| Some(load.cpu))?,
            memory: of(|load| Some(load.memory))?,
            disk: of(|load| Some(load.disk))?,
            gpu: of(|load| load.gpu),
            gpu_memory: of(|load| load.gpu_memory),
        })
    }
}

pub struct Meter {
    system: System,
    disks: Disks,
    gpus: Gpus,
}

impl Meter {
    pub fn new() -> Result<Self> {
        let mut system = System::new()?;
        system.refresh_cpu_usage();
        Ok(Self {
            system,
            disks: Disks::new()?,
            gpus: Gpus::new(),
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
        let (gpu, gpu_memory) = self.gpus.read();
        Load {
            gpu,
            gpu_memory,
            cpu: self.system.global_cpu_usage().round() as u8,
            memory: used(self.system.total_memory(), self.system.available_memory()),
            disk: disk.map_or(0, |disk| used(disk.total_space(), disk.available_space())),
        }
    }
}

fn depth(path: &Path) -> usize {
    path.components().count()
}
