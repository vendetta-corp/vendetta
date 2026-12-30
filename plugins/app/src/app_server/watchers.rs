//! Threads that watch the worker and the router's state for what devices
//! show: tasks, project files, teams, and the voice features on offer.
use super::*;

/// Keeps `events` a connection subscribed to `topics`, connecting again once
/// it closed: `Some(true)` when it just subscribed, so a change while
/// unsubscribed went unannounced; `None`, after a wait, when it cannot.
pub(super) fn resubscribe(
    shared: &Shared,
    events: &mut Option<vendetta_protocol_rt::Client>,
    topics: &[vendetta_protocol::Topic],
) -> Option<bool> {
    if events.as_ref().is_some_and(|client| !client.closed()) {
        return Some(false);
    }
    *events = vendetta_protocol_rt::deadline::by(Instant::now() + CALL_TIMEOUT, || {
        let client = vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?;
        client.subscribe(topics)?;
        anyhow::Ok(client)
    })
    .ok();
    if events.is_none() {
        thread::sleep(Duration::from_secs(5));
        return None;
    }
    Some(true)
}

/// A task list is rechecked this often even without a core event, in case one
/// was missed while reconnecting.
pub(super) const TASK_RECHECK: Duration = Duration::from_secs(60);

/// Sends every connected device the hub's tasks as soon as they change
/// anywhere: Telegram, Master, another device, or the vault itself. The core
/// announces vault changes; this reads the list and sends it if it differs.
pub(super) fn watch_tasks(shared: Arc<Shared>) -> Result<()> {
    watch_list(
        shared,
        "app-tasks",
        vendetta_protocol::Topic::Tasks,
        // Listens only while a plugin serves tasks.
        |shared| shared.tasks.load(Ordering::Relaxed),
        |shared| {
            let list = tasks(shared);
            if !list.available {
                return None;
            }
            let frame = wire::tagged("tasks", &list);
            let mut stable = frame.clone();
            stable["as_of"] = Value::Null;
            Some((frame, stable.to_string()))
        },
    )
}

/// Sends every connected device the project files as soon as the core says
/// they changed (a file found, edited, or trusted, or a declared agent's
/// state), as a `project_files` event, when the list differs from the last.
pub(super) fn watch_project_files(shared: Arc<Shared>) -> Result<()> {
    watch_list(
        shared,
        "app-project-files",
        vendetta_protocol::Topic::ProjectFiles,
        |_| true,
        |shared| {
            let frame = project_files(shared)?;
            let fingerprint = frame.to_string();
            Some((frame, fingerprint))
        },
    )
}

/// Sends every connected device the frame `read` gives, with what tells it
/// apart, after each core event on `topic` or a recheck, when it differs
/// from the last; listening only while `listens`.
fn watch_list(
    shared: Arc<Shared>,
    name: &str,
    topic: vendetta_protocol::Topic,
    listens: fn(&Shared) -> bool,
    read: fn(&Shared) -> Option<(Value, String)>,
) -> Result<()> {
    thread::Builder::new().name(name.into()).spawn(move || {
        let mut last: Option<String> = None;
        let mut events: Option<vendetta_protocol_rt::Client> = None;
        let mut checked = Instant::now();
        while !shared.stop.load(Ordering::Acquire) {
            if !listens(&shared) {
                events = None;
                last = None;
                thread::sleep(Duration::from_secs(5));
                continue;
            }
            if resubscribe(&shared, &mut events, &[topic]).is_none() {
                continue;
            }
            let changed = match events
                .as_ref()
                .map(|client| client.next_event(TASK_RECHECK.saturating_sub(checked.elapsed())))
            {
                Some(Ok(Some(_))) => true,
                Some(Ok(None)) => checked.elapsed() >= TASK_RECHECK,
                _ => {
                    events = None;
                    continue;
                }
            };
            if !changed {
                continue;
            }
            checked = Instant::now();
            if shared.active.load(Ordering::Acquire) == 0 {
                // Nobody to tell; a device asks for the list when it connects.
                last = None;
                continue;
            }
            let Some((frame, fingerprint)) = read(&shared) else {
                continue;
            };
            if last.as_ref() != Some(&fingerprint) {
                last = Some(fingerprint);
                shared.hub.lock().emit(frame);
                shared.hub.changed.notify_all();
            }
        }
    })?;
    Ok(())
}

