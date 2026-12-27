//! Lets the agents of another machine message the ones here while the app runs.

use std::time::{Duration, Instant};

use smelt_control::{GuestName, share};
use tokio::time::sleep;

use crate::machine::{Machine, OFFLINE, reason, retry_after};

/// How long to wait before connecting again.
const RETRY: Duration = Duration::from_secs(5);
/// What fails this soon never worked. Later it is the connection, which the list
/// tells about.
const SOON: Duration = Duration::from_secs(10);

/// Shares the sessions of `here` with `other` for ever. Tells why it cannot.
pub async fn keep(here: Machine, other: Machine, tell: impl Fn(String)) {
    let cannot = |error: String| format!("{} cannot message this machine: {error}", other.name);
    let name: GuestName = match here.name.parse() {
        Ok(name) => name,
        Err(error) => return tell(cannot(error)),
    };
    let mut told = None;
    loop {
        let began = Instant::now();
        let ended = share(here.host.clone(), &other.host, &name).await;
        let mut pause = RETRY;
        if let Err(error) = ended
            && began.elapsed() < SOON
        {
            let error = reason(error);
            pause = retry_after(&error, RETRY);
            if error != OFFLINE && told.as_ref() != Some(&error) {
                tell(cannot(error.clone()));
                told = Some(error);
            }
        }
        sleep(pause).await;
    }
}
