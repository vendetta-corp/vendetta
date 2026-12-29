//! This worker's live agents and its other lists, told to its coordinator as
//! they change (`vendetta_base::link::{agents, lists}`): two threads per link,
//! which look when an event says that one may have.

use super::fleet::Hooks;
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};
use vendetta_base::link::{
    Link,
    agents::{self, PROTOCOL, Teller, Told},
    lists::{self, LISTS},
    wire::{Line, Own},
};
use vendetta_protocol::Event;
use vendetta_protocol_rt::Client;

/// How long this worker has for its own list.
const LISTING_TIME: Duration = Duration::from_secs(10);
/// When a list that could not be read is read again.
const RETRY: Duration = Duration::from_secs(1);

/// The connection of this worker's own whose lists hold the people who share
/// with it too: only the owner's app at the coordinator shows them.
pub(crate) const WITH_PEOPLE: &str = "coordinator-lists";

/// Tells this worker's own lists on one link, until dropped.
pub(super) struct Telling {
    wake: Option<Wake>,
    lists: Option<Arc<Looks>>,
}

impl Drop for Telling {
    fn drop(&mut self) {
        if let Some(lists) = &self.lists {
            lists.end();
        }
    }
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
    /// less to tell, or nothing.
    pub(super) fn start(link: &Arc<Link>, hooks: &Arc<Hooks>, protocol: u32) -> Result<Self> {
        if protocol < PROTOCOL {
            return Ok(Self {
                wake: None,
                lists: None,
            });
        }
        let told = protocol >= lists::PROTOCOL;
        let (wake, woken) = Wake::new();
        let mut list = asker(hooks, told);
        let own = link.clone();
        vendetta_instance::Builder::new()
            .name("fleet agents".into())
            .spawn(move || {
                tell(&own, &woken, &mut || {
                    let mut answer = list("list_agents", json!({}));
                    // One with people marks them itself.
                    if !told && let Ok(listing) = &mut answer {
                        vendetta_people::people::peers::route::mark_shared(listing, &["agents"]);
                    }
                    answer
                });
            })?;
        let mut telling = Self {
            wake: Some(wake),
            lists: None,
        };
        if told {
            let looks = telling.lists.insert(Arc::default()).clone();
            let (link, mut list) = (link.clone(), asker(hooks, true));
            let mut list = move |method: &str, params| {
                // Asked before it looks, as `list_agents` does.
                match crate::control::server::listing_partial() {
                    true => Ok(json!({"partial": true})),
                    false => list(method, params),
                }
            };
            vendetta_instance::Builder::new()
                .name("fleet lists".into())
                .spawn(move || tell_lists(&link, &looks, &mut list))?;
        }
        Ok(telling)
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

    /// `event` of this worker's own: the lists it may have changed.
    pub(super) fn happened(&self, event: &Event) {
        if let Some(lists) = &self.lists {
            lists.happened(event);
        }
    }

    /// The coordinator asks for the whole of `list`.
    pub(super) fn list_again(&self, list: &str) {
        if let Some(lists) = &self.lists {
            lists.again(list);
        }
    }
}

/// Asks this worker for its own lists, those of the people who share with it
/// among them where the coordinator knows them (`people`).
fn asker(
    hooks: &Arc<Hooks>,
    people: bool,
) -> impl FnMut(&str, Value) -> Result<Value> + Send + 'static {
    let (hooks, mut client) = (hooks.clone(), None);
    let name = if people {
        WITH_PEOPLE
    } else {
        "coordinator-link"
    };
    move |method, params| {
        if client.as_ref().is_none_or(Client::closed) {
            client = Some(Client::over((hooks.connect)()?, name)?);
        }
        let answer = (client.as_ref().unwrap()).call_timeout(method, params, LISTING_TIME);
        if answer.is_err() {
            client = None;
        }
        answer
    }
}

/// How long a part of a long line waits for the one before it to go, while the
/// link carries much else.
const PART_WAIT: Duration = Duration::from_secs(10);

