//! The resident worker: main event loop, notification routing, hook
//! scanning, state transitions, CLI commands, and handover/config reload.

mod cli;
mod lifecycle;
mod router;
mod scanner;
#[cfg(test)]
mod tests;
mod transitions;

pub(crate) use cli::{Command, command};
pub(crate) use router::excerpt;
use vendetta_base::settings::notifications::validate;

#[cfg(test)]
use {
    router::{
        Alert, HUD_CHARS, Message, REPLY_CHARS, SANDBOX_ALERTS_PER_MINUTE, SandboxBudget, asked,
        hud_notice, turn_reply,
    },
    std::{collections::HashSet, sync::Arc, thread},
    transitions::{Observed, RUNNING_FRESH_MS, Released},
    vendetta_agents::agents::history::Entry,
    vendetta_base::settings::notifications::{Settings, visible},
};

use crate::control::server::Server;
use anyhow::{Context, Result, ensure};
use lifecycle::{adopt_handover, handover_before_exit, reload, rescan, restart_worker};
use router::{Happened, Router, held_by, sandbox_activity, shown_title};
use scanner::Scanner;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
    path::PathBuf,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};
use transitions::{Awaiting, Failure, Kept, RUNNING_REFRESH, Transitions};
use vendetta_agents::agents::group_keeper;
use vendetta_agents::agents::history::{self, Activity};
use vendetta_agents::agents::relay::{Relay, Returned};
use vendetta_base::worker_state::{Paths, WorkerState};
use vendetta_plugins::Supervisor;
pub(super) const POLL: Duration = Duration::from_secs(1);
pub(super) const EXPIRY: Duration = Duration::from_secs(60);
/// How long `vendetta notify test` waits for each plugin that delivers alerts.
pub(crate) const TEST_WAIT: Duration = Duration::from_secs(30);
/// How long an observed transition waits for a hook alert to supersede it.
pub(super) const HOLD: Duration = Duration::from_secs(3);
/// How long a due alert waits for a plugin that shows agents' replies to
/// show what it announces, so a push never arrives before its message.
pub(super) const SHOWN_WAIT: Duration = Duration::from_secs(12);
/// How often held alerts check whether their chat was shown.
pub(super) const SHOWN_POLL: Duration = Duration::from_millis(100);
/// One event of a conversation alerts once within this window, whichever source saw it first.
pub(super) const REPEAT: Duration = Duration::from_secs(20);
/// How long after the worker's start what it was still to alert the owner of
/// waits at least: one plugin may listen well before the one that pushes.
const ALERTS_GO_OUT: Duration = Duration::from_secs(10);

/// Whether `id` has the shape [`vendetta_protocol_rt::process::uuid`] gives:
/// lowercase hex in groups of 8-4-4-4-12.
fn valid_id(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| {
            group
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

struct WorkerGuard<'a> {
    paths: &'a Paths,
    id: String,
    _lock: File,
}

impl Drop for WorkerGuard<'_> {
    fn drop(&mut self) {
        if self
            .paths
            .load::<WorkerState>("status.json")
            .ok()
            .flatten()
            .is_some_and(|state| state.id == self.id)
        {
            let _ = fs::remove_file(self.paths.dir.join("status.json"));
        }
        if self
            .paths
            .load::<String>("stop.json")
            .ok()
            .flatten()
            .is_some_and(|id| id == self.id)
        {
            let _ = fs::remove_file(self.paths.dir.join("stop.json"));
        }
    }
}

/// Why this host's agents could have no native bridge: its helper binds no
/// socket under a longer state folder. A worker that never runs one, as most
/// tests', still works; a person's never does, their agents being in sandboxes.
fn bridges_unusable() -> Result<Option<anyhow::Error>> {
    if vendetta_base::settings::person::is_person() {
        return Ok(None);
    }
    let directory = vendetta_harness::native::directory()?;
    Ok(vendetta_harness::native::check_directory(&directory).err())
}

