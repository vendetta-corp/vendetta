//! A worker's synced credentials (docs/coordinator.md, "Synced credentials";
//! docs/dev/coordinator-credentials.md, "Sealed credentials"). A credential stays on its
//! worker unless the owner syncs it: then it goes to the coordinator sealed
//! (`vendetta_secrets::sealed`), and every worker it is sealed to keeps the
//! latest sealed copy in `coordinator/credentials/`, opened with its own
//! `seal.key` only when a value is asked for. A worker that joins later gets
//! a credential's key only once the owner approves it on a worker that holds
//! it, which re-wraps the key. Under a `refresh:NAME` lease, only its holder
//! pushes, with its epoch.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Mutex, time::Duration};
use vendetta_coordinator::coordinator::credentials::lease_of;
use vendetta_people::credentials::{me, mine, records, value};
use vendetta_protocol::Event;
use vendetta_protocol::rpc::people as wire;
use vendetta_protocol::rpc::ui;
use vendetta_secrets::sealed::{Sealed, public_key, valid_name};

const CALL_TIME: Duration = Duration::from_secs(20);

fn keep(sealed: &Sealed) -> Result<()> {
    records().put(sealed)
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

vendetta_instance::instance_local! {
    /// Every synced credential there is, as the coordinator last said.
    static KNOWN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
}

/// Whether the coordinator has a credential `name`, held here or not.
pub fn known(name: &str) -> bool {
    KNOWN.lock().unwrap().contains(name)
}

/// Which lease epoch a push carries.
#[derive(Clone, Copy)]
pub enum Under {
    /// The one this worker holds the lease at, if it holds it.
    Held,
    Epoch(u64),
    /// None, whatever is held: the coordinator takes it only while no record
    /// says otherwise.
    Nothing,
}

/// Forgets what [`known`] knows: this worker is of that coordinator no more.
pub fn forget_known() {
    KNOWN.lock().unwrap().clear();
}

/// Drops a copy of `sealed`'s credential kept here when the record is not
/// sealed to `me`: whether there was one.
fn unsealed(sealed: &Sealed, me: &str) -> Result<bool> {
    let kept = !sealed.keys.contains_key(me) && records().get(&sealed.name)?.is_some();
    if kept {
        records().remove(&sealed.name)?;
    }
    Ok(kept)
}

/// The coordinator's value of `name`, kept and opened here; `None` when it has
/// none.
pub fn arrive(name: &str) -> Result<Option<Vec<u8>>> {
    let Some(sealed) = current(name)? else {
        return Ok(None);
    };
    ensure!(
        sealed.name == name,
        "The coordinator answered another credential"
    );
    let me = me()?;
    if unsealed(&sealed, &me)? {
        changed();
    }
    let value = sealed.open(&me, &vendetta_people::identity::seal_secret()?)?;
    keep(&sealed)?;
    changed();
    Ok(Some(value))
}

/// Drops the copy of `name` kept here.
pub fn discard(name: &str) -> Result<()> {
    records().remove(name)?;
    changed();
    Ok(())
}

vendetta_instance::instance_local! {
    static PUBLISH: Mutex<Option<Publish>> = Mutex::new(None);
}

/// How the worker tells its clients a synced credential changed.
pub fn install(publish: Publish) {
    *PUBLISH.lock().unwrap() = Some(publish);
}

fn changed() {
    crate::worker::plugin_keys::changed();
    if let Some(publish) = PUBLISH.lock().unwrap().as_ref() {
        publish(&Event::Secrets {
            changed: Vec::new(),
        });
    }
}

fn link() -> Result<std::sync::Arc<vendetta_base::link::Link>> {
    vendetta_base::link::link().context("coordinator_unreachable: the coordinator's link is down")
}

fn ask(method: &str, params: Value) -> Result<Value> {
    link()?.lease()?.call(method, params, CALL_TIME)
}

/// The coordinator said each credential's version: fetch those newer than
/// the copy kept here sealed to this worker's id, or with none.
pub fn told(versions: Vec<(String, u64)>) {
    let names: BTreeSet<String> = versions.iter().map(|(name, _)| name.clone()).collect();
    let news = {
        let mut known = KNOWN.lock().unwrap();
        let news = *known != names;
        *known = names;
        news
    };
    if news {
        crate::worker::plugin_keys::changed();
    }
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
    let _ = vendetta_instance::Builder::new()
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
        return unsealed(&sealed, &me);
    }
    if mine(name).is_some_and(|kept| kept.version >= sealed.version) {
        return Ok(false);
    }
    // Kept only once it opens: a record this worker cannot read is no update.
    sealed.open(&me, &vendetta_people::identity::seal_secret()?)?;
    keep(&sealed)?;
    Ok(true)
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

/// The public sealing key of `worker`: none for one the owner did not enroll.
pub fn sealing_key(worker: &str) -> Result<Option<[u8; 32]>> {
    let mut recipients = recipients()?.into_iter();
    let found = recipients.find(|(id, ..)| id == worker);
    Ok(found.map(|(_, _, public)| public))
}

/// Whether the coordinator has a record of `name` now.
pub fn recorded(name: &str) -> Result<bool> {
    Ok(current(name)?.is_some())
}

/// The coordinator's record of `name`, if any.
fn current(name: &str) -> Result<Option<Sealed>> {
    match ask("credential_get", json!({"name": name})) {
        Ok(value) => Ok(Some(serde_json::from_value(value)?)),
        Err(error) if format!("{error:#}").contains("No credential") => Ok(None),
        Err(error) => Err(error),
    }
}

/// Pushes `sealed`, `under` an epoch of its [`lease_of`].
fn push(sealed: &Sealed, under: Under) -> Result<wire::CredentialPushed> {
    let job = lease_of(&sealed.name);
    let epoch = match under {
        Under::Held => crate::worker::leases::held()
            .into_iter()
            .find(|lease| lease.job == job)
            .map(|lease| lease.epoch),
        Under::Epoch(epoch) => Some(epoch),
        Under::Nothing => None,
    };
    let mut params = json!({"credential": sealed});
    if let Some(epoch) = epoch {
        params["lease"] = json!({"job": job, "epoch": epoch});
    }
    let answer = serde_json::from_value(ask("credential_put", params)?)?;
    keep(sealed)?;
    changed();
    Ok(answer)
}

/// `credential_sync`: a value synced, new or changed. A new credential is
/// sealed to every enrolled worker; a changed one, under a fresh key, to the
/// workers that hold it now, so a removed worker gets no later version.
pub fn sync(name: &str, value: &[u8], under: Under) -> Result<wire::CredentialPushed> {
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
    push(&Sealed::new(name, version, value, &chosen)?, under)
}

/// `credential_approve`: the owner gives worker `worker` (its name or id)
/// the key of `name`, which this worker holds.
pub fn approve(name: &str, worker: &str) -> Result<wire::CredentialPushed> {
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
        &vendetta_people::identity::seal_secret()?,
        (&id, &public),
    )?;
    push(&next, Under::Held)
}

/// `credential_list`: each synced credential, who holds it, and who waits
/// for approval; `here` when this worker keeps its current version, sealed
/// to its id now. Until then this worker is not among its holders, whatever
/// the coordinator's record is sealed to.
pub fn list() -> Result<wire::Credentials> {
    let mut answer: wire::Credentials = serde_json::from_value(ask("credential_list", json!({}))?)?;
    let me = me()?;
    for entry in &mut answer.credentials {
        entry.here = mine(&entry.name).is_some_and(|sealed| sealed.version >= entry.version);
        if !entry.here {
            entry.holders.retain(|holder| *holder != me);
        }
    }
    Ok(answer)
}

/// `credential_forget`: `name` is synced no more; each worker keeps what it had.
pub fn forget(name: &str) -> Result<wire::CredentialForgotten> {
    ensure!(valid_name(name), "Not a credential name: {name:?}");
    Ok(serde_json::from_value(ask(
        "credential_forget",
        json!({"name": name}),
    )?)?)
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
    let answer = sync(CLAUDE, &value, Under::Epoch(epoch))?;
    Ok(ui::Pushed {
        version: Some(answer.version),
    })
}