/// The `project_files` event: every project file and its agents' states.
pub(super) fn project_files(shared: &Shared) -> Option<Value> {
    let listed = client(shared)
        .ok()?
        .call_timeout("project_files", json!({}), CALL_TIMEOUT)
        .ok()?;
    let files: Vec<wire::ProjectFile> = serde_json::from_value(listed["files"].clone()).ok()?;
    Some(json!({"type": "project_files", "files": files}))
}

/// Chats are rechecked this often even without a core event: a manager's
/// chat appears after its team does.
pub(super) const TEAM_RECHECK: Duration = Duration::from_secs(2);

/// Keeps each chat's place in a team current: whether it manages one, and
/// its manager's chat. The core announces team changes, and the teams are
/// read again only then or after subscribing; chats bound since are caught
/// by the recheck of the app routers' state files.
pub(super) fn watch_teams(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-teams".into())
        .spawn(move || {
            let mut events: Option<vendetta_protocol_rt::Client> = None;
            let mut teams: Option<vendetta_protocol::rpc::teams::TeamsView> = None;
            let mut stamp: Option<u64> = None;
            let mut checked: Option<Instant> = None;
            while !shared.stop.load(Ordering::Acquire) {
                let Some(fresh) =
                    resubscribe(&shared, &mut events, &[vendetta_protocol::Topic::Teams])
                else {
                    continue;
                };
                if fresh {
                    // A change while unsubscribed went unannounced.
                    teams = None;
                }
                let wait = match checked {
                    Some(at) if teams.is_some() => TEAM_RECHECK.saturating_sub(at.elapsed()),
                    _ => Duration::from_millis(500),
                };
                match events.as_ref().map(|client| client.next_event(wait)) {
                    Some(Ok(Some(_))) => teams = None,
                    Some(Ok(None))
                        if teams.is_some()
                            && checked.is_some_and(|at| at.elapsed() < TEAM_RECHECK) =>
                    {
                        continue;
                    }
                    Some(Ok(None)) => {}
                    _ => {
                        events = None;
                        continue;
                    }
                }
                checked = Some(Instant::now());
                let read = teams.is_none();
                if read {
                    let Some(Ok(listed)) = events
                        .as_ref()
                        .map(|client| client.request_timeout(&Teams {}, CALL_TIMEOUT))
                    else {
                        events = None;
                        continue;
                    };
                    teams = Some(listed);
                }
                let current = state_stamp(&shared);
                if !read && stamp == Some(current) {
                    continue;
                }
                stamp = Some(current);
                let Some(teams) = &teams else {
                    continue;
                };
                let placements = placements(&bindings(&shared), teams);
                shared.hub.lock().set_teams(placements);
                shared.hub.changed.notify_all();
            }
        })?;
    Ok(())
}

