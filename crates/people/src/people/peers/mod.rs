//! People and shares on this host (docs/protocol.md, "People and
//! shares"). Each worker serves one Unix socket per person it knows, which
//! names the caller, answers other people's workers a fixed set of calls about what it shares
//! with them (`serve`), links to theirs (`link`), and lists what they share
//! beside its own (`route`); `log` reads shared chats from the sharer's message log. `shares` is what this person shares; `identity`
//! is who is who.

pub mod groups;
pub mod identity;
pub mod link;
pub mod log;
pub mod notes;
pub mod route;
pub mod serve;
pub mod shares;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, atomic::AtomicBool, mpsc::Receiver},
};
use vendetta_protocol::{Event, Topic};

/// Registers for the worker's events: the queue, and the flag its
/// publisher sets when it overflowed.
pub type Subscribe = Arc<dyn Fn(Vec<Topic>) -> (Receiver<Event>, Arc<AtomicBool>) + Send + Sync>;
pub(super) type Publish = Arc<dyn Fn(&Event) + Send + Sync>;

/// What the worker gives this module.
#[derive(Clone)]
pub struct Context {
    pub tmux_socket: PathBuf,
    pub subscribe: Subscribe,
    pub publish: Publish,
    pub prompts: Arc<Mutex<vendetta_agents::agents::prompts::Prompts>>,
    pub scans: vendetta_agents::agents::handle::SharedScan,
}

/// The worker's people: its directory, and its links to the others.
pub struct Peers {
    pub(super) context: Context,
    pub(super) state: PathBuf,
    directory: Mutex<identity::Directory>,
    pub links: link::Links,
    listeners: serve::Listeners,
    admitted: Mutex<Option<Arc<Mutex<serve::Admitted>>>>,
}

vendetta_instance::instance_local! {
    static PEERS: OnceLock<Arc<Peers>> = OnceLock::new();
}

/// The worker's people, in the worker's process once started.
pub fn peers() -> Option<Arc<Peers>> {
    PEERS.get().cloned()
}

impl Peers {
    pub fn directory(&self) -> identity::Directory {
        self.directory.lock().unwrap().clone()
    }

    /// Takes a directory the admin's link sent: an instance's only source of
    /// people other than the admin.
    pub(super) fn take_directory(self: &Arc<Self>, sent: Vec<identity::Person>) {
        if identity::save_sent(&self.state, &sent).is_err() {
            eprintln!("People from the admin not saved");
        }
        self.reload();
    }

    /// Reads the directory again (the registry or the admin's last), and
    /// links anyone new.
    pub(super) fn reload(self: &Arc<Self>) {
        let display = display_name_setting();
        match identity::directory(&self.state, display.as_deref()) {
            Ok(directory) => {
                let changed = *self.directory.lock().unwrap() != directory;
                // Someone removed shares nothing any more.
                let known: Vec<String> = directory
                    .people
                    .iter()
                    .map(|person| person.name.clone())
                    .collect();
                let pruned =
                    shares::update(|store| Ok(store.retain(|share| known.contains(&share.person))))
                        .unwrap_or(false);
                if pruned {
                    (self.context.publish)(&Event::Shares);
                }
                *self.directory.lock().unwrap() = directory;
                if changed {
                    (self.context.publish)(&Event::People);
                    vendetta_agents::agents::group_keeper::people_changed();
                    serve::resync(self);
                    self.links.sync(self);
                }
            }
            Err(error) => eprintln!("People not read: {error:#}"),
        }
    }
}

/// `[instances] display_name`, the admin's own, from the configuration.
fn display_name_setting() -> Option<String> {
    let path = vendetta_base::config::running().map(std::path::Path::to_path_buf);
    let config = vendetta_base::config::Config::load(path).ok()?;
    config.instances.display_name
}

/// Starts listening and linking. Inside a sandbox there are no people.
pub fn start(context: Context) -> Option<Arc<Peers>> {
    if vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV).is_some() {
        return None;
    }
    let state = vendetta_protocol_rt::state_directory();
    let display = display_name_setting();
    let directory = match identity::directory(&state, display.as_deref()) {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!("People unavailable: {error:#}");
            return None;
        }
    };
    let peers = Arc::new(Peers {
        context,
        state,
        directory: Mutex::new(directory),
        links: link::Links::default(),
        listeners: serve::Listeners::default(),
        admitted: Mutex::new(None),
    });
    if PEERS.set(peers.clone()).is_err() {
        return PEERS.get().cloned();
    }
    if let Err(error) = serve::listen(peers.clone()) {
        eprintln!("Link sockets unavailable: {error:#}");
    }
    peers.links.sync(&peers);
    link::supervise(peers.clone());
    Some(peers)
}
