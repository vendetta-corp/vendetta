//! Project trust, per-declaration approvals, content digests, starting, and
//! adopting running agents into declared bindings.

use super::check::{Agent, check, check_id};
use super::workflows::from_workflow;
use super::{
    MAX_AGENTS, MAX_SCHEDULES, MAX_TRUSTED, MAX_WORKFLOWS, TRUST, TRUST_LOCK, files, project_key,
    read_folder, refuse_elsewhere, refuse_inside,
};
use crate::projects::registry;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    sync::Mutex,
};
use vendetta_agents::agents::bindings::{
    Declared, MAX_DECLARED, RESTARTS, bump, directory, load, set_over, update, update_in,
};
use vendetta_protocol::rpc::agents::{Approved, DeclaredStarted, Trust as TrustAnswer};
use vendetta_protocol::rpc::control::Adopted;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::projects) struct Trust {
    /// By project id (`identity.rs`).
    #[serde(default)]
    pub(in crate::projects) projects: BTreeMap<String, Trusted>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::projects) struct Trusted {
    pub(in crate::projects) trusted_ms: i64,
    /// What the owner approved in the project's file, as `agent:ID`,
    /// `schedule:ID`, and `workflow:NAME`: everything in it when they trusted it, then each id
    /// added since. An id leaving the file leaves this too.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(in crate::projects) approved: BTreeSet<String>,
    /// Each approved item's content as last approved or applied, by its
    /// digest ([`versions_in`]): in a shared sandbox project, a changed
    /// one waits for the owner's approval of that version.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(in crate::projects) versions: BTreeMap<String, String>,
}