/// Shows each chat's state as soon as the worker announces it changed: the
/// router renames the chat too, but only after its saves, each an fsync,
/// which a busy disk holds for seconds. Lists the agents on each `agents`
/// event and gives the hub their states (`set_live_states`), and the owner's
/// manual order and pins on theirs; persists nothing.
pub(super) fn watch_states(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-states".into())
        .spawn(move || {
            let mut events: Option<vendetta_protocol_rt::Client> = None;
            while !shared.stop.load(Ordering::Acquire) {
                let Some(fresh) = resubscribe(
                    &shared,
                    &mut events,
                    &[
                        vendetta_protocol::Topic::Agents,
                        vendetta_protocol::Topic::Order,
                        vendetta_protocol::Topic::Pins,
                    ],
                ) else {
                    continue;
                };
                let mut read_agents = fresh;
                let mut read_order = fresh;
                let mut read_pins = fresh;
                if !fresh {
                    match events.as_ref().map(|client| client.next_event(QUIET)) {
                        Some(Ok(Some(vendetta_protocol::Event::Order))) => {
                            read_order = true;
                        }
                        Some(Ok(Some(vendetta_protocol::Event::Pins))) => {
                            read_pins = true;
                        }
                        Some(Ok(Some(vendetta_protocol::Event::Resync))) => {
                            read_agents = true;
                            read_order = true;
                            read_pins = true;
                        }
                        Some(Ok(Some(_))) => {
                            read_agents = true;
                        }
                        Some(Ok(None)) => continue,
                        _ => {
                            events = None;
                            continue;
                        }
                    }
                }
                if read_agents {
                    let Some(Ok(listed)) = events
                        .as_ref()
                        .map(|client| client.call_timeout("list_agents", json!({}), CALL_TIMEOUT))
                    else {
                        events = None;
                        continue;
                    };
                    let states = live_states(&listed);
                    let headless = live_headless(&listed);
                    let processes = listed_processes(&listed);
                    let mut hub = shared.hub.lock();
                    hub.set_live_states(&states);
                    hub.set_live_headless(&headless);
                    hub.set_processes(processes);
                    drop(hub);
                    live_text::listed(&shared);
                    shared.hub.changed.notify_all();
                }
                if read_order
                    && let Some(Ok(reply)) = events
                        .as_ref()
                        .map(|client| client.call_timeout("agent_order", json!({}), CALL_TIMEOUT))
                    && let Ok(parsed) =
                        serde_json::from_value::<vendetta_protocol::rpc::teams::AgentOrder>(reply)
                {
                    shared.hub.lock().set_order(parsed.order);
                    shared.hub.changed.notify_all();
                }
                if read_pins
                    && let Some(Ok(pins)) = events.as_ref().map(|client| {
                        client.request_timeout(
                            &vendetta_protocol::rpc::teams::GetPins {},
                            CALL_TIMEOUT,
                        )
                    })
                {
                    shared.hub.lock().set_owner_pins(pins);
                    shared.hub.changed.notify_all();
                }
            }
        })?;
    Ok(())
}

