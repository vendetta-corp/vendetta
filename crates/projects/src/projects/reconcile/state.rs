//! Declared-agent binding lifecycle, placement resolution, claims, and
//! failure tracking.

use crate::projects::file::{self, Checked};
use anyhow::{Context, Result};
use serde_json::Value;
use std::{collections::HashSet, path::Path};
use vendetta_agents::agents::bindings::{self, Declared};
/// What a declared agent runs with: its file's choice, else a member's
/// manager's team choices, else the workflows' `[team]`.
pub(super) fn choice_for(
    spec: &file::Agent,
    store: &bindings::Store,
    folder: &str,
    project: &str,
) -> vendetta_agents::agents::harnesses::Choice {
    let chosen = vendetta_agents::agents::harnesses::Choice {
        model: spec.model.clone(),
        effort: spec.effort.clone(),
    };
    if spec.managed_by.is_none() {
        return chosen;
    }
    let teams = vendetta_agents::agents::teams::current();
    let manager_key = manager_key(spec, store, folder);
    vendetta_agents::agents::harnesses::team_choice(
        &spec.provider,
        &[chosen],
        manager_key
            .as_deref()
            .and_then(|key| teams.choice(key, spec.provider.as_str())),
        Some(project),
    )
}

/// The part of a checked file the owner approved.
pub(super) fn approved_only(mut checked: Checked, trust: &file::Trust) -> Checked {
    let folder = checked.folder.clone();
    checked
        .agents
        .retain(|agent| trust.approves(&folder, "agent", &agent.id));
    checked.schedules.retain(|schedule| {
        schedule
            .source
            .as_ref()
            .is_some_and(|source| trust.approves(&folder, "schedule", &source.id))
    });
    checked
        .workflows
        .retain(|name| trust.approves(&folder, "workflow", name));
    checked
}

/// The key of a declared agent's declared manager, once it has one.
pub(super) fn manager_key(
    spec: &file::Agent,
    store: &bindings::Store,
    folder: &str,
) -> Option<String> {
    let manager = spec.managed_by.as_ref()?;
    store
        .agents
        .iter()
        .find(|agent| agent.folder == folder && agent.id == *manager && agent.active())
        .and_then(|agent| agent.key().map(str::to_owned))
}

/// Sets the start fence on `seen`'s binding and returns it as it is now,
/// unless it changed since: paused, failed, already starting, no longer
/// trusted or managed, or its conversation forgotten or replaced.
pub(super) fn claim_start(
    store: &mut bindings::Store,
    seen: &Declared,
    now_ms: i64,
    trust: &file::Trust,
) -> Option<Declared> {
    let agent = find(store, &seen.folder, &seen.id)?;
    if !trust.approves(&agent.folder, "agent", &agent.id)
        || agent.paused
        || agent.failed.is_some()
        || agent.starting.is_some()
        || agent.idle_stopped
        || !agent.active()
        || agent.session_id != seen.session_id
        || agent.provider != seen.provider
        || agent.cwd != seen.cwd
    {
        return None;
    }
    agent.starting = Some(now_ms);
    agent.resuming = agent.session_id.is_some();
    Some(agent.clone())
}

pub(super) fn find<'a>(
    store: &'a mut bindings::Store,
    folder: &str,
    id: &str,
) -> Option<&'a mut Declared> {
    store
        .agents
        .iter_mut()
        .find(|agent| agent.folder == folder && agent.id == id && !agent.superseded)
}

pub(super) fn fail(declared: &Declared, reason: &str) -> Result<()> {
    let detail = if reason == "crash_loop" {
        "it exited soon after starting, five times in a row"
    } else {
        "it exited before its provider named its conversation; starting it again starts a fresh one"
    };
    fail_keys(&declared.folder, &declared.id, reason, Some(detail.into()))
}

/// The binding a start claimed, while that claim still holds: an owner who
/// deleted or restarted it since wins.
pub(super) fn claimed_binding<'a>(
    store: &'a mut bindings::Store,
    folder: &str,
    id: &str,
    claimed: i64,
) -> Option<&'a mut Declared> {
    find(store, folder, id).filter(|agent| agent.starting == Some(claimed))
}

/// The claim launch set on `declared`, its claimed binding.
pub(super) fn claim_of(declared: &Declared) -> (String, String, i64) {
    (
        declared.folder.clone(),
        declared.id.clone(),
        declared.starting.unwrap_or_default(),
    )
}

