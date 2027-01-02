//! A linked worker's session once welcome: its link parked between passes
//! ([`vendetta_base::park`]), woken by its socket, a line queued for it, or
//! its next tick, and run a pass at a time on the link pool
//! ([`vendetta_base::link::Driver`]); its channels read on the link pool and
//! their calls answered on the call pool ([`vendetta_base::link::Calls`]).

use super::{
    Line, Own,
    serve::{Coordinator, FOLDERS, Slot, SuspendedPipeEntry, TICK, prepare, send},
};
use anyhow::{Context, Result, bail};
use std::{
    net::TcpStream,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::Arc,
    time::{Duration, Instant},
};
use tungstenite::WebSocket;
use vendetta_base::settings::placement::{Ons, Rule};
use vendetta_base::{
    link::{Driver, Handler, Lines, Link, Pass},
    park::{self, Connection},
};
use vendetta_protocol::{
    Event,
    rpc::coordinator::{LEASES_PROTOCOL, LINK_PROTOCOL},
    secrets::Changed,
};

/// Passes one turn on the pool runs at most while messages keep coming;
/// past them the link is due at once, behind the jobs already waiting.
const PASSES: usize = 64;

/// The next tick: every link's on one clock, so a round of ticks wakes
/// one pool thread for them all ([`park::Park`] serves those due together).
fn next_tick() -> Instant {
    static CLOCK: std::sync::OnceLock<(Instant, Duration)> = std::sync::OnceLock::new();
    // Shorter only where a test says so, not with its time scale: every link pays for it.
    let (epoch, tick) = *CLOCK.get_or_init(|| {
        let tick = vendetta_protocol::deadline("COORDINATOR_TICK", TICK);
        (Instant::now(), tick.clamp(Duration::from_millis(1), TICK))
    });
    let ticks = epoch.elapsed().as_nanos() / tick.as_nanos() + 1;
    epoch + tick * u32::try_from(ticks).unwrap_or(u32::MAX)
}

/// A linked worker's session, parked between passes.
pub(super) struct Session {
    /// Watched by the park, with the link's wake ([`Connection::wake`]).
    socket: WebSocket<TcpStream>,
    driver: Driver,
    link: Arc<Link>,
    lines: Lines,
    at: At,
    told: Told,
    /// The last pass read a message: more may be buffered past the socket.
    busy: bool,
    /// The socket is watched for room to write: its peer has not read
    /// what is queued.
    writing: bool,
    /// When it ticks next while nothing comes.
    next: Instant,
    result: Result<()>,
    /// Its place among the worker connections, held until it ends.
    slot: Slot,
}

/// Whose session it is.
struct At {
    coordinator: Arc<Coordinator>,
    id: String,
    name: String,
    session: u64,
    moves: bool,
    /// The link protocol it speaks.
    protocol: u32,
    /// It hears of the proxies' holders.
    holds: bool,
}

/// What this worker was last told on its link.
struct Told {
    leases: u64,
    /// The shared stores' versions: none yet.
    shared: [Option<u64>; 4],
    deletions: Option<u64>,
    homes: Option<u64>,
    /// The shared settings' version, and its tags they were picked by.
    settings: Option<(u64, Vec<String>)>,
    installs: Option<u64>,
    schedules: u64,
    credentials: u64,
    /// Its own link changed the list: it asks once linked, not again for that.
    workers: u64,
    master: Option<vendetta_protocol::rpc::coordinator::MasterWorker>,
    folders: super::proxies::Sent,
    folders_at: Instant,
    /// What it was last told is offered, and the targets' version it heard of
    /// while it serves a proxy.
    proxies: vendetta_protocol::rpc::coordinator::Proxies,
    watched: Option<(std::collections::BTreeSet<String>, u64)>,
}