/// Each listed agent's process key by conversation key.
fn listed_processes(listed: &Value) -> std::collections::HashMap<String, String> {
    listed["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|agent| {
            Some((
                agent["conversation_key"].as_str()?.to_owned(),
                agent["process_key"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

/// Conversation keys of listed live agents running headless, regardless of
/// state (including Unknown, which [`live_states`] leaves to the router).
pub(super) fn live_headless(listed: &Value) -> std::collections::HashSet<String> {
    listed["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let agent: crate::router::Agent = serde_json::from_value(value.clone()).ok()?;
            agent.headless.then_some(agent.conversation_key)
        })
        .collect()
}

/// Each listed agent's state by conversation key, as its chat's name shows
/// it, with its turn's start; agents whose state is unknown are left to the
/// router.
pub(super) fn live_states(listed: &Value) -> std::collections::HashMap<String, crate::app::Live> {
    listed["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let agent: crate::router::Agent = serde_json::from_value(value.clone()).ok()?;
            let symbol = crate::router::live_symbol(&agent)?;
            let (state, _) = crate::app::parse_name(&format!("{symbol} chat"));
            let turn_started_ms = agent.turn_started_ms;
            Some((
                agent.conversation_key,
                crate::app::Live {
                    state,
                    turn_started_ms,
                    permission_mode: agent.permission_mode,
                    choice_ms: agent.choice_ms,
                    compacting_ms: agent.compacting_ms,
                    headless: agent.headless,
                    running_jobs: agent.running_jobs,
                    team_member: agent.team_member,
                },
            ))
        })
        .collect()
}

/// Names, sizes, and modification times of the app routers' state files,
/// where [`bindings`] reads the chats.
pub(super) fn state_stamp(shared: &Shared) -> u64 {
    use std::hash::{Hash, Hasher};
    use std::os::unix::fs::MetadataExt;
    let mut files: Vec<_> = std::fs::read_dir(&shared.directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("messaging-app-") && name.ends_with(".json")) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            Some((
                name,
                meta.ino(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec(),
            ))
        })
        .collect();
    files.sort();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    files.hash(&mut hasher);
    hasher.finish()
}

/// Each bound chat's place in the core's `teams`.
pub(super) fn placements(
    bindings: &std::collections::HashMap<String, Value>,
    teams: &vendetta_protocol::rpc::teams::TeamsView,
) -> std::collections::HashMap<String, crate::app::Placement> {
    let chats: std::collections::HashMap<&str, &str> = bindings
        .iter()
        .filter_map(|(topic, binding)| {
            Some((binding["conversation_key"].as_str()?, topic.as_str()))
        })
        .collect();
    let mut placements: std::collections::HashMap<String, crate::app::Placement> =
        std::collections::HashMap::new();
    for team in &teams.teams {
        if let Some(topic) = chats.get(team.manager.as_str()) {
            let place = placements.entry((*topic).to_owned()).or_default();
            place.manager = true;
            place.team_updates = Some(team.team_updates);
        }
    }
    for (member, managers) in &teams.managers {
        let Some(topic) = chats.get(member.as_str()) else {
            continue;
        };
        placements.entry((*topic).to_owned()).or_default().managers = managers
            .iter()
            .filter_map(|key| chats.get(key.as_str()))
            .map(|topic| (*topic).to_owned())
            .collect();
    }
    placements
}

/// How often the features devices see are compared with what they were.
#[cfg(not(test))]
const FEATURES_TICK: Duration = Duration::from_secs(1);
#[cfg(test)]
const FEATURES_TICK: Duration = Duration::from_millis(50);

/// Keeps the features devices see current: narration comes and goes with the
/// speech service's offer, asked every [`crate::VOICE_RECHECK`] (`crate::voice_recheck()`), and
/// transcription with the router's answer; any change reaches every device
/// as a `features` event, so none reconnects for it.
pub(super) fn watch_voice(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-voice".into())
        .spawn(move || {
            let mut shown = serde_json::to_string(&shared.features()).unwrap_or_default();
            let mut checked = Instant::now();
            let recheck = crate::voice_recheck();
            while !shared.stop.load(Ordering::Acquire) {
                thread::sleep(FEATURES_TICK);
                if checked.elapsed() >= recheck {
                    checked = Instant::now();
                    let client = client(&shared).ok();
                    shared.tasks.store(
                        client.as_deref().is_some_and(tasks_served_by),
                        Ordering::Relaxed,
                    );
                    shared.worker_outdated.store(
                        client.as_deref().is_some_and(worker_outdated),
                        Ordering::Relaxed,
                    );
                    let offered = client.as_deref().and_then(crate::narration::offered_by);
                    let mut narrator = shared.narrator.lock().unwrap();
                    match (offered, narrator.is_some()) {
                        (Some(piece_chars), false) => {
                            *narrator = Some(Arc::new(crate::narration::narrator(
                                &shared.control,
                                &shared.directory,
                                shared.rewrite.as_ref(),
                                piece_chars,
                            )));
                        }
                        // A reading under way keeps the narrator it started with.
                        (None, true) => *narrator = None,
                        _ => {}
                    }
                    drop(narrator);
                    let (n_away, t_away) =
                        client.as_deref().map(speech_away).unwrap_or((None, None));
                    *shared.narration_away.lock().unwrap() =
                        if offered.is_none() { n_away } else { None };
                    *shared.transcription_away.lock().unwrap() = t_away;
                }
                let features = shared.features();
                let text = serde_json::to_string(&features).unwrap_or_default();
                if text != shown {
                    shown = text;
                    shared
                        .hub
                        .lock()
                        .emit(json!({"type": "features", "features": features}));
                    shared.hub.changed.notify_all();
                }
            }
        })?;
    Ok(())
}

/// Whether the speech service's narration or transcription is on an offline
/// computer, from `services`'s `away` list.
fn speech_away(client: &vendetta_protocol_rt::Client) -> (Option<String>, Option<String>) {
    let Ok(listed) = client.call_timeout("services", json!({}), CALL_TIMEOUT) else {
        return (None, None);
    };
    let mut narration = None;
    let mut transcription = None;
    for entry in listed["away"].as_array().into_iter().flatten() {
        if entry["service"] != vendetta_protocol::services::SPEECH {
            continue;
        }
        let Some(message) = entry["message"].as_str() else {
            continue;
        };
        let methods = entry["methods"].as_array();
        let has = |name: &str| {
            methods
                .into_iter()
                .flatten()
                .any(|m| m.as_str() == Some(name))
        };
        if narration.is_none() && has("narrate_start") {
            narration = Some(message.to_owned());
        }
        if transcription.is_none() && has("transcribe") {
            transcription = Some(message.to_owned());
        }
    }
    (narration, transcription)
}

/// Whether the worker says an install has replaced the binary it runs; a
/// worker that cannot say is taken as current.
fn worker_outdated(client: &vendetta_protocol_rt::Client) -> bool {
    client
        .call_timeout("worker_status", json!({}), CALL_TIMEOUT)
        .is_ok_and(|status| {
            status["replaced_binary"]
                .as_str()
                .is_some_and(|path| !path.is_empty())
        })
}

/// How often the devices in command mode are compared with what the worker holds, while there
/// are any.
const COMMAND_CHECK: Duration = Duration::from_millis(250);

/// Keeps the worker's command mode in step with the devices in it here
/// (`set_command_mode`), over one connection: the worker forgets a
/// connection's devices when it ends, so a new one sends them all again.
pub(super) fn watch_command_mode(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-command-mode".into())
        .spawn(move || {
            let mut worker: Option<vendetta_protocol_rt::Client> = None;
            let mut held = std::collections::BTreeSet::<String>::new();
            let mut wanted = held.clone();
            let changed = shared.hub.lock().command_changed.clone();
            while !shared.stop.load(Ordering::Acquire) {
                let none = held.is_empty() && wanted.is_empty();
                changed.wait(if none { QUIET } else { COMMAND_CHECK });
                if worker
                    .as_ref()
                    .is_some_and(vendetta_protocol_rt::Client::closed)
                {
                    worker = None;
                    held.clear();
                }
                wanted = shared.hub.lock().command_devices();
                if wanted == held {
                    continue;
                }
                if worker.is_none() {
                    worker =
                        vendetta_protocol_rt::Client::connect(&shared.control, "messaging").ok();
                    if worker.is_none() {
                        thread::sleep(Duration::from_secs(2));
                        continue;
                    }
                }
                let Some(client) = worker.as_ref() else {
                    continue;
                };
                let changes: Vec<(String, bool)> = held
                    .difference(&wanted)
                    .map(|device| (device.clone(), false))
                    .chain(
                        wanted
                            .difference(&held)
                            .map(|device| (device.clone(), true)),
                    )
                    .collect();
                for (device, on) in changes {
                    let request = vendetta_protocol::rpc::agents::SetCommandMode {
                        device: device.clone(),
                        on,
                    };
                    match client.request_timeout(&request, Duration::from_secs(10)) {
                        Ok(_) if on => {
                            held.insert(device);
                        }
                        Ok(_) => {
                            held.remove(&device);
                        }
                        Err(error) => {
                            eprintln!("Command mode not set in the worker: {error:#}");
                            client.close();
                            break;
                        }
                    }
                }
            }
        })?;
    Ok(())
}

/// Takes the worker's waiting command feed events for a send to the Master:
/// the notice the prompt ends with. `None` when nothing waits or the worker
/// cannot be reached; those events then reach the Master in the feed's prompt.
pub(super) fn feed_notice(shared: &Shared) -> Option<String> {
    let taken =
        vendetta_protocol_rt::Client::connect(&shared.control, "messaging").and_then(|client| {
            client.request_timeout(
                &vendetta_protocol::rpc::agents::CommandFeedTake {},
                Duration::from_secs(5),
            )
        });
    match taken {
        Ok(taken) => taken.notice,
        Err(error) => {
            eprintln!("Command feed not taken from the worker: {error:#}");
            None
        }
    }
}

/// The list's projects without chats are read at most this often.
const KNOWN_PROJECTS_EVERY: Duration = Duration::from_secs(2);

/// Gives the hub the projects home lists with no chats (`list.rs`): this
/// person's sandbox projects, the history's, and the project files', read
/// again when the worker announces any changed.
pub(super) fn watch_known_projects(shared: Arc<Shared>) -> Result<()> {
    use vendetta_protocol::Topic;
    thread::Builder::new()
        .name("app-list-projects".into())
        .spawn(move || {
            let mut events: Option<vendetta_protocol_rt::Client> = None;
            let mut read: Option<Instant> = None;
            while !shared.stop.load(Ordering::Acquire) {
                let Some(fresh) = resubscribe(
                    &shared,
                    &mut events,
                    &[Topic::Sandboxes, Topic::History, Topic::ProjectFiles],
                ) else {
                    continue;
                };
                let client = events.as_ref().expect("connected");
                if !fresh {
                    match client.next_event(QUIET) {
                        Ok(Some(_)) => {}
                        Ok(None) => continue,
                        Err(_) => {
                            events = None;
                            continue;
                        }
                    }
                    // A burst of changes is read once.
                    if let Some(at) = read {
                        thread::sleep(KNOWN_PROJECTS_EVERY.saturating_sub(at.elapsed()));
                    }
                    if client.drain_events().is_err() {
                        events = None;
                        continue;
                    }
                }
                read = Some(Instant::now());
                // A part the worker does not answer keeps what was read last.
                let mut known = shared.hub.lock().known_projects();
                known_projects(client, &mut known);
                shared.hub.lock().set_known_projects(known);
                shared.hub.changed.notify_all();
            }
        })?;
    Ok(())
}

/// The projects of this person's own ended conversations, the newest updated
/// first. What another shares is listed as the share, never as one of theirs.
pub(super) fn ended_projects(entries: &Value) -> Vec<String> {
    let mut entries = super::projections::history_entries(entries);
    entries.retain(|entry| {
        entry.state == wire::TopicState::Exited
            && !entry.project.is_empty()
            && entry.shared.is_none()
    });
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_ms));
    let mut projects: Vec<String> = Vec::new();
    for entry in entries {
        if !projects.contains(&entry.project) {
            projects.push(entry.project);
        }
    }
    projects
}

