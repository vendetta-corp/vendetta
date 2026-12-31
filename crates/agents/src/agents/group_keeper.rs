//! Keeps group chats on this worker while it is joined to no coordinator, with its own agents and
//! those of its sandboxes. `vendetta-group-host` does the keeping; here is what it needs of the
//! worker: the message log, calls to the members through this worker's own control, and what
//! happens to their agents. With `[features] groups` off nothing of it runs.

use super::{
    group_link, group_members,
    handle::{self, SharedScan},
    message_log,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};
use vendetta_group_host::{Alert, Bringer, Groups, Home, Joined, Retry};
use vendetta_message_log::Log;
use vendetta_protocol::{
    Event,
    rpc::{
        coordinator::PEOPLE_PROTOCOL,
        group_people::{WorkersPeople, WorkersPerson},
    },
};

/// All members' calls go to one worker, this one.
pub(super) const LINE: &str = "";
/// How long the agents' listings are still held after the last group waits, when none comes.
const LISTINGS_HELD: Duration = Duration::from_secs(10);

vendetta_instance::instance_local! {
    static KEPT: OnceLock<Arc<Groups<Here>>> = const { OnceLock::new() };
}
vendetta_instance::instance_local! {
    static BEGUN: AtomicBool = const { AtomicBool::new(false) };
}

/// The groups kept here; none while they are switched off.
pub fn kept() -> Option<Arc<Groups<Here>>> {
    KEPT.get().cloned()
}

/// This worker keeps groups: until it does, whoever asks hears that it is starting.
pub fn begin() {
    BEGUN.store(true, Ordering::Release);
}

/// Whether the groups are switched on and not kept yet.
pub fn is_starting() -> bool {
    BEGUN.load(Ordering::Acquire) && KEPT.get().is_none()
}

/// Where the files of the groups kept here are.
fn folder() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("groups")
}

/// This worker, as the keeper of groups.
pub struct Here {
    pub tmux_socket: PathBuf,
    pub scans: SharedScan,
    pub publish: Box<dyn Fn(&Event) + Send + Sync>,
    pub tell: Box<dyn Fn(Alert) + Send + Sync>,
    /// All people of this worker, from its registry as it is now.
    pub people: Box<dyn Fn() -> anyhow::Result<Vec<WorkersPerson>> + Send + Sync>,
}

impl Home for Here {
    /// Its members have another keeper while it is joined to a coordinator.
    fn keeps(&self) -> bool {
        !vendetta_base::enrollment::enrolled()
    }

    fn log(&self) -> Option<Arc<Mutex<Log>>> {
        message_log::opened_log()
    }

    fn wrote(&self) {
        message_log::wake();
    }

    fn line(&self, _agent: &str) -> String {
        LINE.to_owned()
    }

    fn listed_as(&self, agent: &str) -> String {
        agent.to_owned()
    }

    fn is_made(&self, _line: &str) -> bool {
        false
    }

    fn has_people(&self, line: &str) -> bool {
        line == LINE
    }

    fn has_left(&self, _line: &str) -> bool {
        false
    }

    fn ask(&self, _line: &str, method: &'static str, params: Value) -> Result<Value, String> {
        let open = handle::Open {
            scans: Some(self.scans.clone()),
            ..handle::Open::default()
        };
        crate::terminals::terminal::open(Some(self.tmux_socket.clone()))
            .and_then(|terminals| handle::open(terminals, open).call(method, params))
            .map_err(|error| format!("{error:#}"))
    }

    fn changed(&self) {
        (self.publish)(&Event::Groups);
        // One that was made while this worker joined goes over too.
        if !self.keeps() {
            bring();
        }
    }

    fn alert(&self, alert: Alert) {
        (self.tell)(alert);
    }
}

vendetta_instance::instance_local! {
    /// Who kept the groups that agents here are in, once their memberships followed that.
    static FOLLOWED: Mutex<Option<Option<String>>> = const { Mutex::new(None) };
}

/// Has the memberships here follow who may keep them now: the coordinator that this worker is
/// joined to, or none. Those of a coordinator it left end, and what waited for them is cancelled.
/// The groups whose files are here have this worker for keeper again, and go on once it is joined
/// to no coordinator. Asked at every look at the enrollment, it does something only once that
/// changed, and again until it is done.
pub fn follow_keeper() {
    let now = vendetta_base::enrollment::enrolled_id();
    if now.is_none() && vendetta_base::enrollment::enrolled() {
        // Its file can't be read just now.
        return;
    }
    let mut followed = FOLLOWED.lock().unwrap_or_else(|poison| poison.into_inner());
    if followed.as_ref() == Some(&now) {
        return;
    }
    let left = |known: &group_members::Membership| known.keeper.is_some() && known.keeper != now;
    let follow = || -> anyhow::Result<()> {
        let here = vendetta_group_host::kept_in(&folder())?;
        for known in group_members::checked()?.members.iter() {
            if left(known) && here.contains(&known.group) {
                group_members::change_keeper(&known.group, None)?;
            }
        }
        group_members::end(left)
    };
    if follow().is_ok() {
        if now.is_none()
            && let Some(groups) = kept()
        {
            groups.connected(LINE);
            people_changed();
        }
        *followed = Some(now);
    }
}