/// Whether the owner paused the binding `claim` is starting, or its claim
/// is gone: whatever the start does next is not wanted.
pub(super) fn stopped_while_starting(claim: &(String, String, i64)) -> bool {
    bindings::store().is_ok_and(|store| stopped_in(&store, claim))
}

pub(super) fn stopped_in(store: &bindings::Store, claim: &(String, String, i64)) -> bool {
    let binding = store
        .agents
        .iter()
        .find(|agent| agent.folder == claim.0 && agent.id == claim.1 && !agent.superseded);
    binding.is_none_or(|agent| agent.paused || agent.starting != Some(claim.2))
}

/// Records a started agent's keys while its claim holds; `done` ends the
/// claim.
pub(super) fn record_found(
    claim: &(String, String, i64),
    process_key: &str,
    conversation_key: &str,
    session_id: Option<&str>,
    done: bool,
) -> Result<()> {
    bindings::update(|store| {
        if let Some(agent) = claimed_binding(store, &claim.0, &claim.1, claim.2) {
            if done {
                agent.starting = None;
                agent.resuming = false;
            }
            if !process_key.is_empty() {
                agent.process_key = Some(process_key.to_owned());
            }
            if !conversation_key.is_empty() && conversation_key != process_key {
                agent.conversation_key = Some(conversation_key.to_owned());
            }
            if let Some(session) = session_id {
                agent.session_id = Some(session.to_owned());
            }
        }
        Ok(())
    })
}

pub(super) fn fail_keys(
    folder: &str,
    id: &str,
    reason: &str,
    detail: Option<String>,
) -> Result<()> {
    bindings::update(|store| {
        if let Some(agent) = find(store, folder, id) {
            agent.starting = None;
            agent.failed = Some(bindings::Failure::new(reason, detail.clone()));
        }
        Ok(())
    })
}

/// Settles the starts a worker recorded and ended before it knew their outcome.
pub(super) fn settle_starts() -> Result<()> {
    bindings::update(|store| {
        settle_in(store, |key| {
            vendetta_protocol::process_identity(key).is_some() && !process_alive(Some(key))
        });
        Ok(())
    })
}

/// A fresh start is never repeated: its brief may not have been sent. One that resumed a conversation, its last
/// run here `over`, is made again: the resume journal refuses it while what
/// the first one started runs.
pub(super) fn settle_in(store: &mut bindings::Store, over: impl Fn(&str) -> bool) {
    for agent in &mut store.agents {
        let resuming = std::mem::take(&mut agent.resuming);
        if agent.starting.take().is_none() || agent.failed.is_some() {
            continue;
        }
        if !resuming || !agent.process_key.as_deref().is_some_and(&over) {
            agent.failed = Some(bindings::Failure::new(
                "start_uncertain",
                Some("the worker stopped while starting it; check, then start it again".into()),
            ));
        }
    }
}

/// Whether the process a key names still runs, this boot.
pub(super) fn process_alive(key: Option<&str>) -> bool {
    key.and_then(vendetta_protocol::process_identity)
        .is_some_and(|(boot, _, pid, start)| {
            boot == vendetta_ui_common::process::boot_id()
                && vendetta_agents::agents::discovery::process_start(pid) == start
        })
}

/// A listed declared agent's keys, as discovery names them now.
pub(super) fn record_live(declared: &Declared, agent: &Value) -> Result<()> {
    let process = agent["process_key"].as_str().filter(|key| !key.is_empty());
    let conversation = agent["conversation_key"]
        .as_str()
        .filter(|key| process.is_none_or(|process| process != *key));
    let session = agent["session_id"].as_str().filter(|id| !id.is_empty());
    if declared.process_key.as_deref() == process
        && (conversation.is_none() || declared.conversation_key.as_deref() == conversation)
        && (session.is_none() || declared.session_id.as_deref() == session)
        && declared.starting.is_none()
    {
        return Ok(());
    }
    bindings::update(|store| {
        record_seen(store, declared, process, conversation, session);
        Ok(())
    })
}

