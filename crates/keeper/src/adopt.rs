//! One keeper for each program, which goes on without one: taking it over, and what is noted for it.

use super::keep::{Held, Speaker};
use super::pipes::Pipes;
use super::store;
use anyhow::{Context, Result};
use vendetta_harness::native::{self, Kept};
use vendetta_protocol_rt::process;

/// Takes over the program `pid`, whose keeper is gone: how it is held, and what was noted of it.
pub(crate) fn take<S: Speaker>(pid: u32) -> Result<(Held, Kept)> {
    let input = native::kept_input(pid).context("No keeper started this process")?;
    let pipes = Pipes::of(&input)?;
    let noted = std::fs::read(pipes.notes()).context("Nothing is noted of it")?;
    let noted: Kept = serde_json::from_slice(&noted)?;
    anyhow::ensure!(noted.pid == pid && noted.runs(), "Another process is noted");
    let environment = process::environment(pid).unwrap_or_default();
    for place in S::PLACES {
        let named = environment.split(|byte| *byte == 0).find_map(|entry| {
            std::str::from_utf8(entry)
                .ok()?
                .strip_prefix(place)?
                .strip_prefix('=')
        });
        // SAFETY: nothing else runs in this process yet.
        match named {
            Some(value) => unsafe { std::env::set_var(place, value) },
            None => unsafe { std::env::remove_var(place) },
        }
    }
    let held = Held {
        child: None,
        pid,
        start: noted.start.clone(),
        pipes,
        told: true,
        errors: None,
        half: noted.half,
        noted: Vec::new(),
    };
    Ok((held, noted))
}

impl Held {
    /// Notes what `speaker` knows, when that changed.
    pub(crate) fn note<S: Speaker>(&mut self, speaker: &S) -> Result<()> {
        let identity = &speaker.desk().host.identity;
        let noted = serde_json::to_vec(&Kept {
            provider: identity.provider.clone(),
            pid: self.pid,
            start: self.start.clone(),
            session: identity.session_id.clone(),
            running: speaker.desk().running,
            unread: speaker.unread(),
            rows: speaker.desk().host.rows.iter().cloned().collect(),
            half: self.half,
            parts: speaker.noted(),
        })?;
        if noted != self.noted {
            store(&self.pipes.notes(), &noted)?;
            self.noted = noted;
        }
        Ok(())
    }
}
