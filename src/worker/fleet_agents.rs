//! This worker's live agents, told to its coordinator as they change
//! (`vendetta_base::link::agents`): a thread per link, which looks when an
//! event says that they may have.

use super::fleet::Hooks;
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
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
    wake: Option<Wake>,
}

/// Wakes [`tell`].
#[derive(Clone)]
pub(crate) struct Wake {
    sender: SyncSender<()>,
    whole: Arc<AtomicBool>,
}

/// [`tell`]'s end of a [`Wake`].
pub(crate) struct Woken {
    receiver: Receiver<()>,
    whole: Arc<AtomicBool>,
}

impl Wake {
    pub(crate) fn new() -> (Self, Woken) {
        let (sender, receiver) = mpsc::sync_channel(1);
        let whole = Arc::new(AtomicBool::new(false));
        let woken = Woken {
            receiver,
            whole: whole.clone(),
        };
        (Self { sender, whole }, woken)
    }

    /// The list may have changed.
    pub(crate) fn look(&self) {
        // Full, it is awake already.
        let _ = self.sender.try_send(());
    }

    /// The whole list is asked for.
    pub(crate) fn whole(&self) {
        self.whole.store(true, Ordering::Release);
        self.look();
    }
}

impl Telling {
    /// Starts on `link`, which speaks `protocol`: to an older one there is
    /// nothing to tell.
    pub(super) fn start(link: &Arc<Link>, hooks: &Arc<Hooks>, protocol: u32) -> Result<Self> {
        if protocol < PROTOCOL {
            return Ok(Self { wake: None });
        }
        let (wake, woken) = Wake::new();
        let (link, hooks) = (link.clone(), hooks.clone());
        let mut client = None;
        let mut list = move || -> Result<Value> {
            if client.as_ref().is_none_or(Client::closed) {
                client = Some(Client::over((hooks.connect)()?, "coordinator-link")?);
            }
            let mut answer =
                (client.as_ref().unwrap()).call_timeout("list_agents", json!({}), LISTING_TIME);
            match &mut answer {
                // Only the owner's workers read this list.
                Ok(listing) => {
                    vendetta_people::people::peers::route::mark_shared(listing, &["agents"]);
                }
                Err(_) => client = None,
            }
            answer
        };
        vendetta_instance::Builder::new()
            .name("fleet agents".into())
            .spawn(move || tell(&link, &woken, &mut list))?;
        Ok(Self { wake: Some(wake) })
    }

    /// Whether the link is told the agents themselves: an older one hears of
    /// each change as an event.
    pub(super) fn tells(&self) -> bool {
        self.wake.is_some()
    }

    /// This worker's agents changed.
    pub(super) fn changed(&self) {
        if let Some(wake) = &self.wake {
            wake.look();
        }
    }

    /// The coordinator asks for the whole list.
    pub(super) fn again(&self) {
        if let Some(wake) = &self.wake {
            wake.whole();
        }
    }
}

/// Sends what is new in `list` over `link` until it ends: the first change
/// at once, those that follow it gathered.
pub(crate) fn tell(link: &Link, woken: &Woken, list: &mut dyn FnMut() -> Result<Value>) {
    let (gather, look, sum_every) = (agents::gather(), agents::look(), agents::sum_every());
    let mut teller = Teller::default();
    let mut summed = Instant::now();
    let mut failing = false;
    loop {
        let looked = Instant::now();
        let mut due = looked + look;
        match list() {
            // Just started, it may not know all that run yet, and those it lacks
            // would read as gone: until it does, it has not listed them.
            Ok(answer) if answer["partial"] == true => due = looked + RETRY.min(look),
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
            let wait = due.saturating_duration_since(Instant::now());
            match woken.receiver.recv_timeout(wait) {
                Ok(()) if woken.whole.swap(false, Ordering::AcqRel) => {
                    teller.again();
                    due = Instant::now();
                }
                Ok(()) => due = due.min(looked + gather),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}