/// The projects home lists with no chats, as the worker knows them: each
/// part it answers replaces `known`'s.
fn known_projects(
    client: &vendetta_protocol_rt::Client,
    known: &mut crate::app::list::KnownProjects,
) {
    if let Ok(listed) = client.request_timeout(
        &vendetta_protocol::rpc::people::SandboxProjects::default(),
        CALL_TIMEOUT,
    ) {
        known.sandboxes = crate::app::list::KnownProjects::sandboxes_of(listed);
    }
    if let Ok(listed) = client.call_timeout("list_history", json!({}), CALL_TIMEOUT) {
        known.history = ended_projects(&listed["entries"]);
    }
    if let Ok(files) = client.call_timeout("project_files", json!({}), CALL_TIMEOUT) {
        known.files.clear();
        for file in files["files"].as_array().into_iter().flatten() {
            if let Some(project) = file["project"].as_str().filter(|p| !p.is_empty())
                && !known.files.iter().any(|p| p == project)
            {
                known.files.push(project.to_owned());
            }
        }
    }
}

/// How often each chat's change totals and pull request are read.
#[cfg(not(test))]
const GIT_EVERY: Duration = Duration::from_secs(30);
#[cfg(test)]
const GIT_EVERY: Duration = Duration::from_millis(50);

