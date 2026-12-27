//! Declared-agent reconciliation pass: starting/resuming due agents,
//! stopping idle ones, delivering held team updates, and updating teams/names.

use super::{
    CRASH_LOOP, HELD_FOR, IDLE_CHECK, MAX_HELD_TEXT, NAMED_WITHIN, QUICK, Reconciler, SANDBOX_GONE,
    backoff, fast, starts_per_minute,
    state::{fail, process_alive, record_live},
};
use crate::projects::file;
use crate::projects::handle::Handle;
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use vendetta_agents::agents::bindings::{self, Declared};
use vendetta_protocol::prompt_lines::TEAM_UPDATE;

impl Reconciler {
    /// Starts, resumes, notes exits, and places teams.
    pub(super) fn agents(
        &mut self,
        trust: &file::Trust,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
    ) -> Result<()> {
        let live = self.everyone();
        let store = bindings::current().map_err(anyhow::Error::msg)?;
        let now = Instant::now();
        // Whether this worker runs each folder's project's file, asked once a pass.
        let mut runs_here: HashMap<String, bool> = HashMap::new();
        while self
            .starts
            .front()
            .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60))
        {
            self.starts.pop_front();
        }
        let mut start: Option<(Declared, file::Agent, String)> = None;
        let mut idle: Vec<(Declared, Value, u64, bool)> = Vec::new();
        for declared in &store.agents {
            let key = (declared.folder.clone(), declared.id.clone());
            let found = live.iter().find(|agent| {
                ["conversation_key", "process_key"].iter().any(|field| {
                    agent[*field]
                        .as_str()
                        .is_some_and(|value| declared.names(value))
                })
            });
            if declared.superseded {
                // Kept, so the id taking it back resumes this conversation.
                continue;
            }
            if declared.untrusted || !trust.trusts(&declared.folder) {
                continue;
            }
            // Another worker runs its project's file now.
            if !*runs_here.entry(declared.folder.clone()).or_insert_with(|| {
                file::project_key(&declared.folder)
                    .is_none_or(|id| crate::projects::registry::store().runs_declared(&id))
            }) {
                continue;
            }
            // The file's agent, else (the file gone or invalid, as after a
            // restart) the binding's record, which only resumes.
            let Some((spec, project, from_file)) = self.spec_of(declared) else {
                continue;
            };
            if !from_file && declared.session_id.is_none() {
                continue;
            }
            // No place matches its `on`: it waits for one, the owner told once.
            if let Some(on) = spec
                .on
                .as_ref()
                .filter(|_| from_file && declared.place.is_none())
            {
                if self.waiting.insert(key.clone()) {
                    (self.alert)(
                        "Vendetta",
                        &format!(
                            "{} in {project} waits for a place: none matches on = {{ {} }}",
                            spec.name.as_deref().unwrap_or(&spec.id),
                            on.describe()
                        ),
                    );
                }
                continue;
            }
            self.waiting.remove(&key);
            let sandbox = self.away(declared);
            let run = self.runs.entry(key.clone()).or_default();
            let found = found.filter(|agent| {
                run.ended.is_none() || agent["process_key"].as_str() != run.ended.as_deref()
            });
            if let Some(agent) = found {
                self.asked.remove(&key);
                run.exited = None;
                run.next = None;
                run.missing_since = None;
                if run.started.is_none() {
                    run.started = Some(now);
                }
                if run
                    .started
                    .is_some_and(|at| now.duration_since(at) >= QUICK)
                {
                    run.quick = 0;
                }
                record_live(declared, agent)?;
                match spec.idle_stop {
                    Some(timeout) if sandbox.is_none() => {
                        idle.push((declared.clone(), agent.clone(), timeout, spec.manager));
                    }
                    _ => run.idle = None,
                }
                continue;
            }
            if let Some((_, up)) = sandbox {
                // A stopped or unreachable sandbox's agents wait for it: nothing
                // there exits or starts, and nothing starts the sandbox.
                if !up {
                    run.missing_since = None;
                    continue;
                }
                if declared.process_key.is_some() && declared.starting.is_none() {
                    let since = *run.missing_since.get_or_insert(now);
                    if now.duration_since(since)
                        < vendetta_protocol::deadline("SANDBOX_GONE", SANDBOX_GONE)
                    {
                        continue;
                    }
                }
            } else if process_alive(declared.process_key.as_deref()) {
                // Not listed yet, or its host is restarting: not an exit.
                if declared.conversation_key.is_none()
                    && run
                        .started
                        .is_some_and(|at| now.duration_since(at) >= NAMED_WITHIN)
                {
                    run.note = Some("its provider named no conversation in time".into());
                }
                continue;
            }
            if declared.paused
                || declared.failed.is_some()
                || declared.starting.is_some()
                || declared.idle_stopped
            {
                run.started = None;
                run.idle = None;
                continue;
            }
            // It ran, but never named its conversation: a fresh start would
            // leave that one behind, so the owner decides.
            if declared.session_id.is_none() && declared.process_key.is_some() {
                run.started = None;
                fail(declared, "start_uncertain")?;
                continue;
            }
            // Gone: a quick exit counts toward a crash loop.
            if let Some(started) = run.started.take() {
                run.exited = Some(now);
                run.ended.clone_from(&declared.process_key);
                if now.duration_since(started) < QUICK {
                    run.quick += 1;
                } else {
                    run.quick = 0;
                }
                run.next = Some(now + backoff(run.quick));
                if run.quick >= CRASH_LOOP {
                    fail(declared, "crash_loop")?;
                    (self.alert)(
                        "Vendetta",
                        &format!(
                            "{} in {} keeps exiting; it is stopped until you start it again",
                            spec.name.as_deref().unwrap_or(&spec.id),
                            project
                        ),
                    );
                    continue;
                }
            }
            if run.next.is_some_and(|next| now < next) {
                continue;
            }
            // A member waits for its manager's start.
            if let Some(manager) = &spec.managed_by
                && store.agents.iter().any(|other| {
                    other.folder == declared.folder
                        && other.id == *manager
                        && other.active()
                        && other.starting.is_some()
                })
            {
                continue;
            }
            if start.is_none() && self.starts.len() < starts_per_minute() {
                start = Some((declared.clone(), spec, project));
            }
        }
        let start = start.filter(|(declared, ..)| !self.stopped_there(declared));
        if let Some((declared, spec, project)) = start
            && vendetta_base::config::load_current().is_ok()
        {
            self.starts.push_back(now);
            heartbeat.beat();
            self.started = true;
            self.launch(&declared, &spec, &project, &store, heartbeat)?;
            heartbeat.beat();
        }
        self.deliver_held(&live, &store, heartbeat);
        self.idle_stops(idle, &live, heartbeat)?;
        self.teams_and_names(heartbeat)?;
        Ok(())
    }

    /// Whether someone stopped this agent where it runs, away from here, as
    /// the worker there says: it is paused then, as a close pauses it. That
    /// worker may be one that cannot tell this one, on a host another made.
    fn stopped_there(&mut self, declared: &Declared) -> bool {
        let key = (declared.folder.clone(), declared.id.clone());
        let Some(process) = declared.process_key.as_deref() else {
            return false;
        };
        if self.asked.contains(&key) || self.away(declared).is_none() {
            return false;
        }
        let gone = self
            .routed()
            .and_then(|control| control.call("process_gone", json!({"process_key": process})));
        if !gone.is_ok_and(|gone| gone["ended"] == "stopped") {
            return false;
        }
        let conversation = declared.conversation_key().unwrap_or_default();
        if let Err(error) = bindings::pause(&[[conversation, process]]) {
            eprintln!("Project files: {}: not paused: {error:#}", key.1);
        }
        true
    }

    /// Stops declared agents their file lets stop once idle for their
    /// timeout: idle as `close_idle_agent` judges it, its activity key
    /// unchanged all that time, and, for a manager, no member of its team
    /// at work. Each is checked every `IDLE_CHECK`.
    pub(super) fn idle_stops(
        &mut self,
        candidates: Vec<(Declared, Value, u64, bool)>,
        live: &[Value],
        heartbeat: &vendetta_protocol_rt::Heartbeat,
    ) -> Result<()> {
        if candidates.is_empty() {
            return Ok(());
        }
        let now = Instant::now();
        let every = if fast() {
            vendetta_protocol::scaled(Duration::from_secs(1))
        } else {
            IDLE_CHECK
        };
        let teams = vendetta_agents::agents::teams::current();
        let at_rest = |agent: &Value| agent["state"] == "idle" && agent["question_pending"] != true;
        for (declared, agent, timeout, manager) in candidates {
            // A delay of the file's, in a test's scaled time too.
            let timeout = vendetta_protocol::scaled(Duration::from_secs(timeout));
            let key = (declared.folder.clone(), declared.id.clone());
            // Idle as `close_idle_agent` judges it, a stale Mod's last known state too.
            let quiet = vendetta_agents::agents::listed::listed_quiet(&agent);
            // A manager stays while its team works: their updates go to it.
            let team_busy = manager
                && declared.key().is_some_and(|manager| {
                    teams.members(manager).iter().any(|member| {
                        live.iter().any(|agent| {
                            (agent["conversation_key"] == member.as_str()
                                || agent["process_key"] == member.as_str())
                                && !at_rest(agent)
                        })
                    })
                });
            // Just started, as a wake by a schedule, a prompt, or a team update
            // is: its idle time counts only once it has run for its timeout, so
            // the prompt that woke it lands before it can be stopped again.
            let young = agent["process_key"]
                .as_str()
                .and_then(vendetta_protocol::process_identity)
                .and_then(|(_, _, _, start)| vendetta_protocol_rt::process::started_ms(start))
                .is_some_and(|started| {
                    chrono::Utc::now().timestamp_millis() - started < timeout.as_millis() as i64
                });
            let run = self.runs.entry(key.clone()).or_default();
            if !quiet || team_busy || young {
                run.idle = None;
                continue;
            }
            if run
                .idle_checked
                .is_some_and(|at| now.duration_since(at) < every)
            {
                continue;
            }
            run.idle_checked = Some(now);
            heartbeat.beat();
            let (control, _) = self.control()?;
            let listed = listed(control);
            let Some(id) = listed
                .iter()
                .find(|listed| listed["process_key"] == agent["process_key"])
                .and_then(|listed| listed["id"].as_str())
                .map(str::to_owned)
            else {
                continue;
            };
            let status = control.call("idle_agent_status", json!({"id": id}))?;
            let activity = status["activity_key"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let eligible = status["eligible"] == true && !activity.is_empty();
            let run = self.runs.entry(key.clone()).or_default();
            let since = match &run.idle {
                Some((held, since)) if eligible && *held == activity => *since,
                _ => {
                    run.idle = eligible.then_some((activity, now));
                    continue;
                }
            };
            if now.duration_since(since) < timeout
                || !vendetta_agents::agents::listed::stale_long_enough(
                    &agent,
                    timeout.as_millis() as i64,
                    chrono::Utc::now().timestamp_millis(),
                )
            {
                continue;
            }
            heartbeat.beat();
            let (control, _) = self.control()?;
            let closed = control.close_idle_declared(&id, &activity);
            heartbeat.beat();
            let run = self.runs.entry(key).or_default();
            run.idle = None;
            match closed {
                Ok(closed) if closed.terminated => {
                    // Not an exit: nothing counts toward a crash loop.
                    run.started = None;
                    eprintln!(
                        "Project files: {} {}: stopped while idle",
                        declared.folder, declared.id
                    );
                }
                Ok(_) => {}
                Err(error) => eprintln!(
                    "Project files: {} {}: idle stop: {error:#}",
                    declared.folder, declared.id
                ),
            }
        }
        Ok(())
    }

    /// Gives team updates held for a woken manager once it takes input,
    /// each batch once: a refused one is not tried again, as the relay's.
    pub(super) fn deliver_held(
        &mut self,
        live: &[Value],
        store: &bindings::Store,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
    ) {
        let held = std::mem::take(&mut *bindings::HELD.lock().unwrap());
        let mut keep = Vec::new();
        for entry in held {
            let Some(binding) = store.agents.iter().find(|agent| {
                agent.folder == entry.folder && agent.id == entry.id && agent.active()
            }) else {
                continue;
            };
            let gone = binding.paused || binding.failed.is_some();
            let ready = live.iter().any(|agent| {
                ["conversation_key", "process_key"].iter().any(|field| {
                    agent[*field]
                        .as_str()
                        .is_some_and(|value| binding.names(value))
                }) && matches!(agent["state"].as_str(), Some("idle" | "input"))
                    && agent["question_pending"] != true
            });
            let Some(manager) = binding.conversation_key().filter(|_| ready && !gone) else {
                if !gone && entry.since.elapsed() < HELD_FOR {
                    keep.push(entry);
                } else {
                    eprintln!(
                        "Project files: {} {}: {} team updates not given: it did not take input",
                        entry.folder,
                        entry.id,
                        entry.updates.len()
                    );
                }
                continue;
            };
            // The newest that fit in one prompt, oldest first, under one opening.
            let mut text = String::new();
            for update in entry.updates.iter().rev() {
                if text.len() + update.len() + 2 > MAX_HELD_TEXT {
                    break;
                }
                let events = update.strip_prefix(TEAM_UPDATE).unwrap_or(update);
                text = format!("{}\n\n{text}", events.trim_matches('\n'));
            }
            if !text.is_empty() {
                text = format!("{TEAM_UPDATE}\n\n{}", text.trim_end());
            }
            let manager = manager.to_owned();
            heartbeat.beat();
            let refused = match self.control() {
                Ok((control, _)) => control.tell_team_update(&manager, &text),
                Err(error) => Some(format!("{error:#}")),
            };
            heartbeat.beat();
            if let Some(reason) = refused {
                eprintln!(
                    "Project files: {} {}: held team updates not taken: {reason}",
                    entry.folder, entry.id
                );
            }
        }
        if !keep.is_empty() {
            let mut held = bindings::HELD.lock().unwrap();
            for entry in keep.into_iter().rev() {
                match held
                    .iter_mut()
                    .find(|held| held.folder == entry.folder && held.id == entry.id)
                {
                    Some(newer) => {
                        let mut updates = entry.updates;
                        updates.append(&mut newer.updates);
                        let over = updates.len().saturating_sub(bindings::MAX_HELD);
                        updates.drain(..over);
                        newer.updates = updates;
                        newer.since = entry.since;
                    }
                    None => held.insert(0, entry),
                }
            }
        }
    }

    /// Members in their declared managers' teams, and names as the file gives them.
    pub(super) fn teams_and_names(
        &mut self,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
    ) -> Result<()> {
        let store = bindings::store()?;
        let teams = vendetta_agents::agents::teams::current();
        let names = vendetta_agents::agents::names::current();
        for declared in store.agents.iter().filter(|agent| agent.active()) {
            let Some(key) = declared.key().map(str::to_owned) else {
                continue;
            };
            let Some((spec, _, _)) = self.spec_of(declared) else {
                continue;
            };
            // A sandbox's teams and names are its own worker's, reached
            // through its routing while it runs.
            let sandbox = self.view.of(declared.root()).map(|(_, up)| up);
            if sandbox == Some(false) {
                continue;
            }
            let in_sandbox = sandbox.is_some();
            let run_key = (declared.folder.clone(), declared.id.clone());
            // Its name, from the file.
            if let Some(name) = &spec.name
                && (in_sandbox || names.get(&key) != Some(name))
                && self.runs.get(&run_key).and_then(|run| run.named.as_ref())
                    != Some(&(key.clone(), name.clone()))
                && if in_sandbox {
                    // Straight to its sandbox: the routing refuses renaming
                    // a declared agent to everyone else.
                    vendetta_people::people::sandboxes::project_file::rename(&key, name).is_ok()
                } else {
                    vendetta_agents::agents::names::set(&key, name).is_ok()
                }
            {
                self.runs.entry(run_key.clone()).or_default().named =
                    Some((key.clone(), name.clone()));
            }
            let manager_key = spec.managed_by.as_ref().and_then(|manager| {
                store
                    .agents
                    .iter()
                    .find(|agent| {
                        agent.folder == declared.folder && agent.id == *manager && agent.active()
                    })
                    .and_then(|agent| agent.key().map(str::to_owned))
            });
            let current: Vec<String> = if in_sandbox {
                self.view.managers_of(&key).to_vec()
            } else {
                teams
                    .managers_of(&key)
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            };
            // A declared manager the file no longer pairs it with: out of
            // that team. Managers the owner added stay.
            let dropped: Vec<String> = current
                .iter()
                .filter(|manager| Some(*manager) != manager_key.as_ref())
                .filter(|manager| {
                    store.agents.iter().any(|agent| {
                        agent.folder == declared.folder && agent.active() && agent.names(manager)
                    })
                })
                .cloned()
                .collect();
            if !dropped.is_empty() {
                let control = if in_sandbox {
                    self.routed()?
                } else {
                    self.control()?.0
                };
                for manager in dropped {
                    let _ = vendetta_agents::agents::handle::request(
                        control,
                        &vendetta_protocol::rpc::teams::ReleaseAgents {
                            agents: vec![key.clone()],
                            manager: Some(manager),
                        },
                    );
                }
            }
            if let Some(manager) = manager_key
                && !current.contains(&manager)
            {
                let pair = (manager.clone(), key.clone());
                let run = self.runs.entry(run_key).or_default();
                if run.team_tried.as_ref() == Some(&pair) {
                    continue;
                }
                run.team_tried = Some(pair);
                heartbeat.beat();
                let control = if in_sandbox {
                    self.routed()?
                } else {
                    self.control()?.0
                };
                let note = place_in_team(control, &manager, &key)
                    .err()
                    .map(|error| format!("team: {error:#}"));
                self.runs
                    .entry((declared.folder.clone(), declared.id.clone()))
                    .or_default()
                    .note = note;
            }
        }
        Ok(())
    }

    /// A binding's agent and project: from its file while that is valid,
    /// else as the binding recorded it; and whether it came from the file.
    pub(super) fn spec_of(&self, declared: &Declared) -> Option<(file::Agent, String, bool)> {
        let checked = self
            .files
            .get(&declared.folder)
            .filter(|seen| seen.error.is_none() && !seen.missing)
            .and_then(|seen| seen.applied.as_ref().or(seen.checked.as_ref()));
        let approved = self
            .last_trust
            .as_ref()
            .is_some_and(|trust| trust.approves(&declared.folder, "agent", &declared.id));
        match checked {
            Some(checked) if approved => checked
                .agents
                .iter()
                .find(|agent| agent.id == declared.id)
                .map(|agent| (agent.clone(), checked.project.clone(), true)),
            Some(_) => None,
            None => file::recorded(declared).map(|(agent, project)| (agent, project, false)),
        }
    }
}