/// Saves what the next worker goes on from, once it changed or grew old.
fn keep<T: Send + 'static>(
    transitions: &Transitions,
    relay: Option<&Relay<T>>,
    kept: &mut Option<(Kept, Instant)>,
    dir: &Path,
) {
    let relaying = relay.map(Relay::waiting).unwrap_or_default();
    let mut next = transitions.kept(&relaying, chrono::Utc::now().timestamp_millis());
    next.owed = relay.map(Relay::owed).unwrap_or_default();
    let current = kept.as_ref().is_some_and(|(last, at)| {
        let saved_ms = last.saved_ms;
        at.elapsed() < RUNNING_REFRESH
            && *last
                == Kept {
                    saved_ms,
                    ..next.clone()
                }
    });
    if current {
        return;
    }
    if let Err(error) = next.save(dir) {
        eprintln!("Running turns not kept: {error:#}");
    }
    *kept = Some((next, Instant::now()));
}

pub(crate) fn run(
    paths: &Paths,
    config_path: Option<PathBuf>,
    startup_id: Option<String>,
) -> Result<()> {
    if let Some(error) = bridges_unusable()? {
        eprintln!("{error:#}");
    }
    crate::plugins::install::first_party::warn_unusable_programs("the worker");
    // The file it watches: the one it loaded, else where one would be.
    let watched = match &config_path {
        Some(path) => path.clone(),
        None => std::path::absolute(vendetta_base::config::default_path())?,
    };
    let mut current = crate::worker::config_reload::Loaded::read(&watched)?;
    crate::worker::config_reload::warn_unknown(&watched, &current.unknown);
    vendetta_base::settings::placement::warn_ignored(
        &vendetta_base::settings::placement::own_rules(&watched),
        current.config.coordinator.is_some(),
    );
    vendetta_base::placement::configure(&current.config);
    // The loop's sleep: `vendetta notify stop` (stop.json) wakes it, as do a
    // config trigger and a plugin's health, which it acts on at once.
    let mut stopping = vendetta_base::file_wake::Wake::named("stop.json");
    let nudge = stopping.nudge();
    let triggers = crate::worker::config_reload::start(watched.clone(), nudge.clone())?;
    let config = current.config.clone();
    // Detached startup already holds this gate in its parent. Foreground startup
    // takes it itself, so start/stop cannot observe stale state during initialization.
    let mut launch = if startup_id.is_none() {
        Some(paths.launch_lock()?)
    } else {
        None
    };
    let lock = paths
        .worker_lock()?
        .context("Notification worker is already running")?;
    let id = startup_id.map_or_else(vendetta_protocol_rt::process::uuid, Ok)?;
    ensure!(valid_id(&id), "Invalid notification startup identifier");
    let guard = WorkerGuard {
        paths,
        id: id.clone(),
        _lock: lock,
    };
    let mut state = WorkerState {
        id,
        pid: std::process::id(),
        started_ms: chrono::Utc::now().timestamp_millis(),
        ready: false,
        plugins: BTreeMap::new(),
        reasons: BTreeMap::new(),
        keys: BTreeMap::new(),
    };
    paths.save_status(&state)?;
    let supervision = crate::plugins::supervision()
        .with_health_changed(std::sync::Arc::new(move || nudge.wake()));
    crate::tools::pipe::install(supervision.clone());
    let plugins_enabled = vendetta_plugins::enabled_plugins(&config.plugins)
        .next()
        .is_some();
    crate::control::server::begin_listing();
    let keeps_groups = config.has_groups();
    if keeps_groups {
        group_keeper::begin();
    }
    vendetta_agents::agents::message_log::begin();
    vendetta_agents::agents::homes::started();
    // The owner's open question is there for the first client that asks.
    vendetta_people::secrets::worker().check_pending();
    let control = match Server::start(config.tmux_socket(), supervision.clone()) {
        Ok(server) => {
            server.offer_actions(crate::chooser::shortcut::actions(config_path.as_deref())?);
            // Project sandboxes: linked here, listed and reached through this socket.
            if vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV).is_none() {
                vendetta_people::people::sandboxes::link::start(
                    config_path.clone(),
                    server.publisher(),
                );
                // People on this host: links to their workers, and theirs to this one.
                vendetta_people::people::peers::start(server.peer_context(config.tmux_socket()));
                // Jobs the apps start: instances and sandbox projects.
                vendetta_people::people::admin::start(server.publisher());
                // The coordinator this worker joined, if any.
                crate::worker::credentials::install(server.publisher());
                adopt_handover();
                crate::worker::proxies::watch();
                crate::worker::coordinator::start(
                    config_path.clone(),
                    server.publisher(),
                    server.fleet_hooks(),
                );
            }
            // [owner] agents_may, confirmed on a card in an agent's chat.
            vendetta_people::secrets::worker()
                .install_owner_agents(std::sync::Arc::new(crate::control::delegated::Card));
            // Plugins the config turns on and this worker lacks.
            crate::plugins::install::auto::start();
            vendetta_base::serving();
            // The sharing store, whoever wrote it: `sharing` when it changed.
            vendetta_people::people::sharing::watch(server.publisher());
            // Which targets take the coordinator's Claude login: their sockets here.
            crate::worker::proxies::watch();
            Some(server)
        }
        Err(error) if plugins_enabled => {
            return Err(error.context("Start the control socket that plugins need"));
        }
        Err(error) => {
            eprintln!("Control socket unavailable: {error:#}");
            None
        }
    };
    // Plugins a reload turns on later start here too.
    let mut supervisor = match control.as_ref() {
        Some(server) => Some({
            crate::plugins::configure_harnesses(&config);
            crate::plugins::judge(&config, &current.raw);
            Supervisor::start(
                &config.plugins,
                &current.raw,
                server.path(),
                config_path.as_deref(),
                &supervision,
                crate::builtin_commands(),
            )?
        }),
        None => None,
    };
    let owner_alert = control.as_ref().map(Server::owner_alert);
    let mut reported: Option<String> = None;
    let mut restart = None;
    let mut scanner = Scanner::new(state.started_ms);
    let kept = Kept::load(&paths.dir);
    if let Some(kept) = &kept {
        vendetta_agents::agents::relay::resume_told(&kept.heard);
    }
    let owed = kept.as_ref().map(|kept| kept.owed.clone());
    let mut transitions = Transitions::resumed(kept, chrono::Utc::now().timestamp_millis());
    let mut kept: Option<(Kept, Instant)> = None;
    let mut awaiting = Awaiting::default();
    let started = Instant::now();
    let alerts_go_out = vendetta_protocol::timer("ALERTS_GO_OUT", ALERTS_GO_OUT);
    let listings = control.as_ref().map(Server::watch_agents);
    // A muted member's alerts go to its manager, through the control socket.
    let relay = match &control {
        Some(_) => {
            let relay = Relay::start(config.tmux_socket())?;
            relay.resume(owed.unwrap_or_default());
            Some(relay)
        }
        None => None,
    };
    // While a device is in command mode, the Master hears of the owner's agents.
    let feed = match &control {
        Some(_) => Some(vendetta_agents::agents::command_feed::Feed::start(
            config.tmux_socket(),
        )?),
        None => None,
    };
    // The owner's `[auto_delete]`, reread each pass: a pass deletes nothing while it is off.
    vendetta_agents::agents::auto_delete::start(config.tmux_socket())?;
    // The message log of this computer's conversations.
    vendetta_agents::agents::message_log::start()?;
    // `[harnesses] resume_after_limit`, reread each check.
    vendetta_agents::agents::limit_resume::start(
        config.tmux_socket(),
        control.as_ref().map(Server::scans),
    )?;
    // A refused login renewed since, and `[harnesses] restart_stale_when_idle`.
    vendetta_agents::agents::restarts::start(
        config.tmux_socket(),
        control.as_ref().map(Server::scans),
    )?;
    let members = cfg!(test) && vendetta_instance::var_os("VENDETTA_TEST_GROUP_MEMBERS").is_some();
    vendetta_agents::agents::group_members::switch(config.features.groups || members);
    // Messages saved before they are given.
    crate::control::methods::start_inbox(
        config.tmux_socket(),
        control.as_ref().map(Server::scans),
    )?;
    // Chats that move to or from this computer.
    crate::worker::moves::start(
        config.tmux_socket(),
        control.as_ref().map(Server::scans),
        control.as_ref().map(Server::owner_alert),
    )?;
    // First messages and briefs the last worker held and never sent.
    vendetta_agents::agents::held::recover();
    // Private folders `vendetta secret exec` left when killed.
    vendetta_secrets::sweep::start()?;
    // Project files' declared agents and schedules, kept running and in step.
    if let Some(server) = &control {
        vendetta_projects::projects::reconcile::start(
            config.tmux_socket(),
            server.agent_watcher(),
            server.owner_project_alert(),
            Some(server.scans()),
        )?;
        vendetta_people::secrets::start(
            server.owner_alert(),
            server.owner_notice(),
            config.tmux_socket(),
        )?;
        vendetta_agents::agents::annotations::publish_with(server.publisher());
        vendetta_agents::agents::pictures::publish_with(server.publisher());
        vendetta_agents::agents::message_log::publish_with(server.publisher());
        if keeps_groups {
            let here = group_keeper::Here {
                tmux_socket: config.tmux_socket(),
                scans: server.scans(),
                publish: server.publisher(),
                tell: server.owner_group_alert(),
                people: Box::new(vendetta_people::people::peers::groups::all),
            };
            let watch = server.agent_watcher();
            group_keeper::start(here, move || watch())?;
        }
    }
    let directory = history::directory();
    // The loop wakes with every change in the state folder, many a second
    // while agents work; the history folder's ~1,400 journals are listed
    // again only once it changed (a hook journal unchanged is skipped anyway).
    let mut history_changes = vendetta_base::file_wake::Changes::default();
    vendetta_agents::agents::harness_link::forbid_calls_on_this_thread();
    // `vendetta notify stop` is answered at once, not at the loop's next tick.
    let state_dir = std::collections::HashSet::from([paths.dir.clone()]);
    stopping.watch(&state_dir);
    let heartbeat =
        vendetta_protocol_rt::Heartbeat::new("Notification worker", Duration::from_secs(120));
    loop {
        heartbeat.beat();
        if paths
            .load::<String>("stop.json")?
            .is_some_and(|id| id == guard.id)
        {
            break;
        }
        for trigger in triggers.try_iter() {
            let asked = match trigger {
                crate::worker::config_reload::Trigger::Changed => None,
                crate::worker::config_reload::Trigger::Asked(reply) => Some(reply),
                crate::worker::config_reload::Trigger::Rescan => {
                    if let Some(supervisor) = supervisor.as_mut() {
                        rescan(&current, supervisor);
                    }
                    continue;
                }
            };
            let result = reload(&watched, &mut current, supervisor.as_mut());
            crate::worker::plugin_keys::changed();
            match &result {
                Ok(outcome) => {
                    if asked.is_some() || !outcome.sections.is_empty() {
                        eprintln!("{}", outcome.summary());
                    }
                    // Plugins it now turns on and this worker lacks are read now,
                    // not at the install pass's next tick.
                    if outcome.sections.contains("plugins") {
                        crate::plugins::install::auto::reconcile_soon();
                    }
                    if let Some(problem) = vendetta_protocol_rt::config::coordinator_problem() {
                        let text =
                            crate::worker::config_reload::alert_text(&anyhow::anyhow!("{problem}"));
                        if reported.as_deref() != Some(text.as_str()) {
                            if let Some(alert) = &owner_alert {
                                alert("Vendetta config", &text);
                            }
                            reported = Some(text);
                        }
                    } else {
                        reported = None;
                    }
                    if restart.is_none() {
                        restart.clone_from(&outcome.restart);
                    }
                }
                Err(error) => {
                    eprintln!("Config {} not applied: {error:#}", watched.display());
                    let text = crate::worker::config_reload::alert_text(error);
                    if reported.as_deref() != Some(text.as_str()) {
                        if let Some(alert) = &owner_alert {
                            alert("Vendetta config", &text);
                        }
                        reported = Some(text);
                    }
                }
            }
            if let Some(reply) = asked {
                let _ = reply.try_send(
                    result
                        .map(|outcome| outcome.answer())
                        .map_err(|error| format!("{error:#}")),
                );
            }
        }
        if restart.is_some() {
            break;
        }
        let router = Router {
            settings: &current.config.notifications,
            master: current
                .config
                .master
                .on()
                .then_some(vendetta_protocol::CHATS),
            control: control.as_ref(),
            relay: relay.as_ref(),
            feed: feed.as_ref(),
        };
        if history_changes.maybe(&directory) {
            scanner.scan_with(
                &directory,
                chrono::Utc::now().timestamp_millis(),
                |entry, remaining, turn_started_ms| {
                    let Some(activity) = entry.activity else {
                        return;
                    };
                    let key = vendetta_protocol::conversation_key(
                        &entry.boot,
                        &entry.provider,
                        entry.pid,
                        &entry.process_start,
                        &entry.session_id,
                    );
                    // Named by its project's record, which a worktree shares.
                    let shown = vendetta_projects::projects::registry::shown_name(&entry.cwd)
                        .unwrap_or_else(|| entry.project.clone());
                    let process = vendetta_protocol::process_key(
                        &entry.boot,
                        &entry.provider,
                        entry.pid,
                        &entry.process_start,
                    );
                    let title = shown_title(&entry.title, &key, transitions.listed.get(&process));
                    let mut happened = Happened {
                        process,
                        key: key.clone(),
                        provider: &entry.provider,
                        activity,
                        title: &title,
                        project: &shown,
                        master: vendetta_agents::agents::master_start::is_master(
                            router.master,
                            &entry.project,
                            &entry.cwd,
                        ),
                        pane: &entry.pane,
                        session: &entry.session_id,
                        session_file: (!entry.session_file.is_empty())
                            .then(|| Path::new(&entry.session_file)),
                        detail: &entry.detail,
                        updated_ms: entry.updated_ms,
                        expiry: remaining,
                        turn_started_ms,
                        background: vendetta_agents::agents::servers::work_left(&entry),
                        // A host agent: the host's mutes say.
                        muted: false,
                        quiet: false,
                        noted: false,
                        managers_only: false,
                        next_started_ms: None,
                    };
                    // A turn told its managers while background work runs holds back
                    // nothing: the owner hears of it once that work ends.
                    let early = happened.early();
                    let at_ms = happened.updated_ms;
                    let process = happened.process.clone();
                    if activity == Activity::Error {
                        let failure = Failure {
                            chat: held_by(&key),
                            process: process.clone(),
                            turn: entry.turn.clone(),
                            at_ms,
                            owed: false,
                        };
                        let Some(noted) = transitions.failure(failure, turn_started_ms) else {
                            // Another terminal that shows its session told it.
                            transitions.ended(&process, activity, at_ms);
                            return;
                        };
                        happened.noted = noted;
                    }
                    if router.route(happened, &mut awaiting) && !early {
                        transitions.ended(&process, activity, at_ms);
                        transitions.alerted(held_by(&key), activity, Instant::now(), at_ms);
                    }
                },
            )?;
        }
        // Sandboxes' agents, as their own workers saw them: routed here, as
        // hook records are, so a turn shorter than a listing is not missed.
        for entry in vendetta_people::people::sandboxes::link::take_activity() {
            // As the host lists it: whether it is a person's Master, its pane.
            let listed = transitions.listed.get(&entry.process_key);
            let (master, pane) = listed.map_or((false, String::new()), |listed| {
                (listed.master, listed.pane.clone())
            });
            // Muted as its own worker routed it, or as the host lists it.
            let muted = entry.route.muted || listed.is_some_and(|listed| listed.muted);
            let happened = Happened {
                process: entry.process_key.clone(),
                key: entry.conversation_key.clone(),
                provider: &entry.provider,
                activity: sandbox_activity(entry.kind),
                title: &entry.title,
                project: &entry.project,
                master,
                pane: &pane,
                session: "",
                session_file: None,
                detail: &entry.text,
                updated_ms: entry.at_ms,
                expiry: EXPIRY,
                turn_started_ms: None,
                background: 0,
                muted,
                quiet: entry.route.quiet,
                noted: false,
                managers_only: false,
                next_started_ms: None,
            };
            if router.route(happened, &mut awaiting) {
                let chat = held_by(&entry.conversation_key);
                let activity = sandbox_activity(entry.kind);
                transitions.alerted(chat, activity, Instant::now(), entry.at_ms);
            }
        }
        for (process, chat, at_ms) in awaiting.quiet_ended.drain(..) {
            transitions.ended(&process, Activity::Completed, at_ms);
            transitions.quiet_ended(chat, Instant::now(), at_ms);
        }
        for listing in listings.iter().flat_map(Receiver::try_iter) {
            transitions.observe(&listing, Instant::now());
        }
        let due = transitions.due(Instant::now());
        for alert in due.iter().chain(&transitions.exits()) {
            router.route(
                Happened {
                    process: alert.process.clone(),
                    key: alert.key.clone(),
                    provider: &alert.provider,
                    activity: alert.activity,
                    title: &alert.title,
                    project: &alert.project,
                    master: alert.master,
                    pane: &alert.pane,
                    session: &alert.session,
                    session_file: None,
                    detail: &alert.detail,
                    updated_ms: alert.updated_ms,
                    expiry: EXPIRY,
                    turn_started_ms: alert.turn_started_ms,
                    background: alert.background,
                    muted: alert.muted,
                    quiet: false,
                    noted: alert.noted,
                    managers_only: alert.managers_only,
                    next_started_ms: alert.next_started_ms,
                },
                &mut awaiting,
            );
        }
        if let Some(relay) = &relay {
            let wanted = control.as_ref().is_some_and(Server::notifications_wanted);
            relay.owner_hears(wanted && started.elapsed() >= alerts_go_out);
        }
        for returned in relay.iter().flat_map(Relay::returned) {
            let alert = match returned {
                Returned::Alert(alert) => Some(alert),
                Returned::Kept(event) => router.kept_alert(&event, &transitions.listed),
                Returned::Unread => {
                    if let Some(tell) = &owner_alert {
                        tell("Team updates", vendetta_agents::agents::relay::UNREAD);
                    }
                    None
                }
            };
            if let Some(alert) = alert {
                router.alert_owner(alert, &mut awaiting);
            }
        }
        // Once this round's alerts went out: one told is never kept as owed.
        if transitions.states.is_some() {
            keep(&transitions, relay.as_ref(), &mut kept, &paths.dir);
        }
        let shown = |key: &str, updated_ms| {
            control
                .as_ref()
                .and_then(|control| control.shown(key, updated_ms))
        };
        for (message, deadline, notice) in awaiting.released(Instant::now(), shown) {
            if let (Some(id), Some(control)) = (notice, &control) {
                control.push(id, message.push(deadline));
            }
        }
        let (plugins, reasons) = supervisor
            .as_ref()
            .map(|supervisor| (supervisor.states(), supervisor.reasons()))
            .unwrap_or_default();
        let keys = crate::worker::plugin_keys::said();
        if !state.ready
            || state.plugins != plugins
            || state.reasons != reasons
            || state.keys != keys
        {
            state.keys = keys;
            state.plugins = plugins;
            state.reasons = reasons;
            state.ready = true;
            paths.save_status(&state)?;
            drop(launch.take());
        }
        let poll = if awaiting.held.is_empty() {
            vendetta_protocol::scaled(POLL)
        } else {
            SHOWN_POLL
        };
        stopping.watch(&state_dir);
        stopping.sleep(Instant::now(), Instant::now() + poll);
    }
    // What managers took since the last round is told, not owed.
    if transitions.states.is_some() {
        keep(&transitions, relay.as_ref(), &mut kept, &paths.dir);
    }
    // A call as the plugins stop (a client's listing reading titles) must not
    // wait for an on-demand harness that will not start again.
    vendetta_agents::agents::harness_plugins::stopping();
    // Calls waiting on an agent end now, not as the control server drops.
    crate::control::server::begin_stop();
    drop(supervisor);
    handover_before_exit();
    drop(control);
    drop(guard);
    if let Some(reason) = restart {
        restart_worker(&reason)?;
    }
    Ok(())
}
