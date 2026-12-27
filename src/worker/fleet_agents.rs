//! This worker's live agents, told to its coordinator as they change
//! (`vendetta_base::link::agents`): a thread per link, which looks when an
//! event says that they may have.

use super::fleet::Hooks;
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};
use vendetta_base::link::{
    Link,
    agents::{self, PROTOCOL, Teller},
    wire::{Line, Own},
};
use vendetta_protocol_rt::Client;

/// How long this worker has for its own list.
const LISTING_TIME: Duration = Duration::from_secs(10);
/// When a list that could not be read is read again.
const RETRY: Duration = Duration::from_secs(1);

/// Tells this worker's own list on one link, until dropped.
pub(super) struct Telling {
    wake: Option<SyncSender<Wake>>,
}

pub(crate) enum Wake {
    /// It may have changed.
    Look,
    /// The whole list is asked for.
    Whole,
}

impl Telling {
    /// Starts on `link`, which speaks `protocol`: to an older one there is
    /// nothing to tell.
    pub(super) fn start(link: &Arc<Link>, hooks: &Arc<Hooks>, protocol: u32) -> Result<Self> {
        if protocol < PROTOCOL {
            return Ok(Self { wake: None });
        }
        let (wake, woken) = mpsc::sync_channel(8);
        let (link, hooks) = (link.clone(), hooks.clone());
        let mut client = None;
        let mut list = move || -> Result<Value> {
            if client.as_ref().is_none_or(Client::closed) {
                client = Some(Client::over((hooks.connect)()?, "coordinator-link")?);
            }
            let answer =
                (client.as_ref().unwrap()).call_timeout("list_agents", json!({}), LISTING_TIME);
            if answer.is_err() {
                client = None;
            }
            answer
        };
        vendetta_instance::Builder::new()
            .name("fleet agents".into())
            .spawn(move || tell(&link, &woken, &mut list))?;
        Ok(Self { wake: Some(wake) })
    }

    /// This worker's agents changed.
    pub(super) fn changed(&self) {
        self.wake(Wake::Look);
    }

    /// The coordinator asks for the whole list.
    pub(super) fn again(&self) {
        self.wake(Wake::Whole);
    }

    fn wake(&self, wake: Wake) {
        if let Some(sender) = &self.wake {
            // Full, it is awake already.
            let _ = sender.try_send(wake);
        }
    }
}

/// Sends what is new in `list` over `link` until it ends: the first change
/// at once, those that follow it gathered.
pub(crate) fn tell(link: &Link, woken: &Receiver<Wake>, list: &mut dyn FnMut() -> Result<Value>) {
    let (gather, look, sum_every) = (agents::gather(), agents::look(), agents::sum_every());
    let mut teller = Teller::default();
    let mut summed = Instant::now();
    let mut failing = false;
    loop {
        let looked = Instant::now();
        let mut due = looked + look;
        match list() {
            Ok(answer) => {
                failing = false;
                let sum = summed.elapsed() >= sum_every;
                if sum {
                    summed = Instant::now();
                }
                if let Some(told) = teller.line(&answer["agents"], sum)
                    && link.send(&Line::Other(Own::Agents(told))).is_err()
                {
                    return;
                }
            }
            Err(error) => {
                if !std::mem::replace(&mut failing, true) {
                    eprintln!("Coordinator link: this worker's agents: {error:#}");
                }
                due = looked + RETRY.min(look);
            }
        }
        if link.closed() {
            return;
        }
        loop {
            match woken.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(Wake::Look) => due = due.min(looked + gather),
                Ok(Wake::Whole) => {
                    teller.again();
                    due = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}
