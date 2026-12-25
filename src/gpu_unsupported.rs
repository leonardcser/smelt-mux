//! There are no NVIDIA GPUs on this system.

pub struct Gpus;

impl Gpus {
    pub fn new() -> Self {
        Self
    }

    pub fn read(&self) -> (Option<u8>, Option<u8>) {
        (None, None)
    }
}
