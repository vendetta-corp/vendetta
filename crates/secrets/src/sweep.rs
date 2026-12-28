//! The worker's sweep of `vendetta secret exec`'s private folders: a SIGKILLed CLI leaves
//! its `--file` folder, removed once its process (pid and start time) is gone, at start and
//! every minute, on a watched thread.

use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(60);

pub fn start() -> std::io::Result<()> {
    let every = vendetta_protocol::timer("SECRETS_SWEEP", EVERY);
    vendetta_instance::Builder::new()
        .name("secrets-sweep".into())
        .spawn(move || {
            let heartbeat =
                vendetta_protocol_rt::Heartbeat::new("Secrets sweep", Duration::from_secs(120));
            let mut next = Instant::now();
            loop {
                heartbeat.beat();
                if Instant::now() >= next {
                    // A failure is retried at the next pass; the folders hold no state.
                    let _ = vendetta_secret_exec::sweep_stale();
                    next = Instant::now() + every;
                }
                std::thread::sleep(vendetta_protocol_rt::QUIET.min(every));
            }
        })?;
    Ok(())
}
