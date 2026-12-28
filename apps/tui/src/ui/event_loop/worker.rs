//! Background worker/tmux readers, snapshots, schedules, tasks, and chooser announcement.

use super::super::*;

/// How often the chooser asks whether an install replaced the worker's binary.
const WORKER_STATUS_EVERY: Duration = Duration::from_secs(10);

/// Where the chooser was opened from: its project, and its pane's session
/// and ID when that pane is not the chooser's own.
pub(super) type Origin = (String, Option<(String, String)>);

pub(super) type PanesUpdate = std::result::Result<
    (
        Vec<Pane>,
        Vec<Agent>,
        Vec<vendetta_protocol::history::Entry>,
        bool,
        Teams,
        String,
        Option<Instant>,
    ),
    String,
>;

pub(super) struct Background {
    pub origin: mpsc::Receiver<Option<String>>,
    pub panes: mpsc::Receiver<PanesUpdate>,
    pub schedules:
        mpsc::Receiver<std::result::Result<(Instant, vendetta_schedule::Snapshot), String>>,
    pub worker_outdated: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub last_seen: std::sync::Arc<std::sync::Mutex<Option<Snapshot>>>,
    pub reread: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub masters: mpsc::Receiver<()>,
    pub shown: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub hub_refresh: mpsc::SyncSender<()>,
    pub hub: mpsc::Receiver<std::result::Result<Option<crate::tasks_ui::TaskList>, String>>,
    pub icon_request: mpsc::Sender<Vec<(String, char, [u8; 3])>>,
    pub icon_receiver: mpsc::Receiver<Vec<(String, LargeIcon)>>,
    pub graphics_checked: Option<mpsc::Receiver<Option<crate::graphics::Graphics>>>,
}

