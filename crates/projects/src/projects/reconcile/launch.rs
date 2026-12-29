//! Launching and resuming declared agents locally, in sandboxes, and across
//! the fleet, sending briefs, and awaiting readiness.

use super::{
    CRASH_LOOP, Reconciler, SANDBOX_HISTORY_CALL, SANDBOX_STARTUP, STARTUP,
    agents::listed_fresh,
    backoff,
    state::{
        choice_for, claim_of, claim_start, claimed_binding, fail_keys, manager_key, process_alive,
        record_found, stopped_while_starting,
    },
};
use crate::projects::file;
use crate::projects::handle::Handle;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};
use vendetta_agents::agents::bindings::{self, Declared};
use vendetta_protocol::InputBlockReason;
use vendetta_protocol::prompt_lines::Own;

impl Reconciler {
    /// Starts one declared agent: fresh, or its conversation resumed.
    pub(super) fn launch(
        &mut self,
        declared: &Declared,
        spec: &file::Agent,
        project: &str,
        store: &bindings::Store,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
    ) -> Result<()> {
        let key = (declared.folder.clone(), declared.id.clone());
        let (folder, id) = key.clone();
        let worker = self.worker_place(declared);
        let sandbox = self.away(declared).map(|(name, _)| name);
        // Its folder is checked at every launch, not only when the file
        // changes; a sandbox's clone only by its path, never opened here.
        let inside = match &sandbox {
            Some(_) => file::inside_by_path(declared.root(), &declared.cwd),
            None => file::still_inside(declared.root(), &declared.cwd),
        };
        if let Err(error) = inside {
            let run = self.runs.entry(key).or_default();
            run.note = Some(format!("{error:#}"));
            run.quick += 1;
            run.next = Some(Instant::now() + backoff(run.quick));
            return Ok(());
        }
        // Asked before the fence: nothing starts while its worker is slow to
        // answer, and a worker that stops meanwhile leaves no start behind.
        let history = match (&declared.session_id, &sandbox) {
            (Some(_), Some(place)) if worker.is_some() => {
                match self.history_elsewhere(declared, place) {
                    Ok(history) => history,
                    Err(error) => {
                        self.wait_for_place(key, &error);
                        return Ok(());
                    }
                }
            }
            _ => Value::Null,
        };
        // The fence, set only while it is as this pass saw it: an owner who
        // paused or deleted it since wins. Until it clears, its outcome is unknown.
        let Some(declared) = bindings::update(|store| {
            // Trust and approval as they are now, not as the pass saw them.
            let trust = file::trust()?;
            Ok(claim_start(
                store,
                declared,
                chrono::Utc::now().timestamp_millis(),
                &trust,
            ))
        })?
        else {
            return Ok(());
        };
        let declared = &declared;
        let claimed = declared.starting.expect("claimed");
        // In the checkout its place has, as it was bound.
        let placed = file::Agent {
            cwd: declared.cwd.clone(),
            ..spec.clone()
        };
        let spec = &placed;
        let choice = choice_for(spec, store, &declared.folder, project);
        let result = match (&declared.session_id, &sandbox) {
            (Some(_), Some(place)) if worker.is_some() => {
                self.resume_elsewhere(declared, spec, place, &history, heartbeat)
            }
            (None, Some(place)) if worker.is_some() => self.fresh_elsewhere(
                spec,
                project,
                place,
                &choice,
                heartbeat,
                &(folder.clone(), id.clone(), claimed),
            ),
            (Some(_), Some(sandbox)) => self.resume_in_sandbox(declared, spec, sandbox, heartbeat),
            (None, Some(sandbox)) => self.fresh_in_sandbox(
                spec,
                sandbox,
                &choice,
                heartbeat,
                &(folder.clone(), id.clone(), claimed),
            ),
            (Some(session), None) => {
                self.resume(declared, spec, project, &choice, session, heartbeat)
            }
            (None, None) => {
                let manager = manager_key(spec, store, &declared.folder);
                self.fresh(
                    spec,
                    project,
                    &choice,
                    manager.as_deref(),
                    heartbeat,
                    &(folder.clone(), id.clone(), claimed),
                )
            }
        };
        let run = self.runs.entry(key).or_default();
        // The owner paused it while it started: their stop wins, and what
        // the start found or failed at is moot. Only its fence clears.
        let claim = (folder.clone(), id.clone(), claimed);
        if result.is_err() && stopped_while_starting(&claim) {
            bindings::update(|store| {
                if let Some(agent) = claimed_binding(store, &folder, &id, claimed) {
                    agent.starting = None;
                }
                Ok(())
            })?;
            return Ok(());
        }
        match result {
            Ok(Started {
                process_key,
                conversation_key,
                session_id,
                note,
            }) => {
                run.started = Some(Instant::now());
                run.missing_since = None;
                run.waits = 0;
                run.note = note;
                record_found(
                    &(folder.clone(), id.clone(), claimed),
                    &process_key,
                    &conversation_key,
                    session_id.as_deref(),
                    true,
                )?;
            }
            Err(Failed::Uncertain(error)) => {
                eprintln!("Project files: {folder} {id}: start uncertain: {error:#}");
                fail_keys(
                    &folder,
                    &id,
                    "start_uncertain",
                    Some(format!(
                        "the launch may have started it ({error:#}); check, then start it again"
                    )),
                )?;
                (self.alert)(
                    "Vendetta",
                    &format!(
                        "{} in {project} may have started; check it, then start it again",
                        spec.name.as_deref().unwrap_or(&spec.id)
                    ),
                );
            }
            Err(Failed::Gone(error)) => {
                eprintln!("Project files: {folder} {id}: conversation gone: {error:#}");
                bindings::conversation_gone(&folder, &id, claimed, &format!("{error:#}"))?;
                (self.alert)(
                    "Vendetta",
                    &format!(
                        "{}'s conversation in {project} is gone from its sandbox; start it again for a fresh one",
                        spec.name.as_deref().unwrap_or(&spec.id)
                    ),
                );
            }
            Err(Failed::Closed(process)) => {
                // No quick exit of its own.
                run.quick = 0;
                bindings::closed_there(&folder, &id, claimed, &process)?;
            }
            Err(Failed::Away(error)) => {
                self.wait_for_place((folder.clone(), id.clone()), &error);
                bindings::update(|store| {
                    if let Some(agent) = claimed_binding(store, &folder, &id, claimed) {
                        agent.starting = None;
                    }
                    Ok(())
                })?;
            }
            Err(Failed::Certain(error)) => {
                eprintln!("Project files: {folder} {id}: start failed: {error:#}");
                run.note = Some(format!("{error:#}").chars().take(300).collect());
                run.quick += 1;
                run.next = Some(Instant::now() + backoff(run.quick));
                bindings::update(|store| {
                    if let Some(agent) = claimed_binding(store, &folder, &id, claimed) {
                        agent.starting = None;
                    }
                    Ok(())
                })?;
                if run.quick >= CRASH_LOOP {
                    fail_keys(&folder, &id, "crash_loop", run.note.clone())?;
                    (self.alert)(
                        "Vendetta",
                        &format!(
                            "{} in {project} keeps failing to start; it is stopped until you start it again",
                            spec.name.as_deref().unwrap_or(&spec.id)
                        ),
                    );
                }
            }
        }
        Ok(())
    }

