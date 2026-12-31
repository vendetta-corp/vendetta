//! Keeps group chats on this worker while it is joined to no coordinator, with its own agents and
//! those of its sandboxes. `vendetta-group-host` does the keeping; here is what it needs of the
//! worker: the message log, calls to the members through this worker's own control, and what
//! happens to their agents. With `[features] groups` off nothing of it runs.

use super::{
    group_members,
    handle::{self, SharedScan},
    message_log,
};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::Duration,
};
use vendetta_group_host::{Alert, Groups, Home};
use vendetta_message_log::Log;
use vendetta_protocol::Event;

/// How many calls run at once, those among them whose keeper waits no more.
const CALLS: usize = 8;
/// All members' calls go to one worker, this one.
const LINE: &str = "";
/// How long the agents' listings are still held after the last group waits, when none comes.
const LISTINGS_HELD: Duration = Duration::from_secs(10);

vendetta_instance::instance_local! {
    static KEPT: OnceLock<Arc<Groups<Here>>> = const { OnceLock::new() };
}

/// The groups kept here; none while they are switched off.
pub fn kept() -> Option<Arc<Groups<Here>>> {
    KEPT.get().cloned()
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
    running: Arc<AtomicUsize>,
}

impl Here {
    pub fn new(
        tmux_socket: PathBuf,
        scans: SharedScan,
        publish: Box<dyn Fn(&Event) + Send + Sync>,
        tell: Box<dyn Fn(Alert) + Send + Sync>,
    ) -> Self {
        Self {
            tmux_socket,
            scans,
            publish,
            tell,
            running: Arc::default(),
        }
    }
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

    fn ask(
        &self,
        _line: &str,
        method: &'static str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, String> {
        if self.running.fetch_add(1, Ordering::SeqCst) >= CALLS {
            self.running.fetch_sub(1, Ordering::SeqCst);
            return Err("too many calls wait for an answer".into());
        }
        let (answer, came) = mpsc::channel();
        let (socket, scans) = (self.tmux_socket.clone(), self.scans.clone());
        let running = self.running.clone();
        let call = move || {
            let called = call(socket, scans, method, params);
            running.fetch_sub(1, Ordering::SeqCst);
            let _ = answer.send(called);
        };
        let made = vendetta_instance::Builder::new()
            .name("group-member".into())
            .spawn(call);
        if let Err(error) = made {
            self.running.fetch_sub(1, Ordering::SeqCst);
            return Err(error.to_string());
        }
        came.recv_timeout(limit)
            .unwrap_or_else(|_| Err("no answer in time".into()))
    }

    fn changed(&self) {
        (self.publish)(&Event::Groups);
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
        }
        *followed = Some(now);
    }
}

fn call(socket: PathBuf, scans: SharedScan, method: &str, params: Value) -> Result<Value, String> {
    let open = handle::Open {
        scans: Some(scans),
        ..handle::Open::default()
    };
    crate::terminals::terminal::open(Some(socket))
        .and_then(|terminals| handle::open(terminals, open).call(method, params))
        .map_err(|error| format!("{error:#}"))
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
