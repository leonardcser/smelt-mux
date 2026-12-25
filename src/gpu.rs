//! How busy the NVIDIA GPUs of this machine are.

use nvml_wrapper::Nvml;

pub struct Gpus(Option<Nvml>);

impl Gpus {
    /// None on a machine without NVIDIA's driver.
    pub fn new() -> Self {
        Self(Nvml::init().ok())
    }

    /// The used percent of the busiest one, and of the memory of the fullest.
    pub fn read(&self) -> (Option<u8>, Option<u8>) {
        let Some(driver) = &self.0 else {
            return (None, None);
        };
        let each = 0..driver.device_count().unwrap_or(0);
        let gpus: Vec<_> = each
            .filter_map(|at| driver.device_by_index(at).ok())
            .collect();
        let busy = gpus.iter().filter_map(|gpu| gpu.utilization_rates().ok());
        let memory = gpus.iter().filter_map(|gpu| gpu.memory_info().ok());
        let full = memory.filter_map(|memory| (memory.used * 100).checked_div(memory.total));
        (
            busy.map(|used| used.gpu as u8).max(),
            full.map(|used| used as u8).max(),
        )
    }
}