    /// It cannot be asked how it ended where it ran: nothing started, and it is
    /// asked again later.
    fn wait_for_place(&mut self, key: (String, String), error: &anyhow::Error) {
        let run = self.runs.entry(key).or_default();
        // Not known to have exited: listed again, it runs on.
        run.ended = None;
        run.note = Some(format!("{error:#}").chars().take(300).collect());
        run.waits += 1;
        run.next = Some(Instant::now() + backoff(run.waits.min(3)));
        // No start: it takes no turn of the others'.
        self.starts.pop_back();
    }

    /// What the worker of `place` has of `declared`'s conversation. Asked of it by
    /// key, which finds one of any age while its transcript is kept: a listing holds
    /// only each worker's newest journals of the week. A worker that cannot be asked
    /// fails the call.
    fn history_elsewhere(&mut self, declared: &Declared, place: &str) -> Result<Value> {
        let Some(conversation) = &declared.conversation_key else {
            return Ok(Value::Null);
        };
        let worker = place.split('/').next().unwrap_or_default();
        self.routed()?
            .call("list_history", json!({"conversation_key": conversation}))
            .map_err(|error| unread(worker, &error))
    }

    fn fresh(
        &mut self,
        spec: &file::Agent,
        project: &str,
        choice: &vendetta_agents::agents::harnesses::Choice,
        manager: Option<&str>,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
        claim: &(String, String, i64),
    ) -> std::result::Result<Started, Failed> {
        // What would fail before the host is asked to launch, checked first:
        // any error after that may have started it.
        vendetta_agents::agents::harnesses::program(&spec.provider, Path::new(&spec.cwd))
            .map_err(Failed::Certain)?;
        let (control, _) = self.control().map_err(Failed::Certain)?;
        let args = create_args(spec, project, choice);
        // In its manager's team from the start, so a sub-manager's brief names it.
        let created = match manager {
            Some(manager) => control.create_for(manager, args),
            None => control.call("create_agent", args),
        };
        let receipt = created.map_err(Failed::Uncertain)?;
        heartbeat.beat();
        // One bounded wait: for its process, or with a brief to send, for it
        // to take input. Each step below beats the heartbeat.
        let briefing = (!spec.manager).then_some(spec.brief.as_ref()).flatten();
        let found = await_agent(control, &receipt, &spec.provider, false, claim, heartbeat)
            .map_err(|error| never_showed(false, error))?;
        // Its keys, as soon as they are known: one that exits before its
        // session is named is then never taken for one never started.
        let session = found.session_id.clone().or_else(|| {
            receipt["conversation_key"]
                .as_str()
                .and_then(vendetta_scheduler::conversation_of)
                .map(|(_, session)| session.to_owned())
        });
        let _ = record_found(
            claim,
            &found.process_key,
            &found.conversation_key,
            session.as_deref(),
            false,
        );
        let mut note = None;
        if spec.manager {
            if receipt["briefed"] == false {
                note = receipt["brief_error"].as_str().map(str::to_owned);
            }
        } else if let Some(brief) = briefing {
            // Its first prompt, once it takes input: again on the handle
            // it moved to when it named its conversation meanwhile.
            for attempt in 0..BRIEF_TRIES {
                match await_agent(control, &receipt, &spec.provider, true, claim, heartbeat) {
                    Ok(ready) => {
                        heartbeat.beat();
                        let sent = control.send_as_worker(&ready.id, brief, Own::ProjectBrief);
                        heartbeat.beat();
                        if moved(&sent) && attempt + 1 < BRIEF_TRIES {
                            continue;
                        }
                        return Ok(ready.started(brief_note(sent)));
                    }
                    Err(error) => {
                        note = Some(format!("its brief was not sent: {error:#}"));
                        break;
                    }
                }
            }
        }
        Ok(found.started(note))
    }