pub(super) fn listed(control: &mut dyn Handle) -> Vec<Value> {
    let mut agents = Vec::new();
    control.read(&mut |control| {
        agents = control
            .call("list_agents", json!({}))
            .ok()
            .and_then(|mut listing| listing["agents"].take().as_array().cloned())
            .unwrap_or_default();
    });
    agents
}

/// Polls for a newly started agent must scan `/proc` afresh rather than reuse
/// a cached scan from before or between polls.
pub(super) fn listed_fresh(control: &mut dyn Handle) -> Vec<Value> {
    control
        .call("list_agents", json!({}))
        .ok()
        .and_then(|mut listing| listing["agents"].take().as_array().cloned())
        .unwrap_or_default()
}

/// The one seam to teams: puts `member` in `manager`'s team and mutes it, as
/// an agent a manager starts; a sub-manager joins as any member does.
pub(super) fn place_in_team(control: &mut dyn Handle, manager: &str, member: &str) -> Result<()> {
    use vendetta_protocol::rpc::teams::{AssignAgents, MuteAgents};
    let assigned = vendetta_agents::agents::handle::request(
        control,
        &AssignAgents {
            manager: Some(manager.to_owned()),
            members: vec![member.to_owned()],
        },
    )?;
    if !assigned.members.is_empty() {
        vendetta_agents::agents::handle::request(
            control,
            &MuteAgents {
                agents: vec![member.to_owned()],
                muted: true,
            },
        )?;
    }
    Ok(())
}