impl Background {
    pub(super) fn start(
        terminals: &Terminals,
        client: &Option<String>,
        history_config: crate::config::History,
        refresh: Duration,
        large_icons: bool,
        wake_sender: mpsc::SyncSender<()>,
    ) -> Self {
        // Where the chooser was opened from, found beside the first reads: it
        // matters only once they arrive.
        let (origin_sender, origin) = mpsc::sync_channel(1);
        {
            let (terminals, client) = (terminals.clone(), client.clone());
            std::thread::spawn(move || {
                let _ = origin_sender.send(origin_pane(&terminals, client.as_deref()));
            });
        }
        let (sender, panes) = mpsc::sync_channel(1);
        let worker_wake = wake_sender.clone();
        let worker_terminals = terminals.clone();
        // The worker's latest agents, history, and teams, which the panes thread
        // places in the panes it lists; `None` until the first read ends.
        let worker_state: std::sync::Arc<std::sync::Mutex<Option<WorkerRead>>> =
            std::sync::Arc::default();
        let (worker_read, worker_reads) = mpsc::sync_channel::<()>(1);
        // Set as the chooser takes a change it asked for: the worker is read again
        // at once, as what was read before is dropped.
        let reread: std::sync::Arc<std::sync::atomic::AtomicBool> = std::sync::Arc::default();
        {
            let (state, terminals) = (worker_state.clone(), worker_terminals.clone());
            let (read, reread) = (worker_read.clone(), reread.clone());
            std::thread::spawn(move || {
                read_worker(&terminals, &history_config, &state, &read, &reread, refresh)
            });
        }
        // Schedules on their own, so a slow one holds nothing else up.
        let (schedules_sender, schedules) = mpsc::sync_channel(1);
        {
            let socket = worker_terminals.socket().to_path_buf();
            std::thread::spawn(move || {
                loop {
                    let observed_at = Instant::now();
                    // The header's one line says what is wrong, not its causes.
                    let schedules = worker_schedules(&socket)
                        .map(|snapshot| (observed_at, snapshot))
                        .map_err(|e| e.to_string());
                    // Mostly as they were: the loop's next pass takes them, and
                    // draws only a change.
                    if let Err(mpsc::TrySendError::Disconnected(_)) =
                        schedules_sender.try_send(schedules)
                    {
                        break;
                    }
                    std::thread::sleep(refresh);
                }
            });
        }
        // Whether an install has replaced the binary the worker runs, asked every
        // 10 s on a connection of its own; the header asks for a restart.
        let worker_outdated = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let (socket, wake, outdated) = (
                worker_terminals.socket().to_path_buf(),
                worker_wake.clone(),
                worker_outdated.clone(),
            );
            std::thread::spawn(move || {
                let mut server: Option<crate::server::Server> = None;
                loop {
                    if server.as_ref().is_none_or(crate::server::Server::closed) {
                        server = crate::server::dedicated(&socket).ok();
                    }
                    let now = server
                        .as_ref()
                        .and_then(|server| server.call("worker_status", serde_json::json!({})).ok())
                        .is_some_and(|status| {
                            status["replaced_binary"]
                                .as_str()
                                .is_some_and(|path| !path.is_empty())
                        });
                    if outdated.swap(now, std::sync::atomic::Ordering::Relaxed) != now {
                        let _ = wake.try_send(());
                    }
                    std::thread::sleep(WORKER_STATUS_EVERY);
                }
            });
        }
        // What the tree last showed, saved as the chooser closes.
        let last_seen: std::sync::Arc<std::sync::Mutex<Option<Snapshot>>> =
            std::sync::Arc::default();
        {
            let last_seen = last_seen.clone();
            std::thread::spawn(move || {
                // tmux gives the pane tree for navigation; the worker gives the agents
                // in it and their history. What the tree showed when the chooser last
                // closed goes first, while this tmux server runs; then the panes go
                // once the worker's agents are in, or it could not say, and again as
                // either changes. A send waits for the loop to take the one before.
                if let Some(snapshot) = Snapshot::load()
                    && worker_terminals
                        .server_key()
                        .is_ok_and(|server| server == snapshot.server)
                {
                    let read = snapshot.worker_read();
                    let mut panes = snapshot.panes;
                    let unplaced = place_agents(&mut panes, &read.listed);
                    let result = Ok((
                        panes,
                        unplaced,
                        read.history,
                        false,
                        read.teams,
                        snapshot.server,
                        read.asked,
                    ));
                    if sender.send(result).is_err() {
                        return;
                    }
                    let _ = worker_wake.try_send(());
                }
                // What was last sent: the panes, their server, and the worker's
                // read. The same again is not sent, so nothing is drawn for it.
                let mut sent: Option<(Vec<Pane>, String, std::sync::Arc<Replies>)> = None;
                loop {
                    let server = worker_terminals.server_key().unwrap_or_default();
                    let result = worker_terminals
                        .panes()
                        .and_then(|panes: Vec<Pane>| {
                            let current = worker_terminals.server_key()?;
                            anyhow::ensure!(
                                !server.is_empty() && server == current,
                                "The tmux server changed while refreshing; waiting for a fresh snapshot."
                            );
                            // Listed while the worker's first read runs, then waits for it.
                            let read = loop {
                                if let Some(read) = worker_state.lock().unwrap().clone() {
                                    break read;
                                }
                                let _ = worker_reads.recv_timeout(refresh);
                            };
                            let now = (panes, server.clone(), read.raw.clone());
                            let same = sent.as_ref().is_some_and(|sent| {
                                std::sync::Arc::ptr_eq(&sent.2, &now.2)
                                    && (&sent.0, &sent.1) == (&now.0, &now.1)
                            });
                            if same {
                                return Ok(None);
                            }
                            let mut panes = sent.insert(now).0.clone();
                            *last_seen.lock().unwrap() = Some(Snapshot {
                                server: server.clone(),
                                panes: panes.clone(),
                                agents: read.raw.agents.clone(),
                                entries: read.raw.entries.clone(),
                                files: read.raw.files.clone(),
                                projects: read.raw.projects.clone(),
                                workers: read.raw.workers.clone(),
                                sandboxes: read.raw.sandboxes.clone(),
                                shares: read.raw.shares.clone(),
                                pins: read.raw.pins.clone(),
                                list: read.raw.list.clone(),
                                chats: read.raw.chats.clone(),
                            });
                            let unplaced = place_agents(&mut panes, &read.listed);
                            Ok(Some((
                                panes,
                                unplaced,
                                read.history,
                                read.history_listed,
                                read.teams,
                                server,
                                read.asked,
                            )))
                        })
                        .map_err(|e| e.to_string());
                    if result.is_err() {
                        sent = None;
                    }
                    if let Some(result) = result.transpose() {
                        if sender.send(result).is_err() {
                            break;
                        }
                        let _ = worker_wake.try_send(());
                    }
                    // Again after the refresh interval, or at once when the worker's
                    // agents or history change.
                    let _ = worker_reads.recv_timeout(refresh);
                }
            });
        }
        // The chooser says it shows, so desktop panels make room, and hears the
        // Master key pressed where it shows.
        let (master_sender, masters) = mpsc::channel();
        let shown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let (socket, client, stop, wake) = (
                terminals.socket().to_path_buf(),
                client.clone(),
                shown.clone(),
                wake_sender.clone(),
            );
            std::thread::spawn(move || announce(&socket, client, &master_sender, &stop, &wake));
        }
        // Tasks come from whichever plugin serves the `tasks` service, through the
        // worker, reread when it reports a change to them or to what is served.
        // The worker serves the Master's tmux server, so other servers never read them.
        let (hub_sender, hub) = mpsc::sync_channel(1);
        let (hub_refresh, refresh_requests) = mpsc::sync_channel::<()>(1);
        {
            let hub_wake = wake_sender.clone();
            let socket = terminals.socket().to_path_buf();
            std::thread::spawn(move || {
                let mut watcher: Option<crate::server::Server> = None;
                loop {
                    let result = (|| {
                        if watcher.as_ref().is_none_or(crate::server::Server::closed) {
                            watcher = Some(crate::server::watch(
                                &socket,
                                &[
                                    vendetta_protocol::Topic::Tasks,
                                    vendetta_protocol::Topic::Services,
                                    vendetta_protocol::Topic::Resync,
                                ],
                            )?);
                        }
                        let watcher = watcher.as_ref().context("No worker connection")?;
                        if !crate::tasks_ui::served(
                            &watcher.call("services", serde_json::json!({}))?,
                        ) {
                            return Ok(None);
                        }
                        watcher
                            .call(
                                "service_call",
                                serde_json::json!({"service": vendetta_protocol::tasks::SERVICE,
                                    "method": vendetta_protocol::tasks::PROJECTION}),
                            )
                            .map(Some)
                    })()
                    .map_err(|error| format!("{error:#}"))
                    .and_then(|snapshot| {
                        snapshot
                            .map(|snapshot| crate::tasks_ui::TaskList::parse(&snapshot))
                            .transpose()
                    });
                    let failed = result.is_err();
                    if hub_sender.send(result).is_err() {
                        break;
                    }
                    let _ = hub_wake.try_send(());
                    // Wait for a change, an edit made here, or a slow fallback.
                    let deadline =
                        Instant::now() + Duration::from_secs(if failed { 1 } else { 60 });
                    while Instant::now() < deadline {
                        match refresh_requests.try_recv() {
                            Ok(()) => break,
                            Err(mpsc::TryRecvError::Disconnected) => return,
                            Err(mpsc::TryRecvError::Empty) => {}
                        }
                        let Some(connection) = watcher.as_ref().filter(|_| !failed) else {
                            std::thread::sleep(Duration::from_millis(200));
                            continue;
                        };
                        match connection.next_event(Duration::from_millis(200)) {
                            Ok(Some(_)) => break,
                            Ok(None) => {}
                            Err(_) => {
                                watcher = None;
                                break;
                            }
                        }
                    }
                }
            });
        }
        // Each harness's glyph drawn large, prepared off the loop whenever the
        // worker's harnesses change.
        let (icon_request, icon_requests) = mpsc::channel::<Vec<(String, char, [u8; 3])>>();
        let (icon_sender, icon_receiver) = mpsc::sync_channel(1);
        if large_icons {
            let icon_terminals = terminals.clone();
            let icon_client = client.clone();
            let wake_sender = wake_sender.clone();
            std::thread::spawn(move || {
                let mut renderer = IconRenderer::new(&icon_terminals, icon_client.as_deref()).ok();
                for request in icon_requests {
                    let icons: Vec<(String, LargeIcon)> = request
                        .into_iter()
                        .filter_map(|(provider, glyph, rgb)| {
                            Some((provider, renderer.as_mut()?.prepare(glyph, rgb).ok()?))
                        })
                        .collect();
                    if icon_sender.send(icons).is_err() {
                        return;
                    }
                    let _ = wake_sender.try_send(());
                }
            });
        }
        // Whether the terminal draws images, for chats' photos and chips.
        let graphics_checked = {
            let terminals = terminals.clone();
            let client = client.clone();
            crate::background(move || {
                crate::graphics::Graphics::detect(&terminals, client.as_deref()).ok()
            })
        };
        Self {
            origin,
            panes,
            schedules,
            worker_outdated,
            last_seen,
            reread,
            masters,
            shown,
            hub_refresh,
            hub,
            icon_request,
            icon_receiver,
            graphics_checked: Some(graphics_checked),
        }
    }
}

