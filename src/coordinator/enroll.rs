//! Enrollment on the coordinator: single-use invite codes, as the app's
//! pairing has (10 minutes, 5 tries, one pending), redeemed by a worker's
//! `join` for an id and a token. The owner's commands reach a running
//! coordinator through its control socket.

use super::{
    digest, now_ms, random,
    registry::{Record, Registry},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{sync::Mutex, time::Duration};
use vendetta_protocol::rpc::coordinator::{Invitation, Join, Joined, ListWorkersReply};

pub const INVITE_TTL: Duration = Duration::from_secs(10 * 60);
const INVITE_ATTEMPTS: u32 = 5;
/// Unambiguous uppercase letters and digits, for codes typed by hand.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 20;

struct Pending {
    code_sha256: String,
    name: Option<String>,
    expires_ms: i64,
    failures: u32,
}

#[derive(Default)]
pub struct Invites(Mutex<Option<Pending>>);

/// A code compared after dropping spacing and dashes, in any case.
fn normalize(code: &str) -> String {
    code.chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-')
        .map(|ch| ch.to_ascii_uppercase())
        .collect()
}

pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 64
        && name.trim() == name
        && !name.chars().any(char::is_control)
}

/// A worker's name names its places to the others (`WORKER`,
/// `WORKER/MACHINE`): never `host`, each worker's own, nor with a `/`.
pub fn valid_worker_name(name: &str) -> bool {
    valid_name(name) && name != vendetta_protocol::rpc::projects::HOST && !name.contains('/')
}

fn valid_key(key: &str) -> bool {
    base64::engine::general_purpose::STANDARD
        .decode(key)
        .is_ok_and(|bytes| bytes.len() == 32)
}

impl Invites {
    /// A new code, replacing any pending one.
    pub fn invite(&self, name: Option<String>) -> Result<Invitation> {
        if let Some(name) = &name {
            ensure!(
                valid_worker_name(name),
                "Not a worker name: {name:?} (not host, no /)"
            );
        }
        // 32 symbols divide 256 evenly, so a byte mask is unbiased.
        let code: String = random::<CODE_LEN>()?
            .iter()
            .map(|byte| CODE_ALPHABET[(*byte & 31) as usize] as char)
            .collect();
        let expires_ms = now_ms() + INVITE_TTL.as_millis() as i64;
        *self.0.lock().unwrap() = Some(Pending {
            code_sha256: digest(&code),
            name,
            expires_ms,
            failures: 0,
        });
        Ok(Invitation { code, expires_ms })
    }

    /// Takes the pending code: the name it was made for, if any. A wrong
    /// code counts against it; the fifth discards it.
    fn redeem(&self, code: &str) -> Result<Option<String>> {
        let mut pending = self.0.lock().unwrap();
        let Some(invite) = pending.as_mut() else {
            bail!("No invite is pending: make one with `vendetta coordinator invite`");
        };
        if invite.expires_ms <= now_ms() {
            *pending = None;
            bail!("The invite expired: make another");
        }
        let code = normalize(code);
        if code.len() != CODE_LEN || digest(&code) != invite.code_sha256 {
            invite.failures += 1;
            if invite.failures >= INVITE_ATTEMPTS {
                *pending = None;
            }
            bail!("Invalid invite code");
        }
        Ok(pending.take().and_then(|invite| invite.name))
    }

    /// A worker's `join`: its id and token, once its code checks.
    pub fn join(&self, registry: &Registry, join: Join) -> Result<Joined> {
        let name = self.redeem(&join.code)?.unwrap_or(join.name);
        ensure!(
            valid_worker_name(&name),
            "Not a worker name: {name:?} (not host, no /)"
        );
        ensure!(
            valid_key(&join.identity_pub) && valid_key(&join.seal_pub),
            "A worker's keys are 32 bytes, base64"
        );
        ensure!(
            join.tags.len() <= 16 && join.tags.iter().all(|tag| valid_name(tag)),
            "Tags are at most 16 short names"
        );
        // A new id, unless the coordinator knows this worker (`Registry::enroll`).
        let id: String = random::<8>()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let token = URL_SAFE_NO_PAD.encode(random::<32>()?);
        let id = registry.enroll(
            Record {
                id: id.clone(),
                name,
                os: join.os,
                arch: join.arch,
                tags: join.tags,
                identity_pub: join.identity_pub,
                seal_pub: join.seal_pub,
                version: join.version,
                revision: join.revision,
                build: join.build,
                ..Record::default()
            },
            &token,
        )?;
        Ok(Joined {
            worker_id: id,
            token,
        })
    }
}

/// A client of the running coordinator's control socket.
pub(super) fn client() -> Result<vendetta_protocol::Client> {
    let socket = super::socket_path()?;
    vendetta_protocol::Client::connect(&socket, "coordinator-cli").with_context(|| {
        format!(
            "No coordinator runs here ({}): start it with `vendetta coordinator run`",
            socket.display()
        )
    })
}