/// Records the keys a listing showed on `seen`'s binding, only while it is
/// as the pass saw it: the owner may have closed it, deleted its
/// conversation, or restarted it since the listing, and the next pass
/// decides from what is then.
pub(super) fn record_seen(
    store: &mut bindings::Store,
    seen: &Declared,
    process: Option<&str>,
    conversation: Option<&str>,
    session: Option<&str>,
) -> bool {
    let Some(found) = find(store, &seen.folder, &seen.id).filter(|found| **found == *seen) else {
        return false;
    };
    found.starting = None;
    found.resuming = false;
    if let Some(process) = process {
        // Someone started it again, there or here: that ends its pause, unless
        // it is a run being stopped that was not seen before.
        let known = found.process_key.as_deref();
        if known.is_some_and(|known| bindings::later_run(process, known))
            && vendetta_agents::agents::stopping::ended(process)
                != Some(vendetta_protocol::rpc::agents::EndedBy::Stopped)
        {
            found.paused = false;
        }
        found.process_key = Some(process.to_owned());
    }
    if let Some(conversation) = conversation {
        found.conversation_key = Some(conversation.to_owned());
    }
    if let Some(session) = session {
        found.session_id = Some(session.to_owned());
    }
    true
}

/// Bindings for one folder's checked file: new agents get one, changed
/// spec is recorded, a changed provider or folder supersedes the old one,
/// agents the file dropped are superseded, and an id back in the file takes
/// back its conversation. `None` is an untrusted folder, or a trusted one
/// whose file and bindings are both gone: its agents run on, unmanaged.
/// The places a project's agents can run on: this host, with a checkout
/// of it here, and the sandbox whose clone is it, a project of its own.
pub(super) fn places_for(folder: &str) -> crate::projects::placement::Places {
    use crate::projects::placement::{Candidate, Places};
    use vendetta_protocol::rpc::projects::{CheckoutState, HOST};
    let Some(key) = file::project_key(folder) else {
        return Places::default();
    };
    let records = crate::projects::registry::records().unwrap_or_default();
    let record = records.iter().find(|record| record.id == key);
    let mut candidates = Vec::new();
    let host = record
        .into_iter()
        .flat_map(|record| record.checkouts.iter())
        .filter(|checkout| checkout.own_host() && checkout.state == CheckoutState::Present)
        .find_map(|checkout| file::root_of(Path::new(&checkout.path)))
        .and_then(|root| root.to_str().map(str::to_owned))
        // The file's own root, a checkout here, is one before any record says so.
        .or_else(|| {
            (vendetta_people::people::sandboxes::project_file::sandbox_of(folder).is_none())
                .then(|| folder.to_owned())
        });
    if let Some(root) = host {
        candidates.push(Candidate {
            place: HOST.into(),
            root,
            os: std::env::consts::OS.into(),
            tags: vendetta_base::config::load_current()
                .map(|config| config.worker.tags)
                .unwrap_or_default(),
            alias: own_alias(HOST),
        });
    }
    for sandbox in vendetta_people::people::sandboxes::project_file::places() {
        if file::project_key(&sandbox.clone).as_deref() == Some(key.as_str()) {
            candidates.push(Candidate {
                alias: own_alias(&sandbox.name),
                place: sandbox.name,
                root: sandbox.clone,
                os: sandbox.os,
                tags: sandbox.tags,
            });
        }
    }
    // With a coordinator, each other worker's checkout of it: on `WORKER`
    // or `WORKER/SANDBOX`, its main checkout there when it has several;
    // never a run, which ends with its agents.
    let runs = crate::projects::registry::runs();
    let fleet = crate::projects::registry::fleet_places();
    let mut theirs: Vec<&vendetta_protocol::rpc::projects::Checkout> = record
        .into_iter()
        .flat_map(|record| record.checkouts.iter())
        .filter(|checkout| !checkout.worker.is_empty() && checkout.state == CheckoutState::Present)
        .filter(|checkout| !runs.contains(&checkout.place))
        .collect();
    theirs.sort_by_key(|checkout| checkout.path.len());
    let local = candidates.len();
    for checkout in theirs {
        if candidates.iter().any(|c| c.place == checkout.place) {
            continue;
        }
        let known = fleet.iter().find(|place| place.place == checkout.place);
        candidates.push(Candidate {
            place: checkout.place.clone(),
            root: checkout.path.clone(),
            os: known.map(|place| place.os.clone()).unwrap_or_default(),
            tags: known.map(|place| place.tags.clone()).unwrap_or_default(),
            alias: None,
        });
    }
    // A sandbox project's agents run in its sandbox unless its record says otherwise.
    let default = record
        .map(|record| record.default_place.clone())
        .filter(|place| place != HOST || candidates[..local].iter().all(|c| c.place == HOST))
        .or_else(|| {
            vendetta_people::people::sandboxes::project_file::sandbox_of(folder)
                .map(|link| link.sandbox.name.clone())
        })
        .unwrap_or_else(|| HOST.into());
    Places {
        candidates,
        default,
    }
}

