//! Keeps each granted service connected independently while the app runs.

use std::time::{Duration, Instant};

use smelt_control::{GuestName, share};
use tokio::time::sleep;

use crate::machine::{Machine, OFFLINE, reason, retry_after};

/// How long to wait before connecting again.
const RETRY: Duration = Duration::from_secs(5);
/// What fails this soon never worked. Later it is the connection, which the list
/// tells about.
const SOON: Duration = Duration::from_secs(10);

pub enum Grant {
    Messages,
    ReadTerminals,
}

pub async fn keep(grant: Grant, here: Machine, other: Machine, tell: impl Fn(String)) {
    let action = match grant {
        Grant::Messages => "message this machine",
        Grant::ReadTerminals => "read terminals here",
    };
    let cannot = |error: String| format!("{} cannot {action}: {error}", other.name);
    let name: GuestName = match here.name.parse() {
        Ok(name) => name,
        Err(error) => return tell(cannot(error)),
    };
    let mut told = None;
    loop {
        let began = Instant::now();
        let ended = match grant {
            Grant::Messages => share(here.host.clone(), &other.host, &name)
                .await
                .map_err(reason),
            Grant::ReadTerminals => crate::terminal::share(&other, &name).await.map_err(reason),
        };
        let mut pause = RETRY;
        if let Err(error) = ended
            && began.elapsed() < SOON
        {
            pause = retry_after(&error, RETRY);
            if error != OFFLINE && told.as_ref() != Some(&error) {
                tell(cannot(error.clone()));
                told = Some(error);
            }
        }
        sleep(pause).await;
    }
}