/// An approval's key: `agent:ID`, `schedule:ID`, or `workflow:NAME`.
pub(in crate::projects) fn item(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

impl Trust {
    fn entry(&self, folder: &str) -> Option<&Trusted> {
        self.projects.get(&project_key(folder)?)
    }

    /// Whether the project of root `folder` is trusted.
    pub(in crate::projects) fn trusts(&self, folder: &str) -> bool {
        self.entry(folder).is_some()
    }

    /// Whether the owner approved `id` in `folder`'s file; a workflow's
    /// agent or schedule needs only the project's trust.
    pub(in crate::projects) fn approves(&self, folder: &str, kind: &str, id: &str) -> bool {
        self.entry(folder).is_some_and(|trusted| {
            (kind != "workflow" && from_workflow(id)) || trusted.approved.contains(&item(kind, id))
        })
    }

    /// The version of `item` last approved or applied in `folder`'s project.
    pub(in crate::projects) fn version(&self, folder: &str, item: &str) -> Option<&str> {
        self.entry(folder)
            .and_then(|trusted| trusted.versions.get(item))
            .map(String::as_str)
    }
}

/// Each agent's and schedule's content in a file's text, by approval key:
/// a digest of its table, so any change to one shows. Empty for text that
/// does not parse.
pub(in crate::projects) fn versions_in(text: &str) -> BTreeMap<String, String> {
    use sha2::{Digest, Sha256};
    let Ok(table) = text.parse::<toml::Table>() else {
        return BTreeMap::new();
    };
    let mut versions = BTreeMap::new();
    for (section, kind) in [("agents", "agent"), ("schedules", "schedule")] {
        for (id, value) in table
            .get(section)
            .and_then(toml::Value::as_table)
            .into_iter()
            .flatten()
        {
            let digest = format!("{:x}", Sha256::digest(value.to_string().as_bytes()));
            versions.insert(item(kind, id), digest[..16].to_owned());
        }
    }
    versions
}

/// Records `versions` as the approved ones of `items` in a trusted folder.
pub(in crate::projects) fn approve_versions(
    folder: &str,
    versions: &BTreeMap<String, String>,
    items: impl Fn(&str) -> bool,
) -> Result<()> {
    let Some(key) = project_key(folder) else {
        return Ok(());
    };
    change_trust(&key.clone(), false, |store: &mut Trust| {
        if let Some(entry) = store.projects.get_mut(&key) {
            for (item, version) in versions.iter().filter(|(item, _)| items(item)) {
                entry.versions.insert(item.clone(), version.clone());
            }
        }
        Ok(())
    })
}

/// The agent and schedule ids and workflow names a file's text names,
/// valid or not, as approval keys.
pub(in crate::projects) fn items_in(text: &str) -> BTreeSet<String> {
    let Ok(table) = text.parse::<toml::Table>() else {
        return BTreeSet::new();
    };
    let mut items = BTreeSet::new();
    for (section, kind) in [("agents", "agent"), ("schedules", "schedule")] {
        if let Some(entries) = table.get(section).and_then(toml::Value::as_table) {
            items.extend(entries.keys().map(|id| item(kind, id)));
        }
    }
    items.extend(
        table
            .get("workflows")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(|name| item("workflow", name)),
    );
    items
}

pub(in crate::projects) fn trust() -> Result<Trust> {
    load(&directory(), TRUST)
}

/// The trust as the coordinator keeps it (#39): each project's entry by id.
pub(in crate::projects) fn trust_shared() -> Result<serde_json::Map<String, Value>> {
    Ok(trust()?
        .projects
        .into_iter()
        .filter_map(|(id, trusted)| Some((id, serde_json::to_value(trusted).ok()?)))
        .collect())
}

/// Keeps the coordinator's trust in place of this worker's copy; an entry
/// that does not read is left out. Whether it changed.
pub(in crate::projects) fn adopt_trust(shared: serde_json::Map<String, Value>) -> Result<bool> {
    let projects: BTreeMap<String, Trusted> = shared
        .into_iter()
        .filter_map(|(id, trusted)| Some((id, serde_json::from_value(trusted).ok()?)))
        .take(MAX_TRUSTED)
        .collect();
    update_in(&directory(), TRUST, TRUST_LOCK, |store: &mut Trust| {
        let changed = store.projects != projects;
        store.projects = projects;
        Ok(changed)
    })
}

vendetta_instance::instance_local! {
    /// Held for an owner's whole change, so that two at once reach the
    /// coordinator in the order they are kept here.
    static CHANGING: Mutex<()> = Mutex::new(());
}

/// Changes project `key`'s trust: an owner's, while coordinated, at the
/// coordinator first, which tells the other workers, so that one it refuses
/// or cannot be asked changes nothing here. The worker's own (approvals kept
/// with the file) is made here and then sent; the next sync brings the
/// coordinator's back. A made host's trust is its own ([`refuse_elsewhere`]
/// leaves only its removal).
fn change_trust<T>(key: &str, owner: bool, change: impl Fn(&mut Trust) -> Result<T>) -> Result<T> {
    let coordinated = registry::coordinated() && !registry::contained();
    let _changing = owner.then(|| {
        CHANGING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    });
    if owner && coordinated {
        registry::store().writable()?;
        let mut asked = trust()?;
        let (before, _, after) = changed(&mut asked, key, &change)?;
        if before != after {
            send_trust(key, after)?;
        }
    }
    let (before, result, after) =
        update_in(&directory(), TRUST, TRUST_LOCK, |trust: &mut Trust| {
            changed(trust, key, &change)
        })?;
    if !owner
        && coordinated
        && before != after
        && let Err(error) = send_trust(key, after)
    {
        eprintln!("Project files: trust of {key} not sent: {error:#}");
    }
    Ok(result)
}

/// `change` made to `trust`: project `key`'s entry before it and after.
fn changed<T>(
    trust: &mut Trust,
    key: &str,
    change: impl Fn(&mut Trust) -> Result<T>,
) -> Result<(Option<Trusted>, T, Option<Trusted>)> {
    let before = trust.projects.get(key).cloned();
    let result = change(trust)?;
    Ok((before, result, trust.projects.get(key).cloned()))
}

fn send_trust(key: &str, trusted: Option<Trusted>) -> Result<()> {
    let request = vendetta_protocol::rpc::coordinator::ProjectsTrust {
        id: key.to_owned(),
        trusted: trusted.map(serde_json::to_value).transpose()?,
    };
    vendetta_base::link::coordinator_call("projects_trust", serde_json::to_value(request)?)?;
    Ok(())
}

/// The canonical folder a path names.
pub(in crate::projects) fn canonical(path: &str) -> Result<String> {
    let path = Path::new(path);
    ensure!(
        path.is_absolute(),
        "Give the project folder's absolute path"
    );
    let resolved = fs::canonicalize(path).ok().filter(|path| path.is_dir());
    // A sandbox's clone on a box is no folder here; its root is its path.
    let resolved = match resolved {
        Some(resolved) => resolved,
        None if path.to_str().is_some_and(|folder| {
            vendetta_people::people::sandboxes::project_file::sandbox_of(folder).is_some()
        }) =>
        {
            path.to_path_buf()
        }
        None => anyhow::bail!("{} is not a folder", path.display()),
    };
    resolved
        .to_str()
        .map(str::to_owned)
        .context("The folder's path must be UTF-8")
}

/// A file's content as clients were shown it: the SHA-256 of its text, or
/// empty when there is none.
pub(in crate::projects) fn content_hash(text: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    text.map(|text| format!("{:x}", Sha256::digest(text.as_bytes())))
        .unwrap_or_default()
}

/// Refuses, with `changed`, a decision about a file that is no longer what
/// the owner was shown, and one about a file that does not check, whose
/// listing could not show what it runs; returns its text.
fn as_shown(folder: &str, shown: &str, master: Option<&str>) -> Result<Option<String>> {
    let text = read_folder(folder)?;
    ensure!(
        content_hash(text.as_deref()) == shown,
        "changed: {folder}'s vendetta.toml changed since it was shown; look at it again"
    );
    if let Some(text) = text.as_deref().filter(|text| !text.trim().is_empty()) {
        // As the worker checked it: by the project the folder is known as.
        let known_as = files()
            .into_iter()
            .find(|file| file.folder == folder)
            .map(|file| file.checked_as);
        check(Path::new(folder), text, master, known_as.as_deref()).map_err(|error| {
            anyhow::anyhow!(
                "{folder}'s vendetta.toml does not check, so nothing in it can be trusted or approved: {error:#}"
            )
        })?;
    }
    Ok(text)
}

/// Trusts or stops trusting a folder; the caller checked it is the owner.
/// Trusting a folder approves everything its file declares now. A folder
/// that is gone is untrusted by the path it was trusted at.
pub fn set_trust(
    folder: &str,
    project_id: Option<&str>,
    trusted: bool,
    shown: Option<&str>,
    master: Option<&str>,
) -> Result<TrustAnswer> {
    match trusted {
        true => refuse_elsewhere()?,
        false => refuse_inside()?,
    }
    // Untrusted by its id alone once no checkout of it is left.
    if !trusted && folder.is_empty() {
        let key = project_id.context("trust_project takes a folder or a project_id")?;
        change_trust(key, true, |store: &mut Trust| {
            store.projects.remove(key);
            Ok(())
        })?;
        return Ok(TrustAnswer {
            folder: None,
            id: key.to_owned(),
            trusted: false,
        });
    }
    let folder = canonical(folder)?;
    let key = keyed(&folder)?;
    ensure!(
        project_id.is_none_or(|id| id == key),
        "{folder} is not a checkout of {}",
        project_id.unwrap_or_default()
    );
    if !trusted {
        change_trust(&key, true, |store: &mut Trust| {
            store.projects.remove(&key);
            Ok(())
        })?;
        return Ok(TrustAnswer {
            folder: Some(folder),
            id: key,
            trusted: false,
        });
    }
    // What trusting approves is the file the owner was shown.
    let shown = shown.context("Trusting a project takes the hash of the file you were shown")?;
    let text = as_shown(&folder, shown, master)?;
    let approved = text.as_deref().map(items_in).unwrap_or_default();
    let versions = text.as_deref().map(versions_in).unwrap_or_default();
    let trusted_ms = chrono::Utc::now().timestamp_millis();
    change_trust(&key, true, |store: &mut Trust| {
        if store.projects.contains_key(&key) {
            return Ok(());
        }
        ensure!(
            store.projects.len() < MAX_TRUSTED,
            "At most {MAX_TRUSTED} trusted projects"
        );
        store.projects.insert(
            key.clone(),
            Trusted {
                trusted_ms,
                approved: approved.clone(),
                versions: versions.clone(),
            },
        );
        Ok(())
    })?;
    Ok(TrustAnswer {
        folder: Some(folder),
        id: key,
        trusted: true,
    })
}

/// The project id a root's trust is kept by, or why it has none.
fn keyed(folder: &str) -> Result<String> {
    project_key(folder).with_context(|| {
        format!("{folder} is in no git repository: a project file is read from its default branch")
    })
}

/// The owner approves an agent, schedule, or workflow added to a trusted
/// folder's file.
pub fn approve(
    folder: &str,
    kind: &str,
    id: &str,
    shown: &str,
    master: Option<&str>,
) -> Result<Approved> {
    refuse_elsewhere()?;
    ensure!(
        matches!(kind, "agent" | "schedule" | "workflow"),
        "Approve an agent, a schedule, or a workflow"
    );
    match kind {
        "workflow" => ensure!(
            vendetta_base::settings::workflows::valid_name(id),
            "{id:?} is not a workflow name"
        ),
        "agent" => check_id("Agent", id)?,
        _ => check_id("Schedule", id)?,
    }
    let folder = canonical(folder)?;
    let text = as_shown(&folder, shown, master)?.unwrap_or_default();
    ensure!(
        items_in(&text).contains(&item(kind, id)),
        "{folder}'s vendetta.toml has no {kind} {id}"
    );
    let key = keyed(&folder)?;
    change_trust(&key, true, |store: &mut Trust| {
        let entry = store
            .projects
            .get_mut(&key)
            .with_context(|| format!("{folder}'s project is not trusted"))?;
        ensure!(
            entry.approved.len() < 4 * (MAX_AGENTS + MAX_SCHEDULES + MAX_WORKFLOWS),
            "Too many approvals"
        );
        entry.approved.insert(item(kind, id));
        // This version of it: in a shared sandbox project, approving a
        // changed one is how it applies.
        if let Some(version) = versions_in(&text).remove(&item(kind, id)) {
            entry.versions.insert(item(kind, id), version);
        }
        Ok(())
    })?;
    bump();
    Ok(Approved {
        folder,
        kind: kind.to_owned(),
        id: id.to_owned(),
        approved: true,
    })
}

/// Keeps only the approvals `present` in a trusted folder's valid file: an id
/// that left it needs approval again to come back.
pub(in crate::projects) fn keep_approvals(folder: &str, present: &BTreeSet<String>) -> Result<()> {
    let Some(key) = project_key(folder) else {
        return Ok(());
    };
    change_trust(&key.clone(), false, |store: &mut Trust| {
        if let Some(entry) = store.projects.get_mut(&key) {
            entry.approved.retain(|item| present.contains(item));
            entry.versions.retain(|item, _| present.contains(item));
        }
        Ok(())
    })
}

/// The agent as its binding last recorded it, without its brief, and its
/// project: what resumes it while its file is gone or invalid.
pub(in crate::projects) fn recorded(declared: &Declared) -> Option<(Agent, String)> {
    let provider = vendetta_base::harnesses::get(&declared.provider)?
        .id()
        .clone();
    let project = declared
        .spec
        .project
        .clone()
        .unwrap_or_else(|| vendetta_agents::agents::discovery::project(&declared.folder));
    Some((
        Agent {
            id: declared.id.clone(),
            name: declared.spec.name.clone(),
            provider,
            model: declared.spec.model.clone(),
            effort: declared.spec.effort.clone(),
            headless: declared.spec.headless,
            cwd: declared.cwd.clone(),
            brief: None,
            manager: declared.spec.manager,
            managed_by: declared.spec.managed_by.clone(),
            idle_stop: declared.spec.idle_stop,
            on: None,
            role: declared.spec.role.clone(),
        },
        project,
    ))
}

/// The owner starts a paused or failed agent.
pub fn start(folder: &str, id: &str) -> Result<DeclaredStarted> {
    refuse_elsewhere()?;
    let folder = canonical(folder)?;
    update(|store| {
        let agent = store
            .agents
            .iter_mut()
            .find(|agent| agent.folder == folder && agent.id == id && agent.active())
            .with_context(|| format!("{folder} declares no agent {id} Vendetta has seen"))?;
        // Clearing a start in flight would lose the agent it starts.
        ensure!(agent.starting.is_none(), "{id} is starting already");
        // Closed where it runs, away from here: this start is later than that.
        if let Some(process) = agent.process_key.take_if(|key| {
            vendetta_protocol::worker_identity(key).is_some()
                || vendetta_protocol::sandbox_identity(key).is_some()
        }) && agent.paused
        {
            set_over(agent, &process);
        }
        agent.paused = false;
        agent.idle_stopped = false;
        agent.failed = None;
        // One that never named its conversation starts a fresh one.
        if agent.session_id.is_none() {
            agent.process_key = None;
            agent.conversation_key = None;
        }
        Ok(())
    })?;
    RESTARTS
        .lock()
        .unwrap()
        .push((folder.clone(), id.to_owned()));
    bump();
    Ok(DeclaredStarted {
        folder,
        id: id.to_owned(),
        started: true,
    })
}

/// The owner binds a declared agent to a conversation already running, so
/// trusting the folder, or its next pass, starts none beside it: `listed`,
/// a live agent as `list_agents` gave it, of the declared provider, with its
/// conversation named, in the folder's sandbox or, for a host folder, in the
/// folder. Allowed before trust; the file is the one the owner was shown.
pub fn adopt(
    folder: &str,
    id: &str,
    shown: &str,
    master: Option<&str>,
    listed: &Value,
) -> Result<Adopted> {
    refuse_elsewhere()?;
    let folder = canonical(folder)?;
    let text = as_shown(&folder, shown, master)?
        .with_context(|| format!("{folder} has no vendetta.toml"))?;
    let known_as = files()
        .into_iter()
        .find(|file| file.folder == folder)
        .map(|file| file.checked_as);
    let checked = check(Path::new(&folder), &text, master, known_as.as_deref())?;
    let spec = checked
        .agents
        .iter()
        .find(|agent| agent.id == id)
        .with_context(|| format!("{folder}'s vendetta.toml declares no agent {id}"))?;
    let text_of = |field: &str| listed[field].as_str().unwrap_or_default();
    let (conversation, process, session) = (
        text_of("conversation_key"),
        text_of("process_key"),
        text_of("session_id"),
    );
    ensure!(
        text_of("provider") == spec.provider.as_str(),
        "{id} is declared as {}, and that agent runs {}",
        spec.provider,
        text_of("provider")
    );
    ensure!(
        !session.is_empty() && !conversation.is_empty() && conversation != process,
        "That agent has not named its conversation yet; try again once it has"
    );
    ensure!(
        listed.get("shared").is_none_or(Value::is_null),
        "That agent is another person's"
    );
    match vendetta_people::people::sandboxes::project_file::sandbox_of(&folder) {
        Some(link) => ensure!(
            listed["sandbox"]["name"] == link.sandbox.name.as_str(),
            "That agent does not run in {}'s sandbox",
            link.sandbox.name
        ),
        None => ensure!(
            listed["sandbox"].is_null()
                && fs::canonicalize(text_of("cwd")).is_ok_and(|cwd| cwd.starts_with(&folder)),
            "That agent does not run in {folder}"
        ),
    }
    let trusted = trust()?.trusts(&folder);
    update(|store| {
        ensure!(
            !store.agents.iter().any(|other| {
                other.active()
                    && !(other.folder == folder && other.id == id)
                    && (other.names(conversation) || other.names(process))
            }),
            "That agent is already another declared agent"
        );
        if let Some(bound) = store
            .agents
            .iter_mut()
            .find(|bound| bound.folder == folder && bound.id == id && !bound.superseded)
        {
            ensure!(bound.starting.is_none(), "{id} is starting already");
            if bound.names(conversation) {
                return Ok(());
            }
            // Its own conversation, if it had one, is left as superseded:
            // the id taking it back would resume it.
            bound.superseded = true;
        }
        store
            .agents
            .retain(|agent| !(agent.superseded && agent.key().is_none()));
        ensure!(
            store.agents.len() < MAX_DECLARED,
            "At most {MAX_DECLARED} declared agents"
        );
        store.agents.push(Declared {
            folder: folder.clone(),
            id: id.to_owned(),
            provider: spec.provider.as_str().to_owned(),
            cwd: spec.cwd.clone(),
            process_key: (!process.is_empty()).then(|| process.to_owned()),
            conversation_key: Some(conversation.to_owned()),
            session_id: Some(session.to_owned()),
            paused: false,
            idle_stopped: false,
            failed: None,
            superseded: false,
            untrusted: !trusted,
            starting: None,
            resuming: false,
            place: None,
            spec: spec.spec(&checked.project),
        });
        Ok(())
    })?;
    bump();
    Ok(Adopted {
        folder,
        id: id.to_owned(),
        conversation_key: conversation.to_owned(),
    })
}