pub fn invite_command(name: Option<String>) -> Result<()> {
    let invitation: Invitation = serde_json::from_value(
        client()?.call("coordinator_invite", serde_json::json!({"name": name}))?,
    )?;
    println!("{}", invitation.code);
    let config = super::Config::load(&super::config_path()).unwrap_or_default();
    eprintln!("{}", join_hint(&config.coordinator, &invitation.code));
    Ok(())
}

/// What to run on the worker: the coordinator's `public_url`, else its
/// `listen` address, which only this computer reaches.
fn join_hint(settings: &super::Settings, code: &str) -> String {
    match &settings.public_url {
        Some(url) => {
            format!("On the worker, within 10 minutes: vendetta coordinator join {url} {code}")
        }
        None => format!(
            "On the worker, within 10 minutes: vendetta coordinator join http://{} {code}\n\
             (that address is this computer's alone: set [coordinator] public_url to the URL other computers reach)",
            settings.listen
        ),
    }
}

fn workers() -> Result<(vendetta_protocol::Client, ListWorkersReply)> {
    let client = client()?;
    let reply = serde_json::from_value(client.call("list_workers", serde_json::json!({}))?)?;
    Ok((client, reply))
}

pub fn remove_command(name: &str) -> Result<()> {
    let (client, listed) = workers()?;
    let worker = listed
        .workers
        .iter()
        .find(|worker| worker.name == name || worker.id == name)
        .with_context(|| format!("No worker {name} is enrolled"))?;
    client.call("coordinator_remove", serde_json::json!({"id": worker.id}))?;
    println!(
        "Removed {} ({}): its token is refused.",
        worker.name, worker.id
    );
    Ok(())
}

pub fn workers_command(json: bool) -> Result<()> {
    let (_, listed) = workers()?;
    if json {
        println!("{}", serde_json::to_string_pretty(&listed)?);
        return Ok(());
    }
    if listed.workers.is_empty() {
        println!("No workers enrolled: invite one with `vendetta coordinator invite`.");
    }
    for worker in &listed.workers {
        let state = serde_json::to_value(worker.state)?;
        println!(
            "{}  {}  {}  {} {}{}",
            worker.name,
            worker.id,
            state.as_str().unwrap_or_default(),
            worker.build.version,
            worker.build.build.get(..12).unwrap_or(&worker.build.build),
            if worker.outdated { "  outdated" } else { "" }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_join_hint_names_the_url_to_use() {
        let mut settings = crate::coordinator::Settings::default();
        let local = join_hint(&settings, "CODE");
        assert!(
            local.contains("join http://127.0.0.1:8760 CODE") && local.contains("public_url"),
            "{local}"
        );
        settings.public_url = Some("https://c.example.ts.net".into());
        let public = join_hint(&settings, "CODE");
        assert!(
            public.ends_with("join https://c.example.ts.net CODE"),
            "{public}"
        );
    }
    use vendetta_protocol::BuildInfo;

    fn join(code: &str) -> Join {
        Join {
            code: code.into(),
            name: "arch".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            tags: vec![],
            version: "1".into(),
            revision: None,
            build: "b".into(),
            identity_pub: base64::engine::general_purpose::STANDARD.encode([1; 32]),
            seal_pub: base64::engine::general_purpose::STANDARD.encode([2; 32]),
        }
    }

    #[test]
    fn an_invite_is_single_use_and_five_wrong_codes_end_it() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(
            dir.path().join("workers.json"),
            BuildInfo::default(),
            Box::new(|_| {}),
        )
        .unwrap();
        let invites = Invites::default();
        assert!(invites.join(&registry, join("X")).is_err(), "none pending");
        let code = invites.invite(Some("desk".into())).unwrap().code;
        let spaced = format!("{} {}", &code[..10], code[10..].to_lowercase());
        let joined = invites.join(&registry, join(&spaced)).unwrap();
        assert!(vendetta_protocol::rpc::coordinator::valid_worker_id(
            &joined.worker_id
        ));
        assert_eq!(registry.list()[0].name, "desk", "the invite's name wins");
        assert!(invites.join(&registry, join(&code)).is_err(), "used once");
        let code = invites.invite(None).unwrap().code;
        for _ in 0..INVITE_ATTEMPTS {
            assert!(
                invites
                    .join(&registry, join("WRONGWRONGWRONGWRONG"))
                    .is_err()
            );
        }
        assert!(invites.join(&registry, join(&code)).is_err(), "discarded");
        // Bad keys refuse the join and spend the code.
        let code = invites.invite(None).unwrap().code;
        let mut bad = join(&code);
        bad.seal_pub = "x".into();
        assert!(invites.join(&registry, bad).is_err());
        assert_eq!(registry.list().len(), 1);
        // A worker's name names its places: never host, never with a /.
        for name in ["host", "a/b"] {
            assert!(invites.invite(Some(name.into())).is_err(), "{name}");
            let code = invites.invite(None).unwrap().code;
            let mut named = join(&code);
            named.name = name.into();
            assert!(invites.join(&registry, named).is_err(), "{name}");
        }
        assert_eq!(registry.list().len(), 1);
    }
}