impl Session {
    /// Welcomes worker `id`, linked as `session`, and starts its link; none
    /// when that failed, the link ended.
    pub(super) fn start(
        mut socket: WebSocket<TcpStream>,
        coordinator: &Arc<Coordinator>,
        id: &str,
        name: &str,
        session: u64,
        peer_protocol: u32,
        slot: Slot,
    ) -> Option<Self> {
        let master_told = coordinator.master.resolve(&coordinator.registry);
        let holds = peer_protocol >= vendetta_protocol::rpc::coordinator::HOLDERS_PROTOCOL;
        let mut proxies = super::proxies::offered(coordinator, id);
        // An older worker reads no field it doesn't know.
        if !holds {
            proxies.away.clear();
        }
        let welcome = Line::Other(Own::Welcome {
            worker_id: id.to_owned(),
            build: coordinator.registry.build().clone(),
            master: master_told.clone(),
            proxies: proxies.clone(),
            protocol: (peer_protocol >= 7).then_some(LINK_PROTOCOL),
        });
        if let Err(error) = send(&mut socket, &welcome) {
            super::serve::ended(&mut socket, coordinator, id, session);
            eprintln!("Coordinator: a worker's link: {error:#}");
            return None;
        }
        let accept = {
            let calls = coordinator.calls.clone();
            let handle: Arc<Handler> = {
                let (coordinator, id) = (Arc::downgrade(coordinator), id.to_owned());
                Arc::new(move |method: &str, params| {
                    let coordinator = coordinator
                        .upgrade()
                        .context("The coordinator is stopping")?;
                    super::serve::worker_call(&coordinator, &id, method, params)
                })
            };
            Box::new(move || -> Result<UnixStream> {
                let (near, far) = UnixStream::pair()?;
                calls.serve(far, handle.clone())?;
                Ok(near)
            })
        };
        let on_event = {
            let (coordinator, id) = (Arc::downgrade(coordinator), id.to_owned());
            Box::new(move |event| {
                if let Some(coordinator) = coordinator.upgrade() {
                    // Its proxy targets may have changed: the proxies ask again.
                    if matches!(event, Event::ProxyTargets | Event::Sandboxes) {
                        coordinator.proxy_targets.changed();
                    }
                    // Of its lists the others hear once they are here (`Own::List`).
                    if !super::joined::Joined::tells(&event) {
                        coordinator.router.event(&id, event.clone());
                    }
                    super::app::heard(&coordinator, &id, &event);
                }
            })
        };
        let (link, lines) =
            vendetta_base::link::Link::new(vendetta_link::Side::Listener, accept, on_event);
        link.agreed(peer_protocol);
        {
            let mut active = coordinator.active_sessions.lock().unwrap();
            active.0 += 1;
            *active.1.entry(id.to_owned()).or_insert(0) += 1;
        }
        let told = Told {
            leases: 0,
            shared: [None; 4],
            deletions: None,
            homes: None,
            settings: None,
            installs: None,
            schedules: 0,
            credentials: 0,
            workers: coordinator.registry.version(),
            master: master_told,
            folders: super::proxies::Sent::default(),
            folders_at: Instant::now() - FOLDERS,
            proxies,
            watched: None,
        };
        coordinator.joined.linked(id, &link);
        coordinator.router.add(id, name, link.clone());
        super::proxies::linked(coordinator, id);
        coordinator.deletions.linked(id);
        let moves = peer_protocol >= vendetta_protocol::rpc::coordinator::MOVES_PROTOCOL;
        if let Err(error) = coordinator.homes.linked(id, moves) {
            eprintln!("Coordinator: {name}'s link: {error:#}");
        }
        super::groups::linked(coordinator, id);
        // Every other worker rereads: this one's agents joined the fleet, and
        // its notes are news from here on.
        for event in [
            Event::Agents,
            Event::History,
            Event::Sandboxes,
            Event::ProjectFiles,
            Event::Notes,
            Event::Prompts,
            Event::Secrets {
                changed: vec![Changed::Requests],
            },
        ] {
            coordinator.router.event(id, event);
        }
        // The app and ntfy read again, this one's too.
        super::app::links_changed(coordinator);
        coordinator.app_waits.end();
        let at = At {
            coordinator: coordinator.clone(),
            id: id.to_owned(),
            name: name.to_owned(),
            session,
            moves,
            protocol: peer_protocol,
            holds,
        };
        let mut session = Self {
            socket,
            driver: Driver::new(),
            link,
            lines,
            at,
            told,
            // A first pass reads at once: the worker may have spoken already.
            busy: true,
            writing: false,
            next: Instant::now(),
            result: Ok(()),
            slot,
        };
        // From here its end ([`Connection::end`]) undoes what it started.
        // Never blocking: a pass reads until the socket has no more and
        // waits on nothing, as a write the worker does not read yet waits in
        // the socket's buffer for room ([`Pass::Wait`]'s `write`).
        let ready = prepare(session.socket.get_ref())
            .and_then(|()| Ok(session.socket.get_ref().set_nonblocking(true)?));
        if let Err(error) = ready {
            session.result = Err(error);
            session.end();
            return None;
        }
        Some(session)
    }
}