/// Reads each chat's change totals and pull request from the `diff` plugin
/// (`chats_git`), through the worker, every [`GIT_EVERY`]: one bounded call on
/// a connection of its own, never on the router's path. A worker without the
/// plugin answers an error, which shows nothing.
pub(super) fn watch_git(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-git".into())
        .spawn(move || {
            let mut client: Option<vendetta_protocol_rt::Client> = None;
            let mut next = Instant::now();
            while !shared.stop.load(Ordering::Acquire) {
                thread::sleep(next.saturating_duration_since(Instant::now()));
                next = Instant::now() + GIT_EVERY;
                if client.as_ref().is_none_or(|client| client.closed()) {
                    client =
                        vendetta_protocol_rt::Client::connect(&shared.control, "messaging").ok();
                }
                let Some(connected) = &client else {
                    continue;
                };
                let answer = connected.call_timeout(
                    "service_call",
                    json!({"service": "diff", "method": "chats_git"}),
                    Duration::from_secs(8),
                );
                // A failed or unreadable answer keeps what is shown; only a list, even an empty one, replaces it.
                let Some(answer) = answer.ok().filter(|value| value["chats"].is_array()) else {
                    continue;
                };
                if shared.hub.lock().set_git(git_of(&answer)) {
                    shared.hub.changed.notify_all();
                }
            }
        })?;
    Ok(())
}

