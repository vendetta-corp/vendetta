//! Enrollment on the coordinator: single-use invite codes, as the app's
//! pairing has (10 minutes), redeemed by a worker's `join` for an id and a
//! token: the owner's one, and one per host being made. A wrong code ends none:
//! anyone may send one, and none guesses 100 bits. The owner's commands reach a
//! running coordinator through its control socket.

use super::{
    digest, now_ms, random,
    registry::{Record, Registry},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{sync::Mutex, time::Duration};
use vendetta_protocol::rpc::{
    coordinator::{Invitation, Join, Joined, ListWorkersReply},
    hosts::RunKind,
    projects::{AUTO, HOST},
};

pub(crate) const INVITE_TTL: Duration = Duration::from_secs(10 * 60);
/// Unambiguous uppercase letters and digits, for codes typed by hand.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 20;

struct Pending {
    code_sha256: String,
    name: Option<String>,
    /// The worker making the host this code is for.
    made: Option<Made>,
    expires_ms: i64,
}

/// A code just redeemed: the same worker may ask again with it for a
/// while, until it links, since its answer may not have reached it.
struct Redeemed {
    code_sha256: String,
    identity_pub: String,
    worker_id: String,
    name: Option<String>,
    made: Option<Made>,
    until_ms: i64,
}

/// A host another worker makes: which one, and its kind when it is a run.
#[derive(Clone)]
struct Made {
    by: String,
    run: Option<RunKind>,
}

/// Why a code that was redeemed is refused.
pub(super) const USED: &str = "The invite was used already";

/// Whom a code was made for: its name, if any, and who makes its host.
type Invited = (Option<String>, Option<Made>);

/// How long a worker may join again with a code it redeemed.
const REJOIN: Duration = Duration::from_secs(60);

/// A code that is over: whoever tries it is told why.
struct Over {
    code_sha256: String,
    why: &'static str,
    until_ms: i64,
}

/// How long a code that is over is known: a made host's machine may come
/// up, and try its code, hours after it was asked for.
const OVER: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
struct Codes {
    pending: Vec<Pending>,
    redeemed: Vec<Redeemed>,
    over: Vec<Over>,
}

impl Codes {
    /// Ends the pending codes `ended` picks, `why` said to whoever tries one.
    fn end(&mut self, why: &'static str, ended: impl FnMut(&mut Pending) -> bool) {
        let until_ms = now_ms() + OVER.as_millis() as i64;
        let ended = self.pending.extract_if(.., ended);
        self.over.extend(ended.map(|invite| Over {
            code_sha256: invite.code_sha256,
            why,
            until_ms,
        }));
    }

    /// Ends what is late, and forgets what was over long ago.
    fn settle(&mut self) {
        let now = now_ms();
        self.over.retain(|over| over.until_ms > now);
        self.end("The invite expired: make another", |invite| {
            invite.expires_ms <= now
        });
    }
}

/// Each code is found by its digest.
#[derive(Default)]
pub struct Invites(Mutex<Codes>);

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

/// A worker's name names its places (`WORKER`, `WORKER/SANDBOX`) and its pages
/// (`WORKER~PAGE`) to the others: never `host`, each worker's own, `auto`,
/// which is none's, nor with a `/` or `~`, so each names one worker's.
pub(crate) fn valid_worker_name(name: &str) -> bool {
    valid_name(name) && ![HOST, AUTO].contains(&name) && !name.contains(['/', '~'])
}

fn valid_key(key: &str) -> bool {
    base64::engine::general_purpose::STANDARD
        .decode(key)
        .is_ok_and(|bytes| bytes.len() == 32)
}

impl Invites {
    /// A new code of the owner's, replacing their pending one.
    pub fn invite(&self, name: Option<String>) -> Result<Invitation> {
        self.invite_as(name, None)
    }

    /// A code for a host worker `parent` makes, named `name`: the worker
    /// that joins with it is marked `provisioned_by` `parent`, and `run`
    /// when its host is one. It replaces that host's own alone.
    pub(crate) fn invite_for(
        &self,
        name: String,
        parent: &str,
        run: Option<RunKind>,
    ) -> Result<Invitation> {
        ensure!(run.as_ref().is_none_or(RunKind::valid), "Not a run's kind");
        let by = parent.to_owned();
        self.invite_as(Some(name), Some(Made { by, run }))
    }

    fn invite_as(&self, name: Option<String>, made: Option<Made>) -> Result<Invitation> {
        if let Some(name) = &name {
            ensure!(
                valid_worker_name(name),
                "Not a worker name: {name:?} (not host, no / or ~)"
            );
        }
        // 32 symbols divide 256 evenly, so a byte mask is unbiased.
        let code: String = random::<CODE_LEN>()?
            .iter()
            .map(|byte| CODE_ALPHABET[(*byte & 31) as usize] as char)
            .collect();
        let expires_ms = now_ms() + INVITE_TTL.as_millis() as i64;
        let codes = &mut *self.0.lock().unwrap();
        codes.settle();
        codes.end("A newer invite replaced this one", |other| {
            match (&other.made, &made) {
                (None, None) => true,
                (Some(other_made), Some(made)) => other_made.by == made.by && other.name == name,
                _ => false,
            }
        });
        codes.pending.push(Pending {
            code_sha256: digest(&code),
            name,
            made,
            expires_ms,
        });
        Ok(Invitation { code, expires_ms })
    }

    /// Ends the code of host `name` worker `parent` makes, also for the
    /// machine that redeemed it.
    pub(crate) fn cancel(&self, name: &str, parent: &str) {
        let codes = &mut *self.0.lock().unwrap();
        let its = |other: &Option<String>, made: &Option<Made>| {
            other.as_deref() == Some(name) && made.as_ref().is_some_and(|made| made.by == parent)
        };
        codes.redeemed.retain(|code| !its(&code.name, &code.made));
        codes.end("The invite was cancelled", |code| {
            its(&code.name, &code.made)
        });
    }

    /// Takes a pending code: the name it was made for, if any, and the
    /// worker making its host.
    fn redeem(&self, code: &str) -> Result<Invited> {
        let codes = &mut *self.0.lock().unwrap();
        codes.settle();
        let code_sha256 = digest(&normalize(code));
        let mut pending = codes.pending.iter();
        if let Some(invite) = pending.find(|invite| invite.code_sha256 == code_sha256) {
            let taken = (invite.name.clone(), invite.made.clone());
            codes.end(USED, |invite| invite.code_sha256 == code_sha256);
            return Ok(taken);
        }
        let mut over = codes.over.iter();
        if let Some(over) = over.find(|over| over.code_sha256 == code_sha256) {
            bail!(over.why);
        }
        ensure!(
            !codes.pending.is_empty(),
            "No invite is pending: make one with `vendetta coordinator invite`"
        );
        bail!("Invalid invite code")
    }

    /// A worker's `join`: its id and token, once its code checks.
    pub fn join(&self, registry: &Registry, join: Join) -> Result<Joined> {
        let (again, (named, made)) = match self.rejoin(&join) {
            Some((id, invited)) => (Some(id), invited),
            None => (None, self.redeem(&join.code)?),
        };
        let code_sha256 = digest(&normalize(&join.code));
        let identity_pub = join.identity_pub.clone();
        let joined = enroll(
            registry,
            again.as_deref(),
            join,
            named.clone(),
            made.clone(),
        )?;
        let redeemed = &mut self.0.lock().unwrap().redeemed;
        redeemed.retain(|other| other.until_ms > now_ms() && other.code_sha256 != code_sha256);
        redeemed.push(Redeemed {
            code_sha256,
            identity_pub,
            worker_id: joined.worker_id.clone(),
            name: named,
            made,
            until_ms: now_ms() + REJOIN.as_millis() as i64,
        });
        Ok(joined)
    }

    /// The same worker's join again with the code it just redeemed, whose
    /// answer was lost: its id, and its name and maker, as then. Whether it
    /// still may is `Registry::enroll_as`'s to say.
    fn rejoin(&self, join: &Join) -> Option<(String, Invited)> {
        let code_sha256 = digest(&normalize(&join.code));
        let codes = self.0.lock().unwrap();
        let redeemed = codes
            .redeemed
            .iter()
            .find(|redeemed| redeemed.code_sha256 == code_sha256)?;
        (redeemed.until_ms > now_ms() && redeemed.identity_pub == join.identity_pub).then(|| {
            let invited = (redeemed.name.clone(), redeemed.made.clone());
            (redeemed.worker_id.clone(), invited)
        })
    }
}

fn enroll(
    registry: &Registry,
    again: Option<&str>,
    join: Join,
    named: Option<String>,
    made: Option<Made>,
) -> Result<Joined> {
    let (provisioned_by, run) = made.map(|made| (made.by, made.run)).unzip();
    let name = named.unwrap_or(join.name);
    ensure!(
        valid_worker_name(&name),
        "Not a worker name: {name:?} (not host, no / or ~)"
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
    let id = registry.enroll_as(
        again,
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
            provisioned_by,
            run: run.flatten(),
            ..Record::default()
        },
        &token,
    )?;
    Ok(Joined {
        worker_id: id,
        token,
    })
}

/// A client of the running coordinator's control socket.
pub fn client() -> Result<vendetta_protocol_rt::Client> {
    vendetta_protocol_rt::Client::connect(&super::socket_path()?, "coordinator-cli").map_err(
        |error| {
            if !vendetta_protocol_rt::nobody_listens(&error) {
                return error;
            }
            anyhow::anyhow!(if super::config_path().exists() {
                "The coordinator is not running; start it with `vendetta coordinator run`"
            } else {
                "This host runs no coordinator; `vendetta coordinator setup` makes one"
            })
        },
    )
}

pub(crate) fn invite_command(name: Option<String>) -> Result<()> {
    let invitation: Invitation = serde_json::from_value(
        client()?.call("coordinator_invite", serde_json::json!({"name": name}))?,
    )?;
    println!("{}", invitation.code);
    let config = super::Config::load(&super::config_path()).unwrap_or_default();
    eprintln!("{}", join_hint(&config.coordinator, &invitation.code));
    Ok(())
}

/// What to run on the worker: the coordinator's `public_url`, else its
/// `listen` address, which only this host reaches.
fn join_hint(settings: &super::Settings, code: &str) -> String {
    match &settings.public_url {
        Some(url) => {
            format!("On the worker, within 10 minutes: vendetta coordinator join {url} {code}")
        }
        None => format!(
            "On the worker, within 10 minutes: vendetta coordinator join http://{} {code}\n\
             (that address is this host's alone: set [coordinator] public_url to the URL other hosts reach)",
            settings.listen
        ),
    }
}

fn workers() -> Result<(vendetta_protocol_rt::Client, ListWorkersReply)> {
    let client = client()?;
    let reply = serde_json::from_value(client.call("list_workers", serde_json::json!({}))?)?;
    Ok((client, reply))
}

pub(crate) fn library_command(name: &str) -> Result<()> {
    let (client, listed) = workers()?;
    let worker = listed
        .workers
        .iter()
        .find(|worker| worker.name == name || worker.id == name)
        .with_context(|| format!("No worker {name} is enrolled"))?;
    client.call("coordinator_library", serde_json::json!({"id": worker.id}))?;
    println!(
        "The library of {} is the fleet's now. It runs there once any other computer's grant has run out.",
        worker.name
    );
    Ok(())
}

pub(crate) fn remove_command(name: &str) -> Result<()> {
    let (client, listed) = workers()?;
    let worker = listed
        .workers
        .iter()
        .find(|worker| worker.name == name || worker.id == name)
        .with_context(|| format!("No worker {name} is enrolled"))?;
    client.call("coordinator_remove", serde_json::json!({"id": worker.id}))?;
    println!(
        "Removed {} ({}): its token is refused, and its chats go from every app. Its conversations stay on it.",
        worker.name, worker.id
    );
    Ok(())
}

pub(crate) fn workers_command(json: bool) -> Result<()> {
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
            state.as_str().unwrap_or_default().replace('_', " "),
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

    fn join_as(code: &str, name: &str, key: u8) -> Join {
        let key = |salt: u8| base64::engine::general_purpose::STANDARD.encode([key + salt; 32]);
        Join {
            code: code.into(),
            name: name.into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            tags: Vec::new(),
            version: "1".into(),
            revision: None,
            build: "b1".into(),
            identity_pub: key(0),
            seal_pub: key(100),
        }
    }

    /// So `WORKER/SANDBOX` and `WORKER~PAGE` each name one worker's.
    #[test]
    fn a_workers_name_never_holds_what_ends_it_in_the_name_of_its_own() {
        for name in ["mac", "build box", "a-b"] {
            assert!(valid_worker_name(name), "{name}");
        }
        for name in ["host", "auto", "a/b", "a~b", "~", ""] {
            assert!(!valid_worker_name(name), "{name}");
            assert!(Invites::default().invite(Some(name.into())).is_err());
        }
    }

    #[test]
    fn a_host_invited_for_a_worker_is_marked_its_and_contained() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(
            dir.path().join("workers.json"),
            vendetta_protocol::BuildInfo::default(),
            Box::new(|_| {}),
        )
        .unwrap();
        let invites = Invites::default();
        // The parent joins as any worker does.
        let code = invites.invite(None).unwrap().code;
        let parent = invites.join(&registry, join_as(&code, "arch", 1)).unwrap();
        assert!(!registry.provisioned(&parent.worker_id));
        // The host it makes joins with the code made for it, under its name.
        let code = invites
            .invite_for("lab".into(), &parent.worker_id, None)
            .unwrap()
            .code;
        let host = invites.join(&registry, join_as(&code, "other", 2)).unwrap();
        assert!(registry.provisioned(&host.worker_id));
        let made = registry.provisioned_by(&parent.worker_id);
        assert_eq!(made.len(), 1);
        assert_eq!(
            (made[0].id.as_str(), made[0].name.as_str()),
            (host.worker_id.as_str(), "lab")
        );
        assert!(registry.provisioned_by(&host.worker_id).is_empty());
        // Nothing synced is sealed to it, it holds no lease, and makes no hosts.
        let sealed: Vec<String> = registry
            .seal_keys()
            .into_iter()
            .map(|(id, _, _)| id)
            .collect();
        assert_eq!(sealed, std::slice::from_ref(&parent.worker_id));
        let refused = registry
            .refuse_provisioned(&host.worker_id, "holds no lease")
            .unwrap_err()
            .to_string();
        assert!(refused.starts_with("provisioned_host:"), "{refused}");
        registry
            .refuse_provisioned(&parent.worker_id, "holds no lease")
            .unwrap();
    }

    #[test]
    fn the_join_hint_names_the_url_to_use() {
        let mut settings = vendetta_base::settings::coordinator_file::Settings::default();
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
    fn an_invite_is_single_use_and_no_wrong_code_ends_it() {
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
        // Used once: another worker is refused it, while the same one, whose
        // answer may have been lost, joins again as itself until it links.
        let mut other = join(&code);
        other.identity_pub = base64::engine::general_purpose::STANDARD.encode([3; 32]);
        assert!(invites.join(&registry, other).is_err(), "used once");
        invites.0.lock().unwrap().redeemed[0].until_ms = now_ms() - 1;
        assert!(
            invites.join(&registry, join(&code)).is_err(),
            "not past its while"
        );
        invites.0.lock().unwrap().redeemed[0].until_ms = now_ms() + 60_000;
        let again = invites.join(&registry, join(&code)).unwrap();
        assert_eq!(again.worker_id, joined.worker_id);
        assert_ne!(again.token, joined.token);
        assert_eq!(registry.list().len(), 1);
        assert_eq!(registry.list()[0].name, "desk", "named as the first time");
        // Once it linked, never again.
        registry
            .link(&vendetta_protocol::rpc::coordinator::LinkHello {
                worker_id: again.worker_id.clone(),
                token: again.token.clone(),
                protocol: vendetta_protocol::rpc::coordinator::LINK_PROTOCOL,
                version: "1".into(),
                revision: None,
                build: "b".into(),
                app_url: None,
                master_harness: None,
                master_logins: None,
                plugins_state: None,
            })
            .unwrap();
        assert!(invites.join(&registry, join(&code)).is_err(), "linked");
        let code = invites.invite(None).unwrap().code;
        for _ in 0..20 {
            let wrong = invites.join(&registry, join("WRONGWRONGWRONGWRONG"));
            assert_eq!(wrong.unwrap_err().to_string(), "Invalid invite code");
        }
        let after = invites.join(&registry, join(&code)).unwrap();
        assert_eq!(after.worker_id, joined.worker_id, "its key's worker");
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

    /// A run's invite marks its worker, which every rule about runs reads.
    #[test]
    fn a_runs_worker_is_offered_no_git_and_told_to_every_worker_as_a_run() {
        use super::super::{projects::Projects, proxies};
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(
            dir.path().join("workers.json"),
            BuildInfo::default(),
            Box::new(|_| {}),
        )
        .unwrap();
        let invites = Invites::default();
        let kind = RunKind {
            kind: "svc".into(),
            name: "Service run".into(),
            glyph: "S".into(),
            ..RunKind::default()
        };
        let joined = |name: &str, run: Option<RunKind>, key: u8| {
            let code = invites.invite_for(name.into(), "a", run).unwrap().code;
            let joined = invites.join(&registry, join_as(&code, "x", key));
            joined.unwrap().worker_id
        };
        let run = joined("svc-x", Some(kind), 1);
        let vm = joined("lab", None, 2);
        let all = vendetta_protocol::rpc::coordinator::Proxies {
            claude: true,
            git: vec!["git.example.dev".into()],
            away: Vec::new(),
        };
        assert_eq!(proxies::of(&all, &registry, &vm), all);
        let offered = proxies::of(&all, &registry, &run);
        assert!(offered.claude && offered.git.is_empty(), "{offered:?}");

        let projects = Projects::open(dir.path().join("projects.json")).unwrap();
        let sync = serde_json::json!({"records": [], "places": [], "trust": {}});
        let nobody = std::collections::BTreeSet::new();
        let made = registry.all_provisioned();
        let told = |id: &str| {
            let sync = sync.clone();
            let told = projects.serve(&registry.list(), &nobody, id, &made, "projects_sync", sync);
            told.unwrap().0
        };
        assert_eq!(told(&vm)["runs"], serde_json::json!(["svc-x"]));
        // Which workers run no project's file: every made one, each told itself alone.
        assert_eq!(told("a")["made"], serde_json::json!(["svc-x", "lab"]));
        assert_eq!(told(&vm)["made"], serde_json::json!(["lab"]));
        assert_eq!(told(&run)["made"], serde_json::json!(["svc-x"]));
    }

    /// A machine that is late, or whose code was used, may try for long.
    #[test]
    fn a_code_that_is_over_says_why_and_ends_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(
            dir.path().join("workers.json"),
            BuildInfo::default(),
            Box::new(|_| {}),
        )
        .unwrap();
        let invites = Invites::default();
        let refused = |code: &str| {
            let tries = (0..2).map(|_| {
                let refused = invites.join(&registry, join_as(code, "x", 9));
                refused.unwrap_err().to_string()
            });
            let said: std::collections::BTreeSet<String> = tries.collect();
            assert_eq!(said.len(), 1, "{said:?}");
            said.into_iter().next().unwrap()
        };
        let made = |name: &str| invites.invite_for(name.into(), "a", None).unwrap().code;
        let late = made("late");
        invites.0.lock().unwrap().pending[0].expires_ms = now_ms() - 1;
        let used = made("used");
        invites.join(&registry, join_as(&used, "x", 1)).unwrap();
        invites.0.lock().unwrap().redeemed[0].until_ms = now_ms() - 1;
        let other = made("other");
        invites.join(&registry, join_as(&other, "y", 2)).unwrap();
        let waits = made("waits");
        assert!(refused(&late).contains("expired"));
        assert!(refused(&used).contains("used"));
        // One cancelled is over for the machine that used it, too.
        let (one, two) = (made("one"), made("two"));
        invites.join(&registry, join_as(&one, "x", 4)).unwrap();
        for (name, by) in [("one", "a"), ("two", "a"), ("waits", "b")] {
            invites.cancel(name, by);
        }
        let again = invites.join(&registry, join_as(&one, "x", 4));
        assert!(again.unwrap_err().to_string().contains("used"));
        assert!(refused(&two).contains("cancelled"));
        invites.join(&registry, join_as(&waits, "x", 3)).unwrap();
    }

    #[test]
    fn hosts_made_at_once_each_join_with_their_own_code() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(
            dir.path().join("workers.json"),
            BuildInfo::default(),
            Box::new(|_| {}),
        )
        .unwrap();
        let invites = Invites::default();
        let made = |name: &str, by: &str| {
            let run = Some(RunKind {
                kind: "svc".into(),
                name: "Service run".into(),
                glyph: "S".into(),
                ..RunKind::default()
            });
            invites.invite_for(name.into(), by, run).unwrap().code
        };
        let one = made("svc-one", "a");
        let two = made("svc-two", "b");
        // The owner's own replaces the owner's own alone.
        let old = invites.invite(None).unwrap().code;
        let own = invites.invite(Some("desk".into())).unwrap().code;
        // One asked again for the same host, too.
        let lost = made("svc-three", "a");
        let three = made("svc-three", "a");
        for (code, name, key) in [
            (&one, "svc-one", 1),
            (&two, "svc-two", 2),
            (&own, "desk", 3),
            (&three, "svc-three", 4),
        ] {
            let joined = invites.join(&registry, join_as(code, "x", key)).unwrap();
            let listed = registry.list();
            let worker = listed.iter().find(|w| w.id == joined.worker_id).unwrap();
            assert_eq!(
                (worker.name.as_str(), worker.run.is_some()),
                (name, name != "desk")
            );
        }
        // Each one's answer may be lost, whichever joined since.
        let again = invites.join(&registry, join_as(&one, "x", 1)).unwrap();
        assert_eq!(registry.list().len(), 4, "{}", again.worker_id);
        for replaced in [old, lost] {
            assert!(invites.join(&registry, join_as(&replaced, "x", 9)).is_err());
        }

        // One late or used says so, and no wrong one ends another.
        let late = made("svc-late", "a");
        invites.0.lock().unwrap().pending[0].expires_ms = now_ms() - 1;
        let waits = made("svc-waits", "a");
        let expired = invites.join(&registry, join_as(&late, "x", 9));
        assert!(expired.unwrap_err().to_string().contains("expired"));
        for _ in 0..20 {
            assert!(invites.join(&registry, join_as("WRONG", "x", 9)).is_err());
            assert!(invites.join(&registry, join_as(&two, "x", 9)).is_err());
        }
        invites.join(&registry, join_as(&waits, "x", 5)).unwrap();
        let after = made("svc-after", "a");
        invites.join(&registry, join_as(&after, "x", 6)).unwrap();
    }
}