impl Connection for Session {
    fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.socket.get_ref().as_fd()
    }

    fn wake(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        Some(self.link.wake_fd())
    }

    fn writing(&self) -> bool {
        self.writing
    }

    fn serve(&mut self) -> bool {
        let Self {
            socket,
            driver,
            link,
            lines,
            at,
            told,
            ..
        } = self;
        for _ in 0..PASSES {
            let readable = self.busy || park::readable_now(socket.get_ref().as_fd());
            let pass = driver.pass(
                socket,
                link,
                lines,
                readable,
                &mut |own| at.own(link, own),
                &mut || told.tick(at, link),
            );
            match pass {
                Ok(Pass::Busy) => self.busy = true,
                // What the pass queued (a pong, what its tick told) goes
                // out at once, as the loop on a thread of its own sends it.
                Ok(Pass::Wait { write: false }) if link.has_queued() => self.busy = false,
                Ok(Pass::Wait { write }) => {
                    self.busy = false;
                    self.next = next_tick();
                    self.writing = write;
                    return true;
                }
                Ok(Pass::Ended) => return false,
                Err(error) => {
                    self.result = Err(error);
                    return false;
                }
            }
        }
        true
    }

    fn idle(&mut self) {}

    const QUICK: bool = true;

    /// Lines queued for the worker, while it sent nothing and no tick is
    /// due, go out on the poller: a fan-out's requests cost no hand-off.
    /// Its socket never blocks.
    fn quick(&mut self) -> Option<bool> {
        if self.busy
            || Instant::now() >= self.next
            || park::readable_now(self.socket.get_ref().as_fd())
        {
            return None;
        }
        match self.driver.send(&mut self.socket, &self.link, &self.lines) {
            Ok(Some(write)) => {
                self.writing = write;
                Some(true)
            }
            Ok(None) => None,
            Err(error) => {
                self.result = Err(error);
                Some(false)
            }
        }
    }

    fn due(&self) -> Option<Instant> {
        Some(if self.busy { Instant::now() } else { self.next })
    }

    fn end(self) {
        let Self {
            mut socket,
            link,
            at,
            result,
            slot,
            ..
        } = self;
        // Its last words wait, briefly, as the link's writes did ([`prepare`]).
        let _ = socket.get_ref().set_nonblocking(false);
        let suspended = link.suspend();
        let At {
            coordinator,
            id,
            session,
            ..
        } = at;
        if !suspended.is_empty() && coordinator.registry.holds(&id, session) {
            let expires = Instant::now() + super::serve::suspend_ttl();
            let mut map = coordinator.suspended_pipes.lock().unwrap();
            map.retain(|_, entry| entry.expires > Instant::now());
            for pipe in suspended {
                let key = (id.clone(), pipe.id.clone());
                map.insert(key, SuspendedPipeEntry { pipe, expires });
            }
        }
        coordinator.pipe_ready.notify_all();
        coordinator.router.remove(&id, &link);
        coordinator.joined.left(&id, &link);
        coordinator.auto.left(&id, session);
        coordinator.proxy_targets.changed();
        // And again: its agents and project files left the fleet.
        for event in [
            Event::Agents,
            Event::History,
            Event::Sandboxes,
            Event::ProjectFiles,
            Event::Services,
        ] {
            coordinator.router.event(&id, event);
        }
        for plugin in coordinator.joined.offered_plugins(&id) {
            coordinator.router.event(&id, Event::Ui { plugin });
        }
        super::app::links_changed(&coordinator);
        {
            let mut active = coordinator.active_sessions.lock().unwrap();
            active.0 = active.0.saturating_sub(1);
            if let Some(count) = active.1.get_mut(&id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    active.1.remove(&id);
                }
            }
        }
        coordinator.pipe_ready.notify_all();
        super::serve::ended(&mut socket, &coordinator, &id, session);
        if let Err(error) = result {
            eprintln!("Coordinator: a worker's link: {error:#}");
        }
        drop(slot);
    }
}

