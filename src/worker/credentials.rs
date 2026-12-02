//! A worker's synced credentials (docs/coordinator.md, "Synced credentials";
//! docs/dev/coordinator.md, "Sealed credentials"). A credential stays on its
//! worker unless the owner syncs it: then it goes to the coordinator sealed
//! (`vendetta_secrets::sealed`), and every worker it is sealed to keeps the
//! latest sealed copy in `coordinator/credentials/`, opened with its own
//! `seal.key` only when a value is asked for. A worker that joins later gets
//! a credential's key only once the owner approves it on a worker that holds
//! it, which re-wraps the key. Under a `refresh:NAME` lease, only its holder
//! pushes, with its epoch.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{sync::Mutex, time::Duration};
use vendetta_protocol::Event;
use vendetta_protocol::rpc::ui;
use vendetta_secrets::sealed::{Kept, Sealed, public_key, valid_name};

const CALL_TIME: Duration = Duration::from_secs(20);

/// The sealed copies kept here.
fn records() -> Kept {
    Kept::new(vendetta_protocol::state_directory().join("coordinator/credentials"))
}

/// The sealed copy kept here of `name`, if any.
fn kept(name: &str) -> Option<Sealed> {
    records().get(name).ok().flatten()
}

/// The copy kept here of `name` when it is sealed to this worker's id now.
/// One sealed to another id, of an earlier enrollment or another
/// coordinator, says nothing of this one's versions and opens nothing: a
/// worker joining a fresh coordinator gets a new id and takes its version 1.
fn mine(name: &str) -> Option<Sealed> {
    let me = me().ok()?;
    kept(name).filter(|sealed| sealed.keys.contains_key(&me))
}

fn keep(sealed: &Sealed) -> Result<()> {
    records().put(sealed)
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

static PUBLISH: Mutex<Option<Publish>> = Mutex::new(None);

/// How the worker tells its clients a synced credential changed.
pub fn install(publish: Publish) {
    *PUBLISH.lock().unwrap() = Some(publish);
}

fn changed() {
    vendetta_secrets::page::synced_changed();
    if let Some(publish) = PUBLISH.lock().unwrap().as_ref() {
        publish(&Event::Secrets {
            changed: Vec::new(),
        });
    }
}

/// What the Secrets page shows of them: the coordinator's list, or while it
/// is unreachable the copies kept here.
pub struct Page;

impl vendetta_secrets::Synced for Page {
    fn list(&self) -> Option<Vec<vendetta_secrets::SyncedRow>> {
        me().ok()?;
        let rows = match list() {
            Ok(answer) => answer["credentials"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|entry| vendetta_secrets::SyncedRow {
                    name: entry["name"].as_str().unwrap_or_default().to_owned(),
                    version: entry["version"].as_u64().unwrap_or_default(),
                    holders: entry["holders"].as_array().map_or(0, Vec::len),
                    here: entry["here"] == true,
                    pending: entry["pending_workers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|worker| {
                            (
                                worker["id"].as_str().unwrap_or_default().to_owned(),
                                worker["name"].as_str().unwrap_or_default().to_owned(),
                            )
                        })
                        .collect(),
                })
                .collect(),
            Err(_) => held()
                .into_iter()
                .filter_map(|name| mine(&name))
                .map(|sealed| vendetta_secrets::SyncedRow {
                    here: true,
                    holders: sealed.keys.len(),
                    version: sealed.version,
                    name: sealed.name,
                    pending: Vec::new(),
                })
                .collect(),
        };
        Some(rows)
    }

    fn approve(&self, name: &str, worker: &str) -> Result<()> {
        approve(name, worker).map(drop)
    }
}

fn me() -> Result<String> {
    crate::worker::coordinator::worker_id()
        .context("coordinator_off: this worker has joined no coordinator")
}

fn link() -> Result<std::sync::Arc<crate::coordinator::link::Link>> {
    crate::worker::fleet::link().context("coordinator_unreachable: the coordinator's link is down")
}

fn ask(method: &str, params: Value) -> Result<Value> {
    link()?.lease()?.call(method, params, CALL_TIME)
}

/// The coordinator said each credential's version: fetch those newer than
/// the copy kept here sealed to this worker's id, or with none.
pub fn told(versions: Vec<(String, u64)>) {
    // Who holds each, and who waits, may have changed with them.
    vendetta_secrets::page::synced_changed();
    let stale: Vec<String> = versions
        .into_iter()
        .filter(|(name, version)| {
            valid_name(name) && mine(name).is_none_or(|sealed| sealed.version < *version)
        })
        .map(|(name, _)| name)
        .collect();
    if stale.is_empty() {
        return;
    }
    // Off the link's thread: the answers come through it.
    let _ = std::thread::Builder::new()
        .name("credentials".into())
        .spawn(move || {
            let mut any = false;
            for name in stale {
                match fetch(&name) {
                    Ok(took) => any |= took,
                    Err(error) => eprintln!("Synced credential {name}: {error:#}"),
                }
            }
            if any {
                changed();
            }
        });
}