vendetta_instance::instance_local! {
    static BRING: OnceLock<Sender<()>> = const { OnceLock::new() };
}

/// Has the groups that are here still go to the coordinator that this worker is joined to: its
/// link came up, or went.
pub fn bring() {
    if let Some(bring) = BRING.get() {
        let _ = bring.send(());
    }
}

/// Someone was added to this worker's people, or removed: whoever keeps the groups is told.
pub fn people_changed() {
    bring();
}

/// Tells the keeper which people this worker has, so that nobody else of it is in a group. False
/// when that is to be told again; without a link it is told once that is up.
fn tell_people(groups: &Groups<Here>) -> bool {
    let as_of_ms = vendetta_protocol::now_ms_i64();
    let people = match (groups.home().people)() {
        Ok(people) => people,
        Err(error) => {
            eprintln!("The groups are not told of this computer's people: {error:#}");
            return false;
        }
    };
    if groups.home().keeps() {
        return groups.people_are(LINE, &people, as_of_ms);
    }
    vendetta_base::link::link().is_none()
        || match group_link::people(&WorkersPeople { people, as_of_ms }) {
            Ok(()) => true,
            // It keeps no groups, or none with people, until it starts anew and the link with it.
            Err(error) => error.to_string().starts_with("group_off:"),
        }
}

/// The pause until it is told again, longer each time; none once it was `told`.
fn tell_again(told: bool, retry: &mut Retry) -> Option<Duration> {
    if told {
        retry.went_well();
        return None;
    }
    let now = Instant::now();
    Some(retry.after(now) - now)
}

/// Which groups here are not over yet while this worker is joined as `worker`, and whether each is
/// noted as handed over. Read from their folder: they are there with groups switched off too.
pub fn not_over(worker: &str) -> std::io::Result<HashMap<String, bool>> {
    vendetta_group_host::not_over_in(&folder(), worker)
}

/// The coordinator, for the groups that go there.
struct Coordinator;

impl Joined for Coordinator {
    fn reached(&self) -> Option<String> {
        vendetta_base::link::link()?;
        vendetta_base::enrollment::enrolled_id()
    }

    fn ask(&self, method: &'static str, params: Value) -> Result<Value, String> {
        group_link::bring(method, params).map_err(|error| format!("{error:#}"))
    }

    fn takes_people(&self) -> bool {
        vendetta_base::link::link().is_some_and(|link| link.protocol() >= PEOPLE_PROTOCOL)
    }

    fn hand_members(&self, group: &str, worker: &str) -> Result<(), String> {
        let followed = FOLLOWED.lock().unwrap_or_else(|poison| poison.into_inner());
        // Else nothing would take them back once this worker left.
        if followed.as_ref() != Some(&Some(worker.to_owned())) {
            return Err("this worker left that coordinator".into());
        }
        group_members::change_keeper(group, Some(worker)).map_err(|error| format!("{error:#}"))
    }

    fn end_members(&self, group: &str) -> Result<(), String> {
        group_members::end(|known| known.group == group).map_err(|error| format!("{error:#}"))
    }
}

/// Brings the groups over whenever that can go on, on a thread of its own.
fn start_bringing(groups: Arc<Groups<Here>>) -> std::io::Result<()> {
    let (bring, woken) = channel();
    let _ = BRING.set(bring);
    vendetta_instance::Builder::new()
        .name("group-joining".into())
        .spawn(move || {
            let mut bringer = Bringer::new(Coordinator);
            let mut retry = Retry::default();
            while !vendetta_instance::ended() {
                let rests = bringer.pass(&groups);
                // Behind the groups that went over, which have people too.
                let again = tell_again(tell_people(&groups), &mut retry);
                let went = match rests.into_iter().chain(again).min() {
                    Some(rest) => woken.recv_timeout(rest),
                    None => woken.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                if went == Err(RecvTimeoutError::Disconnected) {
                    return;
                }
                while woken.try_recv().is_ok() {}
            }
        })
        .map(drop)
}

/// Has the groups go on; `watch` gives the worker's own listings of its agents, as they change. The
/// worker looks for changes as long as they are held, so they are only while a group waits.
pub fn start(
    here: Here,
    watch: impl Fn() -> Receiver<Arc<Vec<Value>>> + Send + 'static,
) -> std::io::Result<()> {
    let groups = Groups::start(here, folder())?;
    let _ = KEPT.set(groups.clone());
    // The log may have opened in between.
    groups.log_opened();
    groups.connected(LINE);
    start_bringing(groups.clone())?;
    vendetta_instance::Builder::new()
        .name("group-listings".into())
        .spawn(move || {
            while !vendetta_instance::ended() {
                groups.rest_until_waits();
                let listings = watch();
                while groups.waits() {
                    match listings.recv_timeout(LISTINGS_HELD) {
                        Ok(listing) => groups.listed(LINE, &listing),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_told_again_after_longer_pauses_until_it_is_done() {
        let mut retry = Retry::default();
        let first = tell_again(false, &mut retry).unwrap();
        assert!(tell_again(false, &mut retry).unwrap() > first);
        assert_eq!(tell_again(true, &mut retry), None);
        assert_eq!(tell_again(false, &mut retry), Some(first));
    }
}