    fn resume(
        &mut self,
        declared: &Declared,
        spec: &file::Agent,
        project: &str,
        choice: &vendetta_agents::agents::harnesses::Choice,
        session: &str,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
    ) -> std::result::Result<Started, Failed> {
        let (control, host) = self.control().map_err(Failed::Certain)?;
        let headless = vendetta_agents::agents::launch::ran_headless(&spec.provider, session);
        let without = vendetta_agents::terminals::headless::Headless(&host);
        let terminal: &dyn vendetta_agents::terminals::terminal::Terminal =
            if headless { &without } else { &*host };
        let conversation = declared.conversation_key.clone().unwrap_or_else(|| {
            vendetta_protocol::conversation_key("", spec.provider.as_str(), 0, "", session)
        });
        let (receipt, headless_digest) =
            resume_headless_workflows(headless, spec, project, &conversation, || {
                vendetta_agents::agents::launch::declared(
                    terminal,
                    &spec.provider,
                    &declared.cwd,
                    project,
                    choice,
                    session,
                )
            });
        let receipt = receipt.map_err(|error| {
            if error.is::<vendetta_scheduler::DispatchUncertain>() {
                Failed::Uncertain(error)
            } else {
                Failed::Certain(error)
            }
        })?;
        let target = receipt.target.clone();
        let (_, rest) = target.split_once(':').unwrap_or_default();
        let (_, pane) = rest.split_once('.').unwrap_or_default();
        let process_key = receipt.process.as_ref().map(|root| {
            vendetta_protocol::process_key(
                vendetta_ui_common::process::boot_id(),
                spec.provider.as_str(),
                root.pid,
                &root.start,
            )
        });
        if let Some(digest) = headless_digest.as_deref() {
            crate::workflows::launch::carried(&conversation, digest);
            if let Some(key) = process_key.as_deref() {
                crate::workflows::launch::carried(key, digest);
            }
        }
        let receipt = json!({
            "pane": pane,
            "server_key": receipt.server_key,
            "process_key": process_key,
        });
        heartbeat.beat();
        let mut found = await_agent(
            control,
            &receipt,
            &spec.provider,
            false,
            &claim_of(declared),
            heartbeat,
        )
        .map_err(|error| never_showed(true, error))?;
        found.session_id = found.session_id.or_else(|| Some(session.to_owned()));
        Ok(found.started(None))
    }