/// Takes the coordinator's newest `name` when it opens here; true when kept.
fn fetch(name: &str) -> Result<bool> {
    let sealed: Sealed = serde_json::from_value(ask("credential_get", json!({"name": name}))?)?;
    ensure!(
        sealed.name == name,
        "The coordinator answered another credential"
    );
    let me = me()?;
    if !sealed.keys.contains_key(&me) {
        // Not sealed to this worker (yet, or any more): nothing new to keep.
        return Ok(false);
    }
    if mine(name).is_some_and(|kept| kept.version >= sealed.version) {
        return Ok(false);
    }
    // Kept only once it opens: a record this worker cannot read is no update.
    sealed.open(&me, &crate::worker::identity::seal_secret()?)?;
    keep(&sealed)?;
    Ok(true)
}

/// The synced credentials sealed to this worker, by name.
pub fn held() -> Vec<String> {
    let Ok(me) = me() else {
        return Vec::new();
    };
    records()
        .all()
        .into_iter()
        .filter(|sealed| sealed.keys.contains_key(&me))
        .map(|sealed| sealed.name)
        .collect()
}

/// The value of synced credential `name`, opened here; `None` when it is not
/// synced to this worker. For the worker's providers and the Claude proxy only.
pub fn value(name: &str) -> Result<Option<Vec<u8>>> {
    let Some(sealed) = mine(name) else {
        return Ok(None);
    };
    Ok(Some(
        sealed.open(&me()?, &crate::worker::identity::seal_secret()?)?,
    ))
}

/// Each enrolled worker's id and public sealing key, as the coordinator lists them.
fn recipients() -> Result<Vec<(String, String, [u8; 32])>> {
    let answer = ask("credential_recipients", json!({}))?;
    answer["workers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|worker| {
            Ok((
                worker["id"].as_str().unwrap_or_default().to_owned(),
                worker["name"].as_str().unwrap_or_default().to_owned(),
                public_key(worker["seal_pub"].as_str().unwrap_or_default())?,
            ))
        })
        .collect()
}

/// The coordinator's record of `name`, if any.
fn current(name: &str) -> Result<Option<Sealed>> {
    match ask("credential_get", json!({"name": name})) {
        Ok(value) => Ok(Some(serde_json::from_value(value)?)),
        Err(error) if format!("{error:#}").contains("No credential") => Ok(None),
        Err(error) => Err(error),
    }
}

/// Pushes `sealed`, with this worker's epoch of `refresh:NAME` when it holds it.
fn push(sealed: &Sealed, epoch: Option<u64>) -> Result<Value> {
    let job = format!("refresh:{}", sealed.name);
    let epoch = epoch.or_else(|| {
        crate::worker::leases::held()
            .into_iter()
            .find(|lease| lease.job == job)
            .map(|lease| lease.epoch)
    });
    let mut params = json!({"credential": sealed});
    if let Some(epoch) = epoch {
        params["lease"] = json!({"job": job, "epoch": epoch});
    }
    let answer = ask("credential_put", params)?;
    keep(sealed)?;
    changed();
    Ok(answer)
}

/// `credential_sync`: a value synced, new or changed. A new credential is
/// sealed to every enrolled worker; a changed one, under a fresh key, to the
/// workers that hold it now, so a removed worker gets no later version.
pub fn sync(name: &str, value: &[u8], epoch: Option<u64>) -> Result<Value> {
    ensure!(valid_name(name), "Not a credential name: {name:?}");
    let normalized;
    let value = if name == CLAUDE {
        normalized = claude_value(value)?;
        &normalized[..]
    } else {
        value
    };
    let me = me()?;
    let workers = recipients()?;
    let current = current(name)?;
    let chosen: Vec<(String, [u8; 32])> = workers
        .into_iter()
        .filter(|(id, _, _)| {
            *id == me
                || current
                    .as_ref()
                    .is_none_or(|current| current.keys.contains_key(id))
        })
        .map(|(id, _, public)| (id, public))
        .collect();
    ensure!(
        chosen.iter().any(|(id, _)| *id == me),
        "This worker is not enrolled at its coordinator"
    );
    let version = current.as_ref().map_or(1, |current| current.version + 1);
    push(&Sealed::new(name, version, value, &chosen)?, epoch)
}