/// What the worker last said of its agents and history, and the teams in them.
#[derive(Clone, Default)]
struct WorkerRead {
    listed: Vec<serde_json::Value>,
    history: Vec<vendetta_protocol::history::Entry>,
    teams: Teams,
    /// Whether `history` is the worker's own listing, not a snapshot's kept
    /// until it lists one.
    history_listed: bool,
    /// When the worker was asked for them; `None` for the saved snapshot's.
    asked: Option<Instant>,
    /// The replies it came from.
    raw: std::sync::Arc<Replies>,
}

/// The worker's replies as it gave them: agents, history, project files,
/// projects, workers, sandboxes, shares, pins, and the list order.
#[derive(Clone, Default)]
struct Replies {
    agents: Vec<serde_json::Value>,
    entries: Vec<serde_json::Value>,
    files: Option<serde_json::Value>,
    projects: Option<serde_json::Value>,
    workers: Option<serde_json::Value>,
    sandboxes: Option<serde_json::Value>,
    shares: Option<serde_json::Value>,
    pins: Option<serde_json::Value>,
    list: Option<serde_json::Value>,
    /// The app plugin's `ended_chats`.
    chats: Option<serde_json::Value>,
}

impl WorkerRead {
    /// The tree's reading of the worker's replies, sandboxes assigned anew.
    fn new(raw: Replies) -> Self {
        let Replies {
            agents,
            entries,
            files,
            projects,
            workers,
            sandboxes: sandboxes_listed,
            shares,
            pins,
            list,
            chats,
        } = raw.clone();
        let (mut listed, mut recorded) = (agents, entries);
        let mut sandboxes = crate::sandboxes_ui::assign(&mut listed);
        sandboxes.extend(crate::sandboxes_ui::assign(&mut recorded));
        let mut teams = Teams::listed(&listed, &recorded);
        teams.sandboxes = sandboxes;
        teams.read_projects(&listed, &recorded);
        teams.sandboxes_read = sandboxes_listed.is_some();
        teams.sandbox_projects = sandboxes_listed
            .as_ref()
            .map(crate::sandboxes_ui::projects)
            .unwrap_or_default();
        teams.shares_read = shares.is_some();
        teams.received = shares
            .map(|shares| serde_json::from_value(shares["received"].clone()).unwrap_or_default())
            .unwrap_or_default();
        match files.clone().map(crate::project_file_ui::parse) {
            Some(Ok(listed)) => teams.files = listed,
            Some(Err(error)) => teams.files_error = Some(error),
            None => {}
        }
        if let Some(mut reply) = chats {
            teams.ended = serde_json::from_value(reply["chats"].take()).unwrap_or_default();
        }
        if let Some(reply) = &pins {
            teams.order.read_pins(reply);
        }
        if let Some(reply) = &list {
            teams.order.read_list(reply);
        }
        if let Some(listing) = &projects {
            teams.set_projects(
                serde_json::from_value(listing["projects"].clone()).unwrap_or_default(),
            );
            teams.runs = serde_json::from_value(listing["runs"].clone()).unwrap_or_default();
        }
        let listed_workers = workers
            .iter()
            .flat_map(|listing| listing["workers"].as_array());
        teams.run_workers = listed_workers
            .flatten()
            .filter_map(|worker| {
                let run = serde_json::from_value(worker["run"].clone()).ok()?;
                Some((worker["name"].as_str()?.to_owned(), run))
            })
            .collect();
        let history = sandbox_entries_exited(&recorded, &listed)
            .filter_map(|(value, exited)| {
                let mut entry: vendetta_protocol::history::Entry =
                    serde_json::from_value(value.clone()).ok()?;
                // Whether it exited is the worker's observation, not stored.
                entry.exited = exited;
                Some(entry)
            })
            .collect();
        Self {
            listed,
            history,
            teams,
            history_listed: false,
            asked: None,
            raw: std::sync::Arc::new(raw),
        }
    }
}