/// Sends what is new in `rows`. Each part of a long line is queued once the
/// one before it went, so that messages and approvals go between them.
fn send(
    link: &Link,
    teller: &mut Teller,
    rows: &Value,
    sum: bool,
    own: impl Fn(Told) -> Own,
) -> Result<()> {
    let lines = match link.protocol() >= lists::PROTOCOL {
        true => teller.lines(rows, sum),
        // It knows no parts.
        false => teller.line(rows, sum).into_iter().collect(),
    };
    for (at, told) in lines.into_iter().enumerate() {
        let until = Instant::now() + PART_WAIT;
        while at > 0 && link.has_queued() && !link.closed() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        link.send(&Line::Other(own(told)))?;
    }
    Ok(())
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
                if send(link, &mut teller, &answer["agents"], sum, Own::Agents).is_err() {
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

/// After an answer that took so long, a list rests this many times that, so
/// looking has this worker busy a tenth of the time at most.
const REST: u32 = 9;

/// When each of [`LISTS`] is looked at.
#[derive(Default)]
pub(crate) struct Looks {
    state: Mutex<Looking>,
    woken: Condvar,
}

#[derive(Default)]
struct Looking {
    lists: [Look; LISTS.len()],
    ui_offers_version: u64,
    ended: bool,
}

#[derive(Default)]
struct Look {
    /// It may be another by now.
    changed: bool,
    /// The coordinator asked for the whole list.
    whole: bool,
    /// When its last look ended, and how long that took.
    last: Option<(Instant, Duration)>,
    /// It gave no list.
    failed: bool,
}

impl Look {
    /// When it is looked at next.
    fn due(&self, least: Duration, now: Instant) -> Instant {
        let Some((at, took)) = self.last else {
            return now;
        };
        if self.failed {
            return at + took.max(RETRY);
        }
        let rest = took * REST;
        match self.changed || self.whole {
            true => at + least.max(rest),
            false => at + agents::sum_every().max(rest),
        }
    }
}

impl Looks {
    fn lock(&self) -> MutexGuard<'_, Looking> {
        (self.state.lock()).unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn happened(&self, event: &Event) {
        let mut state = self.lock();
        let topic = event.topic();
        let ui_changed = if matches!(event, Event::Ui { .. }) {
            let now = vendetta_plugins::ui::offers_version();
            let changed = now != state.ui_offers_version;
            if changed {
                state.ui_offers_version = now;
            }
            changed
        } else {
            true
        };
        let mut woke = false;
        for (list, look) in LISTS.iter().zip(&mut state.lists) {
            if list.method == "plugin_offers" && matches!(event, Event::Ui { .. }) && !ui_changed {
                continue;
            }
            if list.events.contains(&topic) {
                look.changed = true;
                woke = true;
            }
        }
        if woke {
            self.woken.notify_all();
        }
    }

    pub(crate) fn again(&self, method: &str) {
        let mut state = self.lock();
        for (list, look) in LISTS.iter().zip(&mut state.lists) {
            look.whole |= list.method == method;
        }
        self.woken.notify_all();
    }

    pub(crate) fn end(&self) {
        self.lock().ended = true;
        self.woken.notify_all();
    }

    /// Waits for the list due next: which, and whether it is to be told whole.
    fn next(&self) -> Option<(usize, bool)> {
        let mut state = self.lock();
        loop {
            if state.ended {
                return None;
            }
            let now = Instant::now();
            let due = LISTS.iter().zip(&state.lists).enumerate();
            // The one waiting longest first, so none is starved.
            let (at, next) = due
                .map(|(next, (list, look))| (look.due(list.least, now), next))
                .min()
                .expect("there are lists");
            if at <= now {
                let look = &mut state.lists[next];
                look.changed = false;
                return Some((next, std::mem::take(&mut look.whole)));
            }
            let woken = self.woken.wait_timeout(state, at - now);
            state = woken.unwrap_or_else(|poisoned| poisoned.into_inner()).0;
        }
    }

    /// One that `failed` is looked at again soon, though nothing changes.
    fn looked(&self, at: usize, took: Duration, failed: bool) {
        let look = &mut self.lock().lists[at];
        look.failed = failed;
        look.last = Some((Instant::now(), took));
    }
}

/// Sends what is new in this worker's [`LISTS`] over `link` until it ends or
/// `looks` does. A list looked at though nothing said that it changed tells its
/// sum, which is how the coordinator knows that it is still right.
pub(crate) fn tell_lists(
    link: &Link,
    looks: &Looks,
    ask: &mut dyn FnMut(&str, Value) -> Result<Value>,
) {
    let mut tellers: Vec<_> = LISTS
        .iter()
        .map(|_| (Teller::default(), Instant::now(), false))
        .collect();
    while let Some((at, whole)) = looks.next() {
        let (list, (teller, summed, failing)) = (&LISTS[at], &mut tellers[at]);
        // Once the worker begins stopping, its plugins end before its link does: never overwrite
        // the coordinator's last known `plugin_offers` with an empty list.
        if list.method == "plugin_offers" && crate::control::server::stopping() {
            looks.looked(at, Duration::ZERO, false);
            continue;
        }
        if whole {
            teller.again();
        }
        let began = Instant::now();
        let answer = ask(list.method, list.arguments());
        // Just started, it may not know all its agents yet, as in `tell`.
        let partial = matches!(&answer, Ok(answer) if answer["partial"] == true);
        looks.looked(at, began.elapsed(), partial || answer.is_err());
        if link.closed() {
            return;
        }
        let answer = match answer {
            Ok(_) if partial => continue,
            Ok(answer) => answer,
            Err(error) => {
                if !std::mem::replace(failing, true) {
                    eprintln!("Coordinator link: this worker's {}: {error:#}", list.method);
                }
                continue;
            }
        };
        *failing = false;
        let sum = summed.elapsed() >= agents::sum_every();
        if sum {
            // Before the look: the next, a sum's time after it, tells one again.
            *summed = began;
        }
        if list.method == "plugin_offers" && crate::control::server::stopping() {
            continue;
        }
        let own = |told| Own::List {
            list: list.method.to_owned(),
            told,
        };
        if send(link, teller, &list.rows(answer), sum, own).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_else_is_said_goes_between_the_parts_of_a_long_list() {
        let accept = Box::new(|| anyhow::bail!("not asked"));
        let (link, lines) = Link::new(vendetta_link::Side::Dialer, accept, Box::new(|_| {}));
        let rows: Vec<_> = (0..50)
            .map(|n| json!({"process_key": n.to_string(), "title": "x".repeat(8000)}))
            .collect();
        let telling = {
            let link = link.clone();
            vendetta_instance::spawn(move || {
                send(
                    &link,
                    &mut Teller::default(),
                    &json!(rows),
                    true,
                    Own::Agents,
                )
            })
        };
        let next = || {
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                if let Some(line) = lines.try_recv() {
                    return Line::parse(&line).unwrap();
                }
                assert!(Instant::now() < until, "nothing is sent");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        assert!(matches!(next(), Line::Other(Own::Agents(told)) if told.more));
        // Whatever part is queued now, this comes right after it.
        link.send(&Line::Other(Own::Ping)).unwrap();
        let mut before = 0;
        while !matches!(next(), Line::Other(Own::Ping)) {
            before += 1;
        }
        assert!(before <= 1, "{before} parts went first");
        while !matches!(next(), Line::Other(Own::Agents(told)) if !told.more) {}
        telling.join().unwrap().unwrap();
    }

    #[test]
    fn a_list_that_could_not_be_read_is_looked_at_again_soon() {
        let (now, mut look) = (Instant::now(), Look::default());
        look.last = Some((now, Duration::from_millis(1)));
        look.failed = true;
        assert_eq!(look.due(Duration::from_millis(500), now), now + RETRY);
        look.failed = false;
        assert!(look.due(Duration::from_millis(500), now) > now + RETRY);
    }
}