    /// A first start in a sandbox project's sandbox, through its routing:
    /// as [`Self::fresh`], its team placed after it shows.
    fn fresh_in_sandbox(
        &mut self,
        spec: &file::Agent,
        sandbox: &str,
        choice: &vendetta_agents::agents::harnesses::Choice,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
        claim: &(String, String, i64),
    ) -> std::result::Result<Started, Failed> {
        let control = self.routed().map_err(Failed::Certain)?;
        let receipt = control
            .call("create_agent", create_args(spec, sandbox, choice))
            .map_err(sandbox_failure)?;
        heartbeat.beat();
        let pane = receipt["sandbox"]["pane"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if pane.is_empty() {
            return Err(Failed::Uncertain(anyhow::anyhow!(
                "The sandbox's launch named no pane"
            )));
        }
        let provider = &spec.provider;
        let ours = |agent: &Value| {
            agent["sandbox"]["name"] == sandbox
                && agent["sandbox"]["pane"] == pane.as_str()
                && agent["provider"] == provider.as_str()
        };
        let found = await_listed(
            control,
            &ours,
            false,
            false,
            SANDBOX_STARTUP,
            claim,
            heartbeat,
        )
        .map_err(|error| never_showed(false, error))?;
        let _ = record_found(
            claim,
            &found.process_key,
            &found.conversation_key,
            found.session_id.as_deref(),
            false,
        );
        let mut note = None;
        if spec.manager {
            if receipt["briefed"] == false {
                note = receipt["brief_error"].as_str().map(str::to_owned);
            }
        } else if let Some(brief) = &spec.brief {
            for attempt in 0..BRIEF_TRIES {
                match await_listed(
                    control,
                    &ours,
                    true,
                    false,
                    SANDBOX_STARTUP,
                    claim,
                    heartbeat,
                ) {
                    Ok(ready) => {
                        heartbeat.beat();
                        let sent = control.send_as_worker(&ready.id, brief, Own::ProjectBrief);
                        heartbeat.beat();
                        if moved(&sent) && attempt + 1 < BRIEF_TRIES {
                            continue;
                        }
                        return Ok(ready.started(brief_note(sent)));
                    }
                    Err(error) => {
                        note = Some(format!("its brief was not sent: {error:#}"));
                        break;
                    }
                }
            }
        }
        Ok(found.started(note))
    }

    /// A first start on another worker's place (`WORKER` or
    /// `WORKER/SANDBOX`), through the coordinator: as [`Self::fresh`], found
    /// by its pane in the fleet's listing.
    fn fresh_elsewhere(
        &mut self,
        spec: &file::Agent,
        project: &str,
        place: &str,
        choice: &vendetta_agents::agents::harnesses::Choice,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
        claim: &(String, String, i64),
    ) -> std::result::Result<Started, Failed> {
        let control = self.routed().map_err(Failed::Certain)?;
        let mut args = create_args(spec, project, choice);
        args["place"] = json!(place);
        let receipt = control
            .call("create_agent", args)
            .map_err(sandbox_failure)?;
        heartbeat.beat();
        let worker = place.split('/').next().unwrap_or_default().to_owned();
        let pane = receipt["pane"]
            .as_str()
            .or_else(|| receipt["sandbox"]["pane"].as_str())
            .unwrap_or_default()
            .to_owned();
        let process = receipt["process_key"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if pane.is_empty() && process.is_empty() {
            return Err(Failed::Uncertain(anyhow::anyhow!(
                "The launch on {place} named no pane or process"
            )));
        }
        let provider = &spec.provider;
        let ours = |agent: &Value| {
            agent["worker"]["name"] == worker.as_str()
                && agent["provider"] == provider.as_str()
                && if !pane.is_empty() {
                    agent["worker"]["pane"] == pane.as_str()
                        || agent["sandbox"]["pane"] == pane.as_str()
                } else {
                    agent["process_key"] == process.as_str()
                }
        };
        let found = await_listed(
            control,
            &ours,
            false,
            false,
            SANDBOX_STARTUP,
            claim,
            heartbeat,
        )
        .map_err(|error| never_showed(false, error))?;
        let _ = record_found(
            claim,
            &found.process_key,
            &found.conversation_key,
            found.session_id.as_deref(),
            false,
        );
        let mut note = None;
        if let Some(brief) = spec.brief.as_ref().filter(|_| !spec.manager) {
            for attempt in 0..BRIEF_TRIES {
                match await_listed(
                    control,
                    &ours,
                    true,
                    false,
                    SANDBOX_STARTUP,
                    claim,
                    heartbeat,
                ) {
                    Ok(ready) => {
                        heartbeat.beat();
                        let sent = control.send_as_worker(&ready.id, brief, Own::ProjectBrief);
                        heartbeat.beat();
                        if moved(&sent) && attempt + 1 < BRIEF_TRIES {
                            continue;
                        }
                        return Ok(ready.started(brief_note(sent)));
                    }
                    Err(error) => {
                        note = Some(format!("its brief was not sent: {error:#}"));
                        break;
                    }
                }
            }
        }
        Ok(found.started(note))
    }

    /// Resumes a declared agent's conversation on the other worker it ran
    /// on, through the coordinator. One no longer in the fleet's history
    /// while that worker is listed is gone.
    fn resume_elsewhere(
        &mut self,
        declared: &Declared,
        spec: &file::Agent,
        place: &str,
        history: &Value,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
    ) -> std::result::Result<Started, Failed> {
        let conversation = declared
            .conversation_key
            .clone()
            .context("No conversation recorded to resume")
            .map_err(Failed::Certain)?;
        let worker = place.split('/').next().unwrap_or_default().to_owned();
        let control = self.routed().map_err(Failed::Certain)?;
        let Some(entry) = history["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["conversation_key"] == conversation.as_str())
            .cloned()
        else {
            return Err(Failed::Gone(anyhow::anyhow!(
                "its conversation is no longer in {worker}'s history"
            )));
        };
        if let Some(process) = closed_since(declared, &entry) {
            return Err(Failed::Closed(process.to_owned()));
        }
        unlisted(&worker, &entry)?;
        let id = entry["id"].as_str().unwrap_or_default().to_owned();
        control
            .call("resume_agent", json!({"id": id}))
            .map_err(sandbox_failure)?;
        heartbeat.beat();
        let provider = &spec.provider;
        let mut found = await_listed(
            control,
            &|agent| {
                agent["conversation_key"] == conversation.as_str()
                    && agent["provider"] == provider.as_str()
            },
            false,
            false,
            SANDBOX_STARTUP,
            &claim_of(declared),
            heartbeat,
        )
        .map_err(|error| never_showed(true, error))?;
        found.session_id = found.session_id.or_else(|| declared.session_id.clone());
        Ok(found.started(None))
    }

    /// Resumes a declared agent's conversation in its sandbox, whose own
    /// resume journal refuses while anything there runs it. One no longer in
    /// the sandbox's history is gone: the owner decides on a fresh one.
    fn resume_in_sandbox(
        &mut self,
        declared: &Declared,
        spec: &file::Agent,
        sandbox: &str,
        heartbeat: &vendetta_protocol_rt::Heartbeat,
    ) -> std::result::Result<Started, Failed> {
        let conversation = declared
            .conversation_key
            .clone()
            .context("No conversation recorded to resume")
            .map_err(Failed::Certain)?;
        // Only the running sandbox, asked for this conversation, says it is
        // gone: its listing holds only its newest journals of the week, while
        // it resumes one of any age whose transcript it keeps.
        let link = vendetta_people::people::sandboxes::link::links()
            .and_then(|links| links.get(sandbox))
            .filter(|link| link.known().state == Some(vendetta_protocol::SandboxState::Running))
            .ok_or_else(|| Failed::Away(anyhow::anyhow!("{sandbox} is not running")))?;
        let inner = vendetta_protocol::sandbox_identity(&conversation)
            .filter(|(name, _)| *name == sandbox)
            .map(|(_, inner)| inner.to_owned())
            .context("Its conversation is not one of its sandbox's")
            .map_err(Failed::Certain)?;
        let kept = link
            .call(
                "list_history",
                json!({"conversation_key": inner}),
                SANDBOX_HISTORY_CALL,
            )
            .map_err(|error| Failed::Away(unread(sandbox, &error)))?;
        let listed = |history: &Value, key: &str| {
            history["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|entry| entry["conversation_key"] == key)
                .cloned()
        };
        let Some(last) = listed(&kept, &inner) else {
            return Err(Failed::Gone(anyhow::anyhow!(
                "its conversation is no longer in {sandbox}'s history"
            )));
        };
        if let Some(process) = closed_since(declared, &last)
            .and_then(|process| vendetta_protocol::sandbox_key(sandbox, process))
        {
            return Err(Failed::Closed(process));
        }
        unlisted(sandbox, &last)?;
        let control = self.routed().map_err(Failed::Certain)?;
        let history = control
            .call("list_history", json!({"conversation_key": conversation}))
            .map_err(Failed::Certain)?;
        let entry = listed(&history, &conversation)
            .context("The host does not list its conversation yet")
            .map_err(Failed::Certain)?;
        let id = entry["id"].as_str().unwrap_or_default().to_owned();
        control
            .call("resume_agent", json!({"id": id}))
            .map_err(sandbox_failure)?;
        heartbeat.beat();
        let provider = &spec.provider;
        let mut found = await_listed(
            control,
            &|agent| {
                agent["conversation_key"] == conversation.as_str()
                    && agent["provider"] == provider.as_str()
            },
            false,
            false,
            SANDBOX_STARTUP,
            &claim_of(declared),
            heartbeat,
        )
        .map_err(|error| never_showed(true, error))?;
        found.session_id = found.session_id.or_else(|| declared.session_id.clone());
        Ok(found.started(None))
    }
}

pub(super) struct Started {
    pub(super) process_key: String,
    pub(super) conversation_key: String,
    pub(super) session_id: Option<String>,
    pub(super) note: Option<String>,
}

pub(super) enum Failed {
    /// Someone closed it where it ran, in this run.
    Closed(String),
    /// Where it ran could not be asked how it ended: nothing started, and it
    /// waits until it can be.
    Away(anyhow::Error),
    /// Nothing started.
    Certain(anyhow::Error),
    /// Something may have: never started again on its own.
    Uncertain(anyhow::Error),
    /// Its conversation is gone from its sandbox: only the owner starts a
    /// fresh one.
    Gone(anyhow::Error),
}

/// `place`'s history could not be read: the owner reads that it is waited for,
/// the log why.
fn unread(place: &str, error: &anyhow::Error) -> anyhow::Error {
    eprintln!("Project files: {place}'s history cannot be read now: {error:#}");
    anyhow::anyhow!("waits for {place}, whose history can't be read now")
}

/// Refuses to resume a conversation whose `entry` in `place`'s history runs: it did not exit,
/// `place` only does not list it, as while it starts anew.
fn unlisted(place: &str, entry: &Value) -> std::result::Result<(), Failed> {
    match entry["exited"] == false {
        true => Err(Failed::Away(anyhow::anyhow!(
            "runs on {place}, which does not list it yet"
        ))),
        false => Ok(()),
    }
}

/// The last run of `declared`'s conversation, where `entry` of the history it
/// ran on says that one was closed. A start since then wins: a later run seen
/// in the same boot, or the owner's, which forgot the run it was bound to
/// (`file::start`).
pub(super) fn closed_since<'a>(declared: &Declared, entry: &'a Value) -> Option<&'a str> {
    let known = declared.process_key.as_deref()?;
    let last = entry["process_key"].as_str()?;
    (entry["closed"] == true && !bindings::later_in_boot(known, last)).then_some(last)
}

/// A sandbox's answer as a start's outcome: refused is certain; an ended
/// link may have started it.
pub(super) fn sandbox_failure(error: anyhow::Error) -> Failed {
    if vendetta_protocol_rt::uncertain(&error) {
        Failed::Uncertain(error)
    } else {
        Failed::Certain(error)
    }
}

/// How many times a brief goes to an agent that moved to a new handle
/// before it was typed.
const BRIEF_TRIES: usize = 3;

/// Whether a brief was refused before anything was typed because the agent
/// moved to a new handle, running another program: it is found again.
pub(super) fn moved(sent: &Result<Value>) -> bool {
    let stale = vendetta_agents::agents::listed::Stale.to_string();
    match sent {
        Ok(sent) => {
            sent["submitted"] != true
                && sent["prompt"].is_null()
                && matches!(sent["reason"].as_str(), Some(reason) if reason == "unavailable" || reason == stale)
        }
        Err(error) => format!("{error:#}").contains(&stale),
    }
}

/// What became of a brief sent: nothing to note when it was taken.
pub(super) fn brief_note(sent: Result<Value>) -> Option<String> {
    match sent {
        Ok(sent) if sent["submitted"] == true || sent["prompt"].is_string() => None,
        Ok(sent) => Some(format!(
            "its brief was not taken: {}",
            InputBlockReason::told(&sent).unwrap_or("refused")
        )),
        Err(error) => Some(format!("its brief may not have been sent: {error:#}")),
    }
}

/// A launched agent that never showed. A fresh start's outcome stays
/// unknown, so it is never repeated. A resume goes back on the backoff: its
/// next try runs through the resume journal, which refuses while anything
/// runs that conversation or the last launch's pane root has not exited, so
/// a conversation never runs twice.
pub(super) fn never_showed(resume: bool, error: anyhow::Error) -> Failed {
    if resume {
        Failed::Certain(error.context("the resumed agent never showed; trying again once the resume journal shows nothing runs it"))
    } else {
        Failed::Uncertain(error)
    }
}

pub(super) struct Found {
    pub(super) id: String,
    pub(super) process_key: String,
    pub(super) conversation_key: String,
    pub(super) session_id: Option<String>,
}

impl Found {
    fn started(self, note: Option<String>) -> Started {
        Started {
            process_key: self.process_key,
            conversation_key: self.conversation_key,
            session_id: self.session_id,
            note,
        }
    }
}

/// What `create_agent` takes to start `spec` in `project`.
pub(super) fn create_args(
    spec: &file::Agent,
    project: &str,
    choice: &vendetta_agents::agents::harnesses::Choice,
) -> Value {
    let mut args = json!({"provider": spec.provider, "cwd": spec.cwd, "project": project});
    // A harness that names at launch takes it there; the names store names the rest.
    if let Some(name) = spec.name.as_ref().filter(|_| {
        vendetta_agents::agents::harness::capabilities(spec.provider.as_str()).names_at_launch
    }) {
        args["name"] = json!(name);
    }
    if let Some(model) = &choice.model {
        args["model"] = json!(model);
    }
    if let Some(effort) = &choice.effort {
        args["effort"] = json!(effort);
    }
    // Its workflow's named role, which adds that role's text to its own.
    if let Some(role) = &spec.role {
        args["role"] = json!(role);
    }
    if let Some(headless) = spec.headless {
        args["placement"] = json!(if headless { "headless" } else { "tmux" });
    }
    if spec.manager {
        args["manager"] = json!(true);
        if let Some(brief) = &spec.brief {
            args["task"] = json!(brief);
        }
    }
    args
}

/// The agent a launch started, by its pane; with `ready`, once it names its
/// conversation and takes input. At most [`STARTUP`], beating `heartbeat`
/// each round, and no longer once the process it saw has exited.
pub(super) fn await_agent(
    control: &mut dyn Handle,
    receipt: &Value,
    provider: &str,
    ready: bool,
    claim: &(String, String, i64),
    heartbeat: &vendetta_protocol_rt::Heartbeat,
) -> Result<Found> {
    let pane = receipt["pane"].as_str().unwrap_or_default().to_owned();
    let process = receipt["process_key"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let server = receipt["server_key"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    anyhow::ensure!(
        !pane.is_empty() || !process.is_empty(),
        "The launch named no pane or process"
    );
    await_listed(
        control,
        &|agent| {
            agent["server_key"] == server.as_str()
                && agent["provider"] == provider
                && if !pane.is_empty() {
                    agent["pane"] == pane.as_str()
                } else {
                    agent["process_key"] == process.as_str()
                }
        },
        ready,
        true,
        vendetta_protocol::deadline("PROJECT_STARTUP", STARTUP),
        claim,
        heartbeat,
    )
}

/// The listed agent `matches` picks: as [`await_agent`]. `here` says its
/// process is on this host, so one seen and gone has exited; a sandbox's
/// is only known by its listing.
pub(super) fn await_listed(
    control: &mut dyn Handle,
    matches: &dyn Fn(&Value) -> bool,
    ready: bool,
    here: bool,
    within: Duration,
    claim: &(String, String, i64),
    heartbeat: &vendetta_protocol_rt::Heartbeat,
) -> Result<Found> {
    let mut seen: Option<String> = None;
    let deadline = Instant::now() + within;
    loop {
        heartbeat.beat();
        // The owner stopped it meanwhile, perhaps before it ever showed.
        anyhow::ensure!(
            !stopped_while_starting(claim),
            "The owner stopped it while it started"
        );
        let agent = listed_fresh(control)
            .into_iter()
            .find(|agent| matches(agent));
        if here && agent.is_none() && seen.as_deref().is_some_and(|key| !process_alive(Some(key))) {
            anyhow::bail!(
                "The started agent exited before it {}",
                if ready { "took input" } else { "settled" }
            );
        }
        if let Some(agent) = agent {
            let session = agent["session_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            let found = Found {
                id: agent["id"].as_str().unwrap_or_default().to_owned(),
                process_key: agent["process_key"].as_str().unwrap_or_default().to_owned(),
                conversation_key: agent["conversation_key"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                session_id: session.clone(),
            };
            let taking = !ready
                || (session.is_some()
                    && control
                        .call(
                            "read_agent",
                            json!({"id": found.id, "lines": 1, "check_input": true}),
                        )
                        .is_ok_and(|status| status["input_ready"] == true));
            if !found.process_key.is_empty() {
                seen = Some(found.process_key.clone());
            }
            if !found.process_key.is_empty() && taking {
                return Ok(found);
            }
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "The started agent did not {} in time",
            if ready { "take input" } else { "appear" }
        );
        thread::sleep(Duration::from_millis(250));
    }
}

/// Runs a declared agent's resume with its headless workflow instructions (using its
/// declared manager/member/named role alongside any team memberships).
fn resume_headless_workflows<T>(
    headless: bool,
    spec: &file::Agent,
    project: &str,
    conversation: &str,
    start: impl FnOnce() -> T,
) -> (T, Option<String>) {
    use vendetta_protocol::rpc::workflows::Role;
    let mut roles = crate::workflows::launch::roles_of(conversation);
    if spec.manager && !roles.contains(&Role::Manager) {
        roles.retain(|role| *role != Role::Agent);
        roles.push(Role::Manager);
    }
    if spec.managed_by.is_some() && !roles.contains(&Role::Member) {
        roles.retain(|role| *role != Role::Agent);
        roles.push(Role::Member);
    }
    let named = spec
        .role
        .clone()
        .or_else(|| crate::workflows::assigned::of(conversation, ""));
    crate::workflows::launch::with_headless(headless, project, &roles, named.as_deref(), start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_headless_resume_passes_role_and_workflow_and_notes_carried_digest() {
        let dir = tempfile::tempdir().unwrap();
        let wf = dir.path().join("rules");
        std::fs::create_dir_all(&wf).unwrap();
        std::fs::write(
            wf.join("vendetta-workflow.toml"),
            "vendetta_workflow = 1\nname = \"rules\"\nversion = \"1.0.0\"\n\n[instructions]\nmanager = \"manager.md\"\nmember = \"member.md\"\n\n[roles.reviewer]\nbase = \"member\"\ninstructions = \"reviewer.md\"\n",
        )
        .unwrap();
        std::fs::write(wf.join("manager.md"), "DECLARED MANAGER RULES\n").unwrap();
        std::fs::write(wf.join("member.md"), "DECLARED MEMBER RULES\n").unwrap();
        std::fs::write(wf.join("reviewer.md"), "DECLARED REVIEWER RULES\n").unwrap();

        let instance = vendetta_instance::Instance::new("declared-headless-resume-wf");
        instance.set_var("XDG_STATE_HOME", dir.path().join("state"));
        let _entered = instance.enter();
        let workflows: std::collections::BTreeMap<
            String,
            vendetta_base::settings::workflows::Configured,
        > = toml::from_str(&format!("[rules]\npath = {wf:?}\n")).unwrap();
        crate::workflows::configure(&workflows);

        let spec = file::Agent {
            id: "lead".into(),
            name: Some("Lead".into()),
            provider: vendetta_protocol::ProviderId::new("claude").unwrap(),
            model: None,
            effort: None,
            headless: Some(true),
            cwd: dir.path().to_string_lossy().into_owned(),
            brief: None,
            manager: true,
            managed_by: None,
            idle_stop: None,
            role: Some("reviewer".into()),
            on: None,
        };
        let conv = vendetta_protocol::conversation_key(
            "",
            "claude",
            0,
            "",
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        );
        let (seen, digest) = resume_headless_workflows(true, &spec, "work", &conv, || {
            vendetta_agents::terminals::headless::take_instructions()
        });
        let seen = seen.unwrap();
        assert!(seen.contains("DECLARED MANAGER RULES"), "{seen}");
        assert!(seen.contains("DECLARED REVIEWER RULES"), "{seen}");
        let digest = digest.unwrap();
        crate::workflows::launch::carried(&conv, &digest);
        assert!(crate::workflows::launch::has(&[&conv], &digest));
    }
}
