//! How busy this machine was. One small process records it, also while no app is
//! connected, in one file for each day. A machine that is off or asleep records
//! nothing.

use std::fs::{self, File, TryLockError};
use std::io::{ErrorKind, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::time::sleep;

use crate::load::{Load, Meter};
use crate::terminal::{private, state_dir};

/// The time between two readings, which samples sum up.
const READING: Duration = Duration::from_secs(2);
/// The time between two samples.
pub const STEP_MS: u64 = 60 * 1000;
pub const HOUR_MS: u64 = 60 * 60 * 1000;
pub const DAY_MS: u64 = 24 * HOUR_MS;
/// After a longer time without a sample, the machine was off or asleep.
const GAP_MS: u64 = 5 * 60 * 1000;
/// How long the samples stay.
pub const KEPT_MS: u64 = 7 * DAY_MS;

/// How busy the machine was from the sample before until `at_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    pub at_ms: u64,
    /// The mean.
    #[serde(flatten)]
    pub load: Load,
    /// The most in that time. Old samples do not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak: Option<Load>,
}

fn directory() -> Result<PathBuf> {
    private(state_dir()?.join("load"))
}

fn now_ms() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64)
}

/// Starts to record in a process of its own, unless one already does.
pub fn keep_recording() -> Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("record")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    smelt_control::detach(&mut command);
    // The runtime reaps it if it ends first.
    tokio::process::Command::from(command).spawn()?;
    Ok(())
}

/// Records until its directory is gone, unless another process does already.
pub async fn record() -> Result<()> {
    let directory = directory()?;
    let lock = File::create(directory.join("lock"))?;
    match lock.try_lock() {
        Err(TryLockError::WouldBlock) => return Ok(()),
        lock => lock?,
    }
    let program = std::env::current_exe()?;
    let installed = fs::metadata(&program)?.modified()?;
    let mut meter = Meter::new()?;
    let mut readings = Vec::new();
    let mut last_ms = nearest_step(now_ms()?);
    loop {
        sleep(READING).await;
        if !directory.exists() {
            return Ok(());
        }
        readings.push(meter.read());
        let now = now_ms()?;
        let (Some(load), true) = (Load::mean(&readings), now >= last_ms + STEP_MS) else {
            continue;
        };
        last_ms = nearest_step(now);
        let sample = Sample {
            at_ms: last_ms,
            load,
            peak: Load::most(&readings),
        };
        write(&directory, &sample)?;
        readings.clear();
        if fs::metadata(&program)?.modified()? != installed {
            // Goes on as the version that was installed since.
            return Err(Command::new(&program).arg("record").exec().into());
        }
    }
}

fn nearest_step(at_ms: u64) -> u64 {
    (at_ms + STEP_MS / 2) / STEP_MS * STEP_MS
}