impl At {
    /// A line of the link's own from the worker.
    fn own(&self, link: &Arc<Link>, own: Own) -> Result<()> {
        let (coordinator, id, name) = (&self.coordinator, self.id.as_str(), &self.name);
        let contained = !coordinator.registry.is_owner_worker(id);
        if contained && super::policy::line(&own) == Some(super::policy::For::Owners) {
            return Ok(());
        }
        match own {
            Own::Paired { devices, web_push } => {
                if let Err(error) =
                    super::plugins::adopt(coordinator, id, &devices, web_push.as_ref())
                {
                    eprintln!("Coordinator: {name}'s devices: {error:#}");
                }
            }
            Own::Agents(told) => {
                if coordinator.router.told(id, name, link, told) != super::agents::News::Nobody {
                    coordinator.subscribers.publish(&Event::Agents);
                }
                super::groups::listed(coordinator, id);
            }
            Own::List { list, told } => {
                let before = (list == "plugin_offers").then(|| coordinator.joined.live_offers(id));
                let news = (coordinator.joined).told((id, name), !contained, link, &list, told);
                if news {
                    if contained && list == "notifications" {
                        pass_on(coordinator, id);
                    }
                    if let Some(before) = before {
                        let after = coordinator.joined.live_offers(id);
                        let (services_changed, ui_plugins) =
                            super::joined::diff_offers(&before, &after);
                        if services_changed {
                            coordinator.router.event(id, Event::Services);
                        }
                        for plugin in &ui_plugins {
                            coordinator.router.event(
                                id,
                                Event::Ui {
                                    plugin: plugin.clone(),
                                },
                            );
                        }
                        super::app::offers_told(coordinator, services_changed, &ui_plugins);
                    } else {
                        coordinator.joined.tell_others(coordinator, id, &list);
                        super::app::list_told(coordinator, &list);
                    }
                }
            }
            Own::Harnesses { harnesses } => coordinator.auto.told(id, self.session, harnesses),
            Own::MasterStart(start) => {
                if let Err(error) = coordinator.registry.master_start(id, self.session, start) {
                    eprintln!("Coordinator: what {name}'s Master starts on: {error:#}");
                }
            }
            Own::PluginsState(plugins) => coordinator.installs.report(id, name, &plugins),
            Own::Reads { reads } => {
                if let Err(error) = super::plugins::take_reads(&reads) {
                    eprintln!("Coordinator: {name}'s read markers: {error:#}");
                }
            }
            // A connection to one of its own proxy targets, never another's.
            Own::HolderFolders {
                plugin,
                epoch,
                folders,
            } => {
                // One granted to another meanwhile says nothing that counts.
                if let Err(error) =
                    super::proxies::holder_folders(coordinator, id, &plugin, epoch, folders)
                {
                    eprintln!("Coordinator: {name}'s folders: {error:#}");
                }
            }
            Own::Connect {
                s,
                target,
                socket,
                id: pipe_id,
            } => match target.strip_prefix("tools:") {
                Some(_) if contained => {
                    link.refuse_pipe(s, "The library is only for the owner's own workers");
                }
                // Another gateway's, this worker's tools plugin asking.
                Some(provider) => super::tools::pipe(coordinator, id, link, s, provider, &socket),
                None => {
                    super::proxies::connect(coordinator, id, link, s, pipe_id, &target, &socket)
                }
            },
            Own::ResumePipe {
                s,
                id: pipe_id,
                rx_written,
                wrote_eof,
            } => match super::serve::take_suspended_pipe(coordinator, id, &pipe_id) {
                Some(entry) => link.resume_accepted(s, entry.pipe, rx_written, wrote_eof),
                None => link.refuse_pipe(s, "Pipe timed out or ended before relink"),
            },
            Own::ResumedPipe {
                s,
                rx_written,
                wrote_eof,
            } => link.finish_resume_open(s, rx_written, wrote_eof),
            other => bail!("Unexpected line from a linked worker: {other:?}"),
        }
        Ok(())
    }
}