/// What the tree last showed: the tmux server, its panes, and the worker's
/// replies, kept beside the chooser's choices so the next chooser draws at
/// once. Pane IDs are never reused while a tmux server runs; another server's
/// snapshot is never drawn.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Snapshot {
    server: String,
    panes: Vec<Pane>,
    agents: Vec<serde_json::Value>,
    entries: Vec<serde_json::Value>,
    files: Option<serde_json::Value>,
    /// `list_projects`, for the headers' names.
    #[serde(default)]
    projects: Option<serde_json::Value>,
    /// `list_workers`, for the runs among them.
    #[serde(default)]
    workers: Option<serde_json::Value>,
    /// `list_sandboxes`, for the sandbox projects with no agents.
    #[serde(default)]
    sandboxes: Option<serde_json::Value>,
    /// `shares`, for the names of projects other people share.
    #[serde(default)]
    shares: Option<serde_json::Value>,
    /// `pins` and `list_order`, so the first draw is in the worker's order.
    #[serde(default)]
    pins: Option<serde_json::Value>,
    #[serde(default)]
    list: Option<serde_json::Value>,
    /// `ended_chats`, so the first draw lists them.
    #[serde(default)]
    chats: Option<serde_json::Value>,
}

impl Snapshot {
    fn path() -> std::path::PathBuf {
        vendetta_protocol_rt::state_directory().join("chooser-snapshot.json")
    }

    fn load() -> Option<Self> {
        serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok()
    }

    pub(super) fn save(&self) {
        let path = Self::path();
        let temporary = path.with_extension(format!("json.{}", std::process::id()));
        let saved =
            vendetta_protocol_rt::private_state_directory(&vendetta_protocol_rt::state_directory())
                .and_then(|()| {
                    use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _};
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&temporary)?
                        .write_all(&serde_json::to_vec(self)?)?;
                    std::fs::rename(&temporary, &path)?;
                    Ok(())
                });
        if saved.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
    }

    fn worker_read(&self) -> WorkerRead {
        WorkerRead::new(Replies {
            agents: self.agents.clone(),
            entries: self.entries.clone(),
            files: self.files.clone(),
            projects: self.projects.clone(),
            workers: self.workers.clone(),
            sandboxes: self.sandboxes.clone(),
            shares: self.shares.clone(),
            pins: self.pins.clone(),
            list: self.list.clone(),
            chats: self.chats.clone(),
        })
    }
}