/// Whether the bound agent is currently alive, either as a local process or
/// in the worker's live agent listing (including sandboxes and fleet).
pub(super) fn binding_alive(bound: &Declared, live: &[Value]) -> bool {
    process_alive(bound.process_key.as_deref())
        || live.iter().any(|agent| {
            ["conversation_key", "process_key"].iter().any(|field| {
                agent[*field]
                    .as_str()
                    .is_some_and(|value| bound.names(value))
            })
        })
}

/// `places` without those where placement rules deny `provider`.
/// Returns `Err` when placement can't be judged (e.g. config or sharing
/// grants can't be read).
pub(super) fn allowed_places(
    places: &crate::projects::placement::Places,
    provider: &str,
) -> Result<crate::projects::placement::Places> {
    let mut candidates = Vec::new();
    for candidate in &places.candidates {
        if crate::rules::harness_denied(&candidate.place, provider)?.is_none() {
            candidates.push(candidate.clone());
        }
    }
    Ok(crate::projects::placement::Places {
        candidates,
        default: places.default.clone(),
    })
}

/// Why `provider` waits for a place in `folder`'s project: placement rules
/// deny it on every place it has, saying the first one's reason.
pub(super) fn denied_everywhere(folder: &str, provider: &str) -> Option<String> {
    let places = places_for(folder);
    let mut reasons = places
        .candidates
        .iter()
        .map(|candidate| crate::rules::harness_denied(&candidate.place, provider));
    let first = reasons.next()?.ok()??;
    reasons
        .all(|reason| matches!(reason, Ok(Some(_))))
        .then(|| format!("placement rules deny {provider} on every place: {first}"))
}

/// With a coordinator, this worker's own place `place` as the others name
/// it: its name, or `NAME/SANDBOX`. None alone, or before it was told its name.
pub(super) fn own_alias(place: &str) -> Option<String> {
    if !vendetta_base::enrollment::enrolled() {
        return None;
    }
    let me = crate::projects::registry::me();
    (!me.is_empty()).then(|| crate::places::join(&me, place))
}

/// An agent's `cwd` in the file, resolved in its file's root, as it is in
/// checkout `root`.
pub(super) fn cwd_in(folder: &str, cwd: &str, root: &str) -> String {
    match Path::new(cwd).strip_prefix(folder) {
        Ok(rest) if rest.as_os_str().is_empty() => root.to_owned(),
        Ok(rest) => Path::new(root).join(rest).to_string_lossy().into_owned(),
        Err(_) => cwd.to_owned(),
    }
}