impl Told {
    /// What this worker is told on its link: the grants when they change,
    /// its part in a rollout, and the Master's worker. False once the link
    /// is to end.
    fn tick(&mut self, at: &At, link: &Link) -> Result<bool> {
        let (coordinator, id, name) = (&at.coordinator, at.id.as_str(), &at.name);
        // Before anything else: until it hears where its chats live, what waits there stays.
        if self.homes != Some(coordinator.homes.version()) {
            let (version, own) = coordinator.homes.of_worker_for(id, at.moves);
            link.send(&Line::Other(Own::Shared {
                store: vendetta_agents::agents::shared::HOMES.to_owned(),
                version,
                value: serde_json::to_value(own)?,
            }))?;
            self.homes = Some(version);
        }
        // The workers changed, as one linked or its icon: it asks again.
        let workers = coordinator.registry.version();
        if workers != self.workers {
            self.workers = workers;
            link.event(&Event::Workers);
        }
        let leases = coordinator.leases.version();
        if leases != self.leases {
            self.leases = leases;
            link.send(&Line::Other(Own::Leases {
                grants: coordinator.leases.all(),
            }))?;
        }
        // Every schedule, whenever they change: the worker's cache. A
        // contained worker's holds those it runs alone.
        if coordinator.schedules.version() != self.schedules {
            let (version, mut records) = coordinator.schedules.records();
            if !coordinator.registry.is_owner_worker(id) {
                records.retain(|record| {
                    (record.target.as_ref()).is_some_and(|target| target.worker == id)
                });
            }
            self.schedules = version;
            link.send(&Line::Other(Own::Schedules { version, records }))?;
        }
        for own in coordinator.rollouts.take(id) {
            link.send(&Line::Other(own))?;
        }
        let credentials = coordinator.credentials.version();
        // A contained worker is sealed none, so it hears of none to fetch.
        if credentials != self.credentials && coordinator.registry.is_owner_worker(id) {
            self.credentials = credentials;
            link.send(&Line::Other(Own::Credentials {
                versions: coordinator.credentials.versions(),
            }))?;
        }
        // The Master's worker moved: this worker hears it at once.
        let now = coordinator.master.resolve(&coordinator.registry);
        if now != self.master {
            link.send(&Line::Other(Own::Master(now.clone())))?;
            self.master = now;
        }
        // What is offered, and its proxy targets' folders, for it to mirror,
        // when they change.
        if self.folders_at.elapsed() >= FOLDERS {
            self.folders_at = Instant::now();
            let proxies = super::proxies::offered(coordinator, id);
            if at.holds && proxies != self.proxies {
                link.send(&Line::Other(Own::Proxies(proxies.clone())))?;
                self.proxies = proxies;
            }
            if let Some(own) = self.folders.next(coordinator, id) {
                link.send(&Line::Other(own))?;
            }
            // The one that serves a proxy hears when the targets may have changed.
            let serves = (coordinator.leases.held_by(id).iter())
                .any(|grant| super::proxies::HELD.contains(&grant.job.as_str()));
            let watched = serves.then(|| super::proxies::watched(coordinator));
            if watched != self.watched {
                if watched.is_some() {
                    link.event(&Event::ProxyTargets);
                }
                self.watched = watched;
            }
        }
        // The pipes it was serving when its last link ended.
        if link.resumable_pipes() {
            let opened = super::serve::take_opened_pipes(coordinator, id);
            if !opened.is_empty() {
                link.resume_pipes(opened);
            }
        }
        // Teams, mutes, order, and pins, whole, at first and whenever one changes.
        for (index, version) in coordinator.shared.versions().into_iter().enumerate() {
            if self.shared[index] != Some(version) {
                let (store, version, value) = coordinator.shared.whole(index);
                link.send(&Line::Other(Own::Shared {
                    store: store.to_owned(),
                    version,
                    value,
                }))?;
                self.shared[index] = Some(version);
            }
        }
        // The deletions that wait, likewise: the owner's own workers show them.
        if self.deletions != Some(coordinator.deletions.version())
            && coordinator.registry.is_owner_worker(id)
        {
            let (version, value) = super::waiting_deletions::told(coordinator);
            link.send(&Line::Other(Own::Shared {
                store: vendetta_agents::agents::shared::DELETIONS.to_owned(),
                version,
                value: serde_json::to_value(value)?,
            }))?;
            self.deletions = Some(version);
        }
        // The shared settings that select it and the placement rules, at first
        // and on each change of them or of its tags.
        let Some(record) = coordinator.registry.record(id) else {
            return Ok(false);
        };
        // A host a worker made keeps those it joined with: it picks no others.
        let said = (!record.made())
            .then(|| coordinator.projects.tags(id))
            .flatten();

        let now = (coordinator.settings.version(), said.unwrap_or(record.tags));
        if self.settings.as_ref() != Some(&now) {
            let held = coordinator.settings.held_for(name, &record.os, &now.1);
            self.settings = Some((held.version, now.1));
            link.send(&Line::Other(Own::SharedSettings {
                version: held.version,
                name: name.to_owned(),
                entries: held.entries,
                placement: rules_for(held.placement, at.protocol),
            }))?;
        }
        // Plugins installed where enabled, at first and on each change.
        if self.installs != Some(coordinator.installs.version()) {
            let installs = coordinator.installs.whole();
            self.installs = Some(installs.version);
            link.send(&Line::Other(Own::Installs(installs)))?;
        }
        Ok(!coordinator
            .links_end
            .load(std::sync::atomic::Ordering::Acquire)
            && coordinator.registry.holds(id, at.session))
    }
}