/// Reads the worker's agents, then its history, into `state`, again when it
/// reports a change or every ten seconds, saying so on `read` after each. The
/// agents go out before the history, which is slower to list, so the tree
/// shows without waiting for it. A worker that cannot say keeps the last read.
fn read_worker(
    terminals: &Terminals,
    history_config: &crate::config::History,
    state: &std::sync::Mutex<Option<WorkerRead>>,
    read: &mpsc::SyncSender<()>,
    reread: &std::sync::atomic::AtomicBool,
    refresh: Duration,
) {
    let mut watcher: Option<crate::server::Server> = None;
    // The replies as the worker gave them; each read assigns sandboxes anew.
    // A reply that does not come keeps the last: project files, projects,
    // sandboxes, pins, and the list order.
    let mut raw = Replies::default();
    let mut files_error: Option<String> = None;
    let mut read_at: Option<Instant> = None;
    let mut chats_at: Option<Instant> = None;
    // Until the worker lists them, the history and the rest the tree drew from
    // its snapshot stay: the agents go out first, and with nothing else they
    // emptied the history, keys pressed meanwhile finding no rows.
    if let Some(snapshot) = Snapshot::load()
        && terminals
            .server_key()
            .is_ok_and(|server| server == snapshot.server)
    {
        raw.entries = snapshot.entries;
        raw.files = snapshot.files;
        raw.sandboxes = snapshot.sandboxes;
        raw.pins = snapshot.pins;
        raw.list = snapshot.list;
        raw.chats = snapshot.chats;
    }
    // Tests hold the first read back to see what draws before it.
    if let Some(delay) = std::env::var("VENDETTA_TEST_CHOOSER_READ_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        std::thread::sleep(Duration::from_millis(delay));
    }
    let held_listing = std::env::var("VENDETTA_TEST_CHOOSER_AGENTS_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map(Duration::from_millis);
    let history_listed = std::cell::Cell::new(false);
    // When the read under way began: its replies may predate a change made since.
    let asked = std::cell::Cell::new(None);
    // This worker's name and id in its fleet, which its own agents' places and
    // chats name.
    let own_worker: std::cell::RefCell<[Option<String>; 2]> = Default::default();
    let publish = |raw: &Replies, files_error: &Option<String>| {
        let mut worker = WorkerRead::new(raw.clone());
        if files_error.is_some() {
            worker.teams.files_error = files_error.clone();
        }
        worker.history_listed = history_listed.get();
        worker.asked = asked.get();
        [worker.teams.own_worker, worker.teams.own_worker_id] = own_worker.borrow().clone();
        *state.lock().unwrap() = Some(worker);
        let _ = read.try_send(());
    };
    loop {
        let worker = (|| -> Result<()> {
            if watcher.as_ref().is_none_or(crate::server::Server::closed) {
                watcher = Some(crate::server::watch(
                    terminals.socket(),
                    &[
                        vendetta_protocol::Topic::Agents,
                        vendetta_protocol::Topic::History,
                        vendetta_protocol::Topic::ProjectFiles,
                        vendetta_protocol::Topic::Projects,
                        vendetta_protocol::Topic::Workers,
                        vendetta_protocol::Topic::Sandboxes,
                        vendetta_protocol::Topic::Shares,
                        vendetta_protocol::Topic::Harnesses,
                        vendetta_protocol::Topic::ListOrder,
                        vendetta_protocol::Topic::Pins,
                        vendetta_protocol::Topic::Resync,
                    ],
                )?);
                read_at = None;
            }
            let connection = watcher.as_ref().context("No worker connection")?;
            let mut changed = false;
            // Records change seldom: reread them when the worker says so.
            let mut records = raw.projects.is_none();
            let mut seen = |event: vendetta_protocol::Event| {
                changed = true;
                records |= matches!(
                    event,
                    vendetta_protocol::Event::Projects
                        | vendetta_protocol::Event::Workers
                        | vendetta_protocol::Event::Resync
                );
            };
            if read_at.is_some()
                && let Some(event) = connection.next_event(refresh)?
            {
                seen(event);
            }
            while let Some(event) = connection.next_event(Duration::ZERO)? {
                seen(event);
            }
            changed |= reread.swap(false, std::sync::atomic::Ordering::Relaxed);
            let due = read_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(10));
            if changed || due {
                asked.set(Some(Instant::now()));
                // A worker that cannot say keeps the options last read. Both
                // before the agents are drawn: the harnesses name their badges and
                // the views the tree cycles, and the options the provider a new
                // agent starts with.
                let _ = crate::launch_options::read(connection);
                let _ = crate::harnesses::read(connection);
                // A worker that cannot say keeps the name last read.
                if (records || due)
                    && let Ok(status) = connection.call("coordinator_status", serde_json::json!({}))
                {
                    *own_worker.borrow_mut() = ["worker_name", "worker_id"].map(|field| {
                        status[field]
                            .as_str()
                            .filter(|value| !value.is_empty())
                            .map(str::to_owned)
                    });
                }
                if (records || due)
                    && let Ok(listing) = connection.call("list_workers", serde_json::json!({}))
                {
                    raw.workers = Some(listing);
                }
                // Pins and the list order before the agents, which they
                // order; a worker that cannot say keeps the last.
                if let Ok(reply) = connection.call("pins", serde_json::json!({})) {
                    raw.pins = Some(reply);
                }
                if let Ok(reply) = connection.call("list_order", serde_json::json!({})) {
                    raw.list = Some(reply);
                }
                let listed = connection.call("list_agents", serde_json::json!({}))?;
                // Tests hold each listing back, as a loaded host answers late.
                if let Some(held) = held_listing {
                    std::thread::sleep(held);
                }
                raw.agents = listed["agents"].as_array().cloned().unwrap_or_default();
                // A worker that cannot list sandboxes keeps the last listing.
                if let Ok(listing) = connection.call("list_sandboxes", serde_json::json!({})) {
                    raw.sandboxes = Some(listing);
                }
                if let Ok(listing) = connection.call("shares", serde_json::json!({})) {
                    raw.shares = Some(listing);
                }
                publish(&raw, &files_error);
                // The headers' names; a worker that cannot say keeps the last.
                if (records || due)
                    && let Ok(listing) = connection.call("list_projects", serde_json::json!({}))
                    && raw.projects.as_ref() != Some(&listing)
                {
                    raw.projects = Some(listing);
                    publish(&raw, &files_error);
                }
                let recorded = connection.call(
                    "list_history",
                    serde_json::json!({"limit": history_config.max_entries}),
                )?;
                raw.entries = recorded["entries"].as_array().cloned().unwrap_or_default();
                history_listed.set(true);
                // A worker without project files lists none.
                if let Ok(listing) = connection.call("project_files", serde_json::json!({})) {
                    // One that does not read back keeps the last, and says so.
                    match crate::project_file_ui::parse(listing.clone()) {
                        Ok(_) => {
                            raw.files = Some(listing);
                            files_error = None;
                        }
                        Err(error) => files_error = Some(error),
                    }
                }
                publish(&raw, &files_error);
                // The exited chats the apps list, past what the history holds.
                // They change seldom, so at most every 10 s. No app plugin lists
                // none; one that cannot say yet keeps the last.
                if chats_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(10)) {
                    let listing = connection.call(
                        "service_call",
                        serde_json::json!({"service": "app", "method": vendetta_protocol::services::ENDED_CHATS}),
                    );
                    let chats = match listing {
                        Ok(listing) => Some(listing),
                        Err(error) if format!("{error:#}").contains("service_unknown") => None,
                        Err(_) => raw.chats.clone(),
                    };
                    if raw.chats != chats {
                        raw.chats = chats;
                        publish(&raw, &files_error);
                    }
                    chats_at = Some(Instant::now());
                }
                read_at = Some(Instant::now());
            }
            Ok(())
        })();
        if worker.is_err() {
            // Keep the last agents and history; the header names the problem.
            watcher = None;
            if state.lock().unwrap().is_none() {
                publish(&raw, &files_error);
            }
            std::thread::sleep(refresh);
        }
    }
}