pub(super) fn bind(
    folder: &str,
    checked: Option<&Checked>,
    trusted: bool,
    places: &crate::projects::placement::Places,
    live: &[Value],
) -> Result<()> {
    use crate::projects::placement::{decide, random};
    use vendetta_agents::agents::bindings::Placed;
    if checked.is_some() && vendetta_base::config::load_current().is_err() {
        return Ok(());
    }
    bindings::update(|store| {
        let Some(checked) = checked else {
            for agent in store
                .agents
                .iter_mut()
                .filter(|agent| agent.folder == folder)
            {
                if trusted {
                    // The file is gone: no longer managed.
                    if !agent.superseded {
                        agent.superseded = true;
                    }
                } else {
                    agent.untrusted = true;
                }
            }
            store
                .agents
                .retain(|agent| !(agent.superseded && agent.key().is_none()));
            return Ok(());
        };
        for agent in store
            .agents
            .iter_mut()
            .filter(|agent| agent.folder == folder)
        {
            agent.untrusted = false;
        }
        for agent in &checked.agents {
            // Places where placement rules deny its harness drop out; an
            // unreadable config or sharing grant leaves bindings untouched.
            let Ok(allowed) = allowed_places(places, agent.provider.as_str()) else {
                continue;
            };
            let current = store
                .agents
                .iter()
                .find(|bound| bound.folder == folder && bound.id == agent.id && !bound.superseded)
                .and_then(|bound| {
                    bound.place.clone().or_else(|| {
                        places
                            .candidates
                            .iter()
                            .find(|c| c.root == folder)
                            .map(|c| Placed {
                                place: c.place.clone(),
                                root: c.root.clone(),
                                selector: String::new(),
                            })
                    })
                });
            let placed = decide(current.as_ref(), agent.on.as_ref(), &allowed, random);
            let cwd = placed
                .as_ref()
                .map(|placed| cwd_in(folder, &agent.cwd, &placed.root));
            let target_cwd = cwd.as_deref().unwrap_or(agent.cwd.as_str());
            let reclaimable_alive = store.agents.iter().rev().any(|bound| {
                let same_root =
                    bound.place.as_ref().map(|p| &p.root) == placed.as_ref().map(|p| &p.root);
                bound.folder == folder
                    && bound.id == agent.id
                    && bound.superseded
                    && bound.provider == agent.provider.as_str()
                    && bound.cwd == target_cwd
                    && binding_alive(bound, live)
                    && (placed.is_none() || bound.place.is_none() || same_root)
            });
            let existing = store
                .agents
                .iter_mut()
                .find(|bound| bound.folder == folder && bound.id == agent.id && !bound.superseded);
            if let Some(bound) = existing {
                if bound.key().is_none()
                    && bound.session_id.is_none()
                    && bound.starting.is_none()
                    && reclaimable_alive
                {
                    bound.superseded = true;
                } else {
                    let alive = binding_alive(bound, live);
                    let same_place = match (&placed, &bound.place) {
                        (Some(placed), Some(was)) => {
                            placed.place == was.place && placed.root == was.root
                        }
                        (Some(placed), None) => placed.root == folder,
                        (None, None) => bound.session_id.is_none() || alive,
                        (None, Some(_)) => alive,
                    };
                    if bound.provider == agent.provider.as_str()
                        && same_place
                        && cwd.as_ref().is_none_or(|cwd| *cwd == bound.cwd)
                    {
                        let spec = agent.spec(&checked.project);
                        if bound.spec != spec {
                            bound.spec = spec;
                        }
                        if placed.is_some() && bound.place != placed {
                            bound.place = placed;
                        }
                        continue;
                    }
                    // Another provider, folder, or place: the old conversation
                    // runs on, unmanaged.
                    bound.superseded = true;
                }
            }
            let cwd = cwd.unwrap_or_else(|| agent.cwd.clone());
            // An id back in the file takes back its conversation, the newest
            // left with its provider, folder, and place (or a matching alive one).
            if let Some(bound) = store.agents.iter_mut().rev().find(|bound| {
                let same_root =
                    bound.place.as_ref().map(|p| &p.root) == placed.as_ref().map(|p| &p.root);
                let reclaim_alive = binding_alive(bound, live)
                    && (placed.is_none() || bound.place.is_none() || same_root);
                bound.folder == folder
                    && bound.id == agent.id
                    && bound.superseded
                    && bound.provider == agent.provider.as_str()
                    && bound.cwd == cwd
                    && ((placed.is_some() && same_root) || reclaim_alive)
            }) {
                bound.superseded = false;
                bound.spec = agent.spec(&checked.project);
                if placed.is_some() {
                    bound.place = placed;
                }
                continue;
            }
            // The store is bounded: the oldest superseded binding goes first.
            if store.agents.len() >= bindings::MAX_DECLARED
                && let Some(oldest) = store.agents.iter().position(|bound| bound.superseded)
            {
                store.agents.remove(oldest);
            }
            store.agents.push(Declared {
                folder: folder.to_owned(),
                id: agent.id.clone(),
                provider: agent.provider.as_str().to_owned(),
                cwd,
                process_key: None,
                conversation_key: None,
                session_id: None,
                paused: false,
                idle_stopped: false,
                failed: None,
                superseded: false,
                untrusted: false,
                starting: None,
                resuming: false,
                // None while no place matches its `on`: it waits for one.
                place: placed,
                spec: agent.spec(&checked.project),
            });
        }
        let ids: HashSet<&str> = checked
            .agents
            .iter()
            .map(|agent| agent.id.as_str())
            .collect();
        for bound in store
            .agents
            .iter_mut()
            .filter(|bound| bound.folder == folder)
        {
            if !ids.contains(bound.id.as_str()) {
                bound.superseded = true;
            }
        }
        // A superseded binding that never named a process has nothing to show.
        store
            .agents
            .retain(|agent| !(agent.superseded && agent.key().is_none()));
        Ok(())
    })
    .context("Declared agents")
}
