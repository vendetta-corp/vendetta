//! Keeps group chats on this worker while it is joined to no coordinator, with its own agents and
//! those of its sandboxes. `vendetta-group-host` does the keeping; here is what it needs of the
//! worker: the message log, calls to the members through this worker's own control, and what
//! happens to their agents. With `[features] groups` off nothing of it runs.

use super::{
    handle::{self, SharedScan},
    message_log,
};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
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
        // Its members have another keeper then.
        if vendetta_base::enrollment::enrolled() {
            return Err("this worker is joined to a coordinator".into());
        }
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
    let folder = vendetta_protocol_rt::state_directory().join("groups");
    let groups = Groups::start(here, folder)?;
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