/// The `diff` plugin's `chats_git` answer by conversation key.
pub(super) fn git_of(answer: &Value) -> std::collections::HashMap<String, wire::TopicGit> {
    let state = |text: &str| match text {
        "merged" => Some(wire::PullState::Merged),
        "closed" => Some(wire::PullState::Closed),
        "open" => Some(wire::PullState::Open),
        _ => None,
    };
    answer["chats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|chat| {
            let pr = chat["pr"]["number"]
                .as_u64()
                .and_then(|number| u32::try_from(number).ok())
                .zip(chat["pr"]["state"].as_str().and_then(state));
            let git = wire::TopicGit {
                added: u32::try_from(chat["added"].as_u64()?).ok()?,
                removed: u32::try_from(chat["removed"].as_u64()?).ok()?,
                pr: pr.map(|(number, state)| wire::TopicPull { number, state }),
            };
            (git.added > 0 || git.removed > 0 || git.pr.is_some())
                .then(|| Some((chat["owner"].as_str()?.to_owned(), git)))
                .flatten()
        })
        .collect()
}

#[cfg(test)]
mod git_tests {
    use super::*;

    #[test]
    fn the_diff_plugins_totals_read_by_conversation_key() {
        let got = git_of(&json!({"chats": [
            {"owner": "k1", "added": 14, "removed": 2, "state": "open"},
            {"owner": "k2", "added": 0, "removed": 0, "state": "merged", "pr": {"number": 412, "state": "merged"}},
            {"owner": "k3", "added": 0, "removed": 0, "state": "open"},
            {"owner": "k4", "added": 3, "removed": 0, "state": "open", "pr": {"number": 9, "state": "weird"}}]}));
        assert_eq!(got.len(), 3);
        assert_eq!(
            got["k1"],
            wire::TopicGit {
                added: 14,
                removed: 2,
                pr: None
            }
        );
        assert_eq!(
            got["k2"].pr,
            Some(wire::TopicPull {
                number: 412,
                state: wire::PullState::Merged
            })
        );
        assert_eq!(got["k4"].pr, None);
        assert!(git_of(&json!({"error": "x"})).is_empty());
    }
}