/// `credential_approve`: the owner gives worker `worker` (its name or id)
/// the key of `name`, which this worker holds.
pub fn approve(name: &str, worker: &str) -> Result<Value> {
    let me = me()?;
    let current = current(name)?.with_context(|| format!("No credential {name} is synced"))?;
    let (id, _, public) = recipients()?
        .into_iter()
        .find(|(id, known, _)| id == worker || known == worker)
        .with_context(|| format!("No worker {worker} is enrolled"))?;
    if current.keys.contains_key(&id) {
        bail!("{worker} holds {name} already");
    }
    let next = current.rewrapped(
        &me,
        &crate::worker::identity::seal_secret()?,
        (&id, &public),
    )?;
    push(&next, None)
}

/// `credential_list`: each synced credential, who holds it, and who waits
/// for approval; `here` when this worker keeps its current version, sealed
/// to its id now. Until then this worker is not among its holders, whatever
/// the coordinator's record is sealed to.
pub fn list() -> Result<Value> {
    let mut answer = ask("credential_list", json!({}))?;
    let me = me()?;
    if let Some(list) = answer["credentials"].as_array_mut() {
        for entry in list {
            let name = entry["name"].as_str().unwrap_or_default().to_owned();
            let version = entry["version"].as_u64().unwrap_or(u64::MAX);
            let here = mine(&name).is_some_and(|sealed| sealed.version >= version);
            entry["here"] = json!(here);
            if !here && let Some(holders) = entry["holders"].as_array_mut() {
                holders.retain(|holder| holder.as_str() != Some(me.as_str()));
            }
        }
    }
    Ok(answer)
}

/// `credential_forget`: `name` is synced no more; each worker keeps what it had.
pub fn forget(name: &str) -> Result<Value> {
    ensure!(valid_name(name), "Not a credential name: {name:?}");
    ask("credential_forget", json!({"name": name}))
}

/// The Claude login's synced credential (#39): `claudeAiOauth.accessToken`
/// and `expiresAt` only, never Claude's refresh token.
pub const CLAUDE: &str = "claude";
const CLAUDE_JOB: &str = "refresh:claude";

/// Of a Claude credentials file's bytes, what is synced.
fn claude_value(bytes: &[u8]) -> Result<Vec<u8>> {
    let file: Value = serde_json::from_slice(bytes)
        .context("The claude credential is Claude's credentials file")?;
    let oauth = &file["claudeAiOauth"];
    let access = oauth["accessToken"]
        .as_str()
        .filter(|access| !access.is_empty() && access.len() <= 4096)
        .context("The claude credential has no claudeAiOauth.accessToken")?;
    Ok(serde_json::to_vec(
        &json!({"claudeAiOauth": {"accessToken": access, "expiresAt": oauth["expiresAt"]}}),
    )?)
}

/// `claude_sync {has_login}`, the Claude proxy's only: whether the owner
/// synced the `claude` credential here, and then whether this worker, with
/// its own login, holds `refresh:claude`. Any other gets the synced token.
pub fn claude_sync(params: &ui::ClaudeSync) -> Result<ui::ClaudeSynced> {
    if mine(CLAUDE).is_none() {
        return Ok(ui::ClaudeSynced::default());
    }
    // Only a worker with Claude's own login asks for the lease, and so refreshes.
    if params.has_login && crate::worker::leases::gate(CLAUDE_JOB) {
        return Ok(ui::ClaudeSynced {
            synced: true,
            holder: Some(true),
            token: None,
        });
    }
    let Some(value) = value(CLAUDE)? else {
        return Ok(ui::ClaudeSynced::default());
    };
    let file: Value = serde_json::from_slice(&value)?;
    let oauth = &file["claudeAiOauth"];
    Ok(ui::ClaudeSynced {
        synced: true,
        holder: Some(false),
        token: Some(ui::SyncedToken {
            access: oauth["accessToken"].as_str().map(str::to_owned),
            expires_ms: oauth["expiresAt"].as_u64(),
        }),
    })
}

/// `claude_push {access, expires_ms}`, the Claude proxy's only: the
/// holder's refreshed token, pushed back sealed under its epoch.
pub fn claude_push(params: &ui::ClaudePush) -> Result<ui::Pushed> {
    ensure!(
        mine(CLAUDE).is_some(),
        "The claude credential is not synced here"
    );
    let epoch = crate::worker::leases::held()
        .into_iter()
        .find(|lease| lease.job == CLAUDE_JOB)
        .map(|lease| lease.epoch)
        .with_context(|| {
            format!(
                "{}: this worker does not hold {CLAUDE_JOB}",
                vendetta_protocol::rpc::coordinator::LEASE_STALE
            )
        })?;
    let value = serde_json::to_vec(
        &json!({"claudeAiOauth": {"accessToken": params.access, "expiresAt": params.expires_ms}}),
    )?;
    let answer = sync(CLAUDE, &value, Some(epoch))?;
    Ok(ui::Pushed {
        version: answer["version"].as_u64(),
    })
}