/// Adds a sample, and removes the days that are too old.
fn write(directory: &Path, sample: &Sample) -> Result<()> {
    let day = sample.at_ms / DAY_MS;
    let mut line = serde_json::to_vec(sample)?;
    line.push(b'\n');
    let file = directory.join(format!("{day}.jsonl"));
    let mut file = File::options().append(true).create(true).open(file)?;
    file.write_all(&line)?;
    for (old, path) in days(directory)? {
        if old + KEPT_MS / DAY_MS < day {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// The files with samples, by day, oldest first.
fn days(directory: &Path) -> Result<Vec<(u64, PathBuf)>> {
    let mut days = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let day = path
            .file_stem()
            .and_then(|name| name.to_str()?.parse().ok());
        days.extend(day.map(|day| (day, path)));
    }
    days.sort();
    Ok(days)
}

/// The samples after `last_ms`, oldest first.
pub fn since(last_ms: u64) -> Result<Vec<Sample>> {
    read(&directory()?, last_ms)
}

fn read(directory: &Path, last_ms: u64) -> Result<Vec<Sample>> {
    let mut samples = Vec::new();
    for (day, path) in days(directory)? {
        if day < last_ms / DAY_MS {
            continue;
        }
        let lines = match fs::read_to_string(path) {
            // It just became too old.
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            lines => lines?,
        };
        // A machine that lost its power may leave half a line.
        let known = lines
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok());
        samples.extend(known.filter(|sample: &Sample| sample.at_ms > last_ms));
    }
    Ok(samples)
}

/// The samples from after `start_ms` to `end_ms`.
pub fn within(samples: &[Sample], (start_ms, end_ms): (u64, u64)) -> &[Sample] {
    let from = samples.partition_point(|sample| sample.at_ms <= start_ms);
    let to = samples.partition_point(|sample| sample.at_ms <= end_ms);
    samples.get(from..to).unwrap_or_default()
}

/// The mean of each of `count` parts of the time from `start_ms` to `end_ms`.
/// One between two samples gets what is likely between them. Nothing for one that
/// was not recorded for at least half of it.
pub fn means(samples: &[Sample], (start_ms, end_ms): (u64, u64), count: u64) -> Vec<Option<Load>> {
    let part = |at: u64| start_ms + (end_ms - start_ms) * at / count;
    let mean = |at| {
        let (start, end) = (part(at), part(at + 1));
        let within = within(samples, (start, end));
        let Some(first) = within.first().map(|sample| sample.at_ms) else {
            return between(samples, start.midpoint(end));
        };
        let before = samples.partition_point(|sample| sample.at_ms < first);
        let before = before.checked_sub(1).map(|at| samples[at].at_ms);
        let mut last = before.unwrap_or(first - STEP_MS);
        let mut recorded = 0;
        for sample in within {
            recorded += (sample.at_ms - last).min(GAP_MS);
            last = sample.at_ms;
        }
        if recorded * 2 < end - start {
            return None;
        }
        let loads: Vec<_> = within.iter().map(|sample| sample.load).collect();
        Load::mean(&loads)
    };
    (0..count).map(mean).collect()
}

/// The likely load at a time without a sample. After the last sample it stays
/// for a while, since the next one may be on its way.
fn between(samples: &[Sample], at_ms: u64) -> Option<Load> {
    let next = samples.partition_point(|sample| sample.at_ms <= at_ms);
    let before = samples.get(next.checked_sub(1)?)?;
    let after = samples.get(next);
    if after.map_or(at_ms, |after| after.at_ms) - before.at_ms > GAP_MS {
        return None;
    }
    let Some(after) = after else {
        return Some(before.load);
    };
    let part = (at_ms - before.at_ms) as f64 / (after.at_ms - before.at_ms) as f64;
    // Something that only one of them knows stays as it is.
    Load::join(&[before.load, after.load], |values| {
        let (from, to) = (values[0], values[values.len() - 1]);
        (f64::from(from) * (1.0 - part) + f64::from(to) * part) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(step: u64, cpu: u8) -> Sample {
        let load = Load {
            cpu,
            ..Load::default()
        };
        Sample {
            at_ms: step * STEP_MS,
            load,
            peak: None,
        }
    }

    #[test]
    fn a_week_of_samples_stays() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        let day = DAY_MS / STEP_MS;
        for at in [1, day, 8 * day, 8 * day + 1] {
            write(directory, &sample(at, 7)).unwrap();
        }
        let file = directory.join("8.jsonl");
        let mut file = File::options().append(true).open(file).unwrap();
        file.write_all(b"{\"at_ms\":").unwrap();

        let known = read(directory, 0).unwrap();
        let samples = [day, 8 * day, 8 * day + 1].map(|at| sample(at, 7));
        assert_eq!(known, samples);
        assert_eq!(read(directory, known[1].at_ms).unwrap(), samples[2..]);
    }

    #[test]
    fn a_part_that_was_hardly_recorded_has_no_mean() {
        // One every few minutes is enough, as in the last part.
        let samples = [(5, 10), (10, 21), (15, 90), (42, 40), (46, 50), (50, 60)];
        let samples = samples.map(|(step, cpu)| sample(step, cpu));
        let means = means(&samples, (0, 60 * STEP_MS), 4);
        let cpu: Vec<_> = means.iter().map(|load| load.map(|load| load.cpu)).collect();
        assert_eq!(cpu, [Some(40), None, None, Some(55)]);
    }

    #[test]
    fn only_a_long_time_without_a_sample_is_a_gap() {
        let samples = [(1, 10), (5, 50), (12, 80)].map(|(step, cpu)| sample(step, cpu));
        let means = means(&samples, (0, 20 * STEP_MS), 20);
        let cpu = means.iter().map(|load| load.map_or(0, |load| load.cpu));
        let start = [10, 15, 25, 35, 50, 0, 0, 0, 0, 0];
        let end = [0, 80, 80, 80, 80, 80, 80, 0, 0, 0];
        assert_eq!(cpu.collect::<Vec<_>>(), [start, end].concat());
    }
}