/// The rules as a link of `protocol` reads them. One too old for [`LEASES_PROTOCOL`] drops
/// the link over a field it does not know: it gets no `plugins` rules, and a rule with a list
/// of places as one rule for each, in its place and order, which means the same.
fn rules_for(rules: Vec<Rule>, protocol: u32) -> Vec<Rule> {
    if protocol >= LEASES_PROTOCOL {
        return rules;
    }
    (rules.into_iter())
        .filter(|rule| rule.plugins.is_none())
        .flat_map(|rule| match &rule.on {
            Some(Ons::Many(all)) => (all.iter())
                .map(|on| Rule {
                    on: Some(Ons::One(on.clone())),
                    ..rule.clone()
                })
                .collect(),
            _ => vec![rule],
        })
        .collect()
}

/// Passes a made host's new notifications to the computer that made it, whose
/// own `ntfy` sends them. That computer away, they are dropped: each lasts a
/// minute.
fn pass_on(coordinator: &Coordinator, id: &str) {
    let maker = (coordinator.registry.records().into_iter())
        .find(|record| record.id == id)
        .and_then(|record| record.provisioned_by);
    let Some(maker) = maker else {
        return;
    };
    // Taken though the maker is away, so none comes late.
    let notices = coordinator.joined.to_pass(id);
    let Ok(link) = coordinator.router.link(&maker) else {
        return;
    };
    for notice in notices {
        let params = serde_json::json!({"text": notice.event, "passed": notice});
        super::message_logs::call_alert(link.clone(), params, || {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_link_gets_only_rules_it_reads() {
        #[derive(serde::Deserialize)]
        struct Rules {
            placement: Vec<Rule>,
        }
        let rules = |text| toml::from_str::<Rules>(text).unwrap().placement;
        let all = rules(
            "[[placement]]\nplugins = '*'\n\
             [[placement]]\ndeny = 'omp'\non = [{ worker = 'a' }, { os = 'macos' }]\n\
             [[placement]]\nallow = 'omp'\n",
        );
        let old = rules(
            "[[placement]]\ndeny = 'omp'\non = { worker = 'a' }\n\
             [[placement]]\ndeny = 'omp'\non = { os = 'macos' }\n\
             [[placement]]\nallow = 'omp'\n",
        );
        assert_eq!(rules_for(all.clone(), LEASES_PROTOCOL - 1), old);
        assert_eq!(rules_for(all.clone(), LEASES_PROTOCOL), all);
    }

    #[test]
    fn a_tick_of_no_time_is_the_shortest() {
        // SAFETY: each test runs in a process of its own, set before its threads.
        unsafe { std::env::set_var("VENDETTA_TEST_COORDINATOR_TICK_MS", "0") };
        let asked = Instant::now();
        assert!(next_tick() > asked);
    }
}