/// The pane the chooser was opened from.
fn origin_pane(terminals: &Terminals, client: Option<&str>) -> Option<String> {
    match client {
        Some(client) => Some(terminals.innermost(client)?.pane),
        None => Some(terminals.current_pane()?.1),
    }
}

/// The project of the pane the chooser was opened from, and that pane
/// when it is not the chooser's own.
pub(super) fn origin_project(panes: &[Pane], origin: &str) -> Option<Origin> {
    let pane = panes.iter().find(|found| found.id == origin)?;
    let name = pane.session_name.clone();
    (!name.is_empty()).then_some(())?;
    // A direct launch's own pane is the chooser, not a useful selection.
    let own = chooser_ancestor(pane.pid);
    Some((
        name,
        (!own).then(|| (pane.session.clone(), pane.id.clone())),
    ))
}

/// Schedules, the worker's state, and recent runs, as the worker sees them.
fn worker_schedules(socket: &std::path::Path) -> Result<vendetta_schedule::Snapshot> {
    crate::server::shared(socket)?.request(&vendetta_protocol::rpc::schedules::ScheduleSnapshot {})
}

/// Tells the worker this chooser shows, on a connection of its own, until
/// `stop`; again after the worker restarts. Each `focus_master` event for
/// this process sends on `master`.
fn announce(
    socket: &std::path::Path,
    client: Option<String>,
    master: &mpsc::Sender<()>,
    stop: &std::sync::atomic::AtomicBool,
    wake: &mpsc::SyncSender<()>,
) {
    use vendetta_protocol::{Event, Topic, rpc::desktop::ChooserShown};
    let me = std::process::id();
    while !stop.load(std::sync::atomic::Ordering::Acquire) {
        let connection = crate::server::watch(socket, &[Topic::Choosers]).and_then(|server| {
            server.request(&ChooserShown {
                client: client.clone(),
            })?;
            Ok(server)
        });
        let Ok(connection) = connection else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        while !stop.load(std::sync::atomic::Ordering::Acquire) {
            match connection.next_event(Duration::from_millis(250)) {
                Ok(Some(Event::FocusMaster { pid })) if pid == me => {
                    if master.send(()).is_err() {
                        return;
                    }
                    let _ = wake.try_send(());
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::flow_tests::Flow;
    use crate::ui::tests::{archived, rendered, tree};
    use serde_json::json;
    use std::sync::Arc;

    /// The kinds of run and the runs going reach the New agent dialog, open
    /// already or opened later.
    #[test]
    fn the_workers_runs_reach_the_new_agent_dialog() {
        let flow = Flow::new();
        let run =
            json!({"kind": "github", "name": "GitHub run", "glyph": "", "svg": "", "png": ""});
        let listed = json!([{"id": "git:repo", "name": "repo", "default_place": "github",
            "checkouts": [{"place": "host", "path": "/tmp"}],
            "places": [{"place": "github", "kind": "run", "clonable": true},
                       {"place": "host", "os": "linux", "checkout": "/tmp"}]}]);
        flow.worker
            .reply("list_projects", json!({"projects": listed}));
        // As a chooser's first read has them: each list is asked for at once.
        let teams = || {
            let state = Arc::new(std::sync::Mutex::new(None::<WorkerRead>));
            let (read, reads) = mpsc::sync_channel(1);
            let (terminals, published) = (flow.terminals.clone(), state.clone());
            std::thread::spawn(move || {
                read_worker(
                    &terminals,
                    &crate::config::History::default(),
                    &published,
                    &read,
                    &std::sync::atomic::AtomicBool::new(false),
                    Duration::from_millis(20),
                )
            });
            loop {
                reads
                    .recv_timeout(Duration::from_secs(10))
                    .expect("the worker is read");
                if let Some(worker) = state.lock().unwrap().clone()
                    && !worker.teams.projects.is_empty()
                {
                    break worker.teams;
                }
            }
        };
        let mut app = App::new(tree());
        app.server = "/tmp/vendetta-test,100,1000".into();
        app.teams = teams();
        let dialog = crate::launch_ui::Dialog::new("repo".into(), "/tmp".into(), vec![])
            .with_projects(app.teams.projects.clone());
        app.launch_dialog = Some(dialog);
        app.relist_launch();
        let screen = rendered(&mut app, 120, 40);
        assert!(screen.contains("New github run"), "{screen}");

        flow.worker.reply(
            "list_projects",
            json!({"projects": listed, "runs": [run.clone()]}),
        );
        flow.worker.reply(
            "list_workers",
            json!({"workers": [{"name": "github-going", "run": run}]}),
        );
        app.teams = teams();
        app.relist_launch();
        let key = |app: &mut App, code| {
            let (dialog, context) = app.keyed_screen().unwrap();
            let key = crossterm::event::KeyEvent::from(code);
            dialog.key(key, &context, &flow.terminals);
        };
        let joins = |app: &mut App| {
            let screen = rendered(app, 120, 40);
            assert!(screen.contains("New GitHub run"), "{screen}");
            // Its name typed, the one going is joined.
            for _ in 0..12 {
                if rendered(app, 120, 40).contains("Run  ▏") {
                    break;
                }
                key(app, KeyCode::Tab);
            }
            for c in "going".chars() {
                key(app, KeyCode::Char(c));
            }
            let screen = rendered(app, 120, 40);
            assert!(screen.contains("The agent joins github-going"), "{screen}");
        };
        joins(&mut app);

        app.launch_dialog = None;
        app.chat_place = Some(("repo".into(), "/tmp".into()));
        crate::ui::keys::new_agent(&mut app, &None, None).unwrap();
        joins(&mut app);
    }

    /// The chooser lists the exited chats the apps do: one the history no
    /// longer holds, and one recorded under another tmux server, as after a
    /// reboot of another worker.
    #[test]
    fn exited_chats_the_apps_list_show_under_their_project_and_open() {
        let flow = Flow::new();
        let mut elsewhere = archived(&crate::terminal::tests::panes()[0]);
        elsewhere.server = "/private/tmp/other-server,1,1".into();
        elsewhere.project = vendetta_protocol::CHATS.into();
        elsewhere.title = "On another machine".into();
        let mut listed = serde_json::to_value(&elsewhere).unwrap();
        listed["exited"] = json!(true);
        flow.worker
            .reply("list_history", json!({"entries": [listed]}));
        let aged = "vendetta:conversation:v1/6:claude/4:aged";
        let lone = "vendetta:conversation:v1/6:claude/4:lone";
        flow.worker.reply(
            "service_call",
            json!({"chats": [
                {"conversation_key": elsewhere.conversation(), "title": "On another machine",
                 "project": "Chats", "provider": "codex", "worker": "mac"},
                {"conversation_key": aged, "title": "From last month",
                 "project": "Chats", "provider": "claude"},
                {"conversation_key": lone, "title": "Only the apps hold it",
                 "project": "lab", "provider": "claude"},
            ]}),
        );
        let state = Arc::new(std::sync::Mutex::new(None::<WorkerRead>));
        let (read, reads) = mpsc::sync_channel(1);
        let (terminals, published) = (flow.terminals.clone(), state.clone());
        std::thread::spawn(move || {
            read_worker(
                &terminals,
                &crate::config::History::default(),
                &published,
                &read,
                &std::sync::atomic::AtomicBool::new(false),
                Duration::from_millis(20),
            )
        });
        let worker = loop {
            reads
                .recv_timeout(Duration::from_secs(10))
                .expect("the worker is read");
            if let Some(worker) = state.lock().unwrap().clone()
                && worker.history_listed
                && !worker.teams.ended.is_empty()
            {
                break worker;
            }
        };
        assert_eq!(
            flow.worker.calls_of("service_call")[0],
            json!({"service": "app", "method": "ended_chats"})
        );

        let mut app = App::new(crate::config::Config {
            view: crate::config::View::All,
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.server = "/tmp/vendetta-test,100,1000".into();
        app.teams = worker.teams;
        app.refresh_history(worker.history, false);
        let labels = |app: &App| {
            app.rows
                .iter()
                .map(|row| row.label.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(&app),
            [
                "Chats",
                "On another machine",
                "From last month",
                "lab",
                "Only the apps hold it"
            ]
        );
        let screen = rendered(&mut app, 120, 30);
        assert!(screen.contains("From last month (exited)"), "{screen}");

        // Enter on one only the apps still hold opens its chat.
        app.chats = Some(crate::chat::ChatView::detached(&[]));
        app.selected = 2;
        assert!(
            app.open_selected(&flow.terminals).is_none(),
            "{}",
            app.error
        );
        assert!(app.chats_shown);
        let wanted = app.chats.as_ref().unwrap().model.wanted.as_ref();
        assert_eq!(
            wanted.map(|(names, _)| names),
            Some(&app.chats.as_ref().unwrap().names(aged))
        );

        // Its header has no folder to open a shell in, and says so.
        app.chats_shown = false;
        app.selected = 3;
        assert!(app.open_selected(&flow.terminals).is_none());
        assert!(app.error.starts_with("lab has no session"), "{}", app.error);

        // One of two chats of it deleted, as the app makes them one, its row
        // stays.
        let mut frames = crate::chat::tests::fixture("sync.json")[..1].to_vec();
        let hash = json!(vendetta_protocol::reference::place_hash(aged, None));
        frames[0]["topics"][1]["fleet_key"] = hash;
        let mut second = frames[0]["topics"][1].clone();
        second["id"] = json!("second");
        frames[0]["topics"].as_array_mut().unwrap().push(second);
        let seq = frames[0]["seq"].as_u64().unwrap() + 1;
        frames.push(json!({"type": "topic_deleted", "seq": seq, "topic": "second"}));
        app.chats = Some(crate::chat::ChatView::detached(&frames));
        app.forget_deleted_chats();
        assert!(
            labels(&app).contains(&"From last month".to_owned()),
            "{:?}",
            labels(&app)
        );

        // Deleted in Chats or on another device, its row goes at once.
        let mut frames = crate::chat::tests::fixture("sync.json")[..1].to_vec();
        frames[0]["topics"][1]["fleet_key"] =
            json!(vendetta_protocol::reference::place_hash(aged, None));
        let id = frames[0]["topics"][1]["id"].clone();
        let seq = frames[0]["seq"].as_u64().unwrap() + 1;
        frames.push(json!({"type": "topic_deleted", "seq": seq, "topic": id}));
        app.chats = Some(crate::chat::ChatView::detached(&frames));
        app.forget_deleted_chats();
        assert!(
            !labels(&app).contains(&"From last month".to_owned()),
            "{:?}",
            labels(&app)
        );

        app.hide_exited = true;
        app.rebuild();
        assert!(labels(&app).is_empty(), "{:?}", labels(&app));
    }
}
