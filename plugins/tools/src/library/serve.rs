//! The library's two sockets in the plugin's folder.
//!
//! `provide.sock` is the computers' tools plugins': they reach it through the
//! coordinator, which writes `{"from": WORKER}` first. It serves the manifest
//! and the servers' states (a line on every change), a skill's files by hash, a live
//! skill's new files from the worker that holds the folder, and the gateway's
//! relays (`gateway::relay`). Anything else is refused. Only this plugin and
//! its supervisor connect to it: no other process of the account does.
//!
//! `library.sock` is the owner's: only the process that supervises this
//! plugin connects (the worker, or the coordinator joining a worker's pipe
//! to it), after the owner's decision there. It lists, reads, keeps and
//! removes entries.
use super::{PutSkill, ServerState, Service};
use crate::listen::{Handler, Limits, Listener, Slots, Spot, listen, quiet_error, stop_listener};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_library::wire::{read_frame, write_frame};
use vendetta_protocol::rpc::library::McpState;

/// Both sockets' connections at once: a manifest stream per worker, and
/// short requests.
const LIMITS: Limits = Limits {
    per_target: 64,
    per_person: 64,
    in_all: 128,
};
/// How long a request's first lines may take.
const FIRST: Duration = Duration::from_secs(10);
/// A manifest stream says it is alive this often.
const KEEPALIVE: Duration = Duration::from_secs(20);
/// How often a manifest stream looks at the gateway's servers.
const LOOK: Duration = Duration::from_secs(2);

pub const PROVIDE: &str = "provide.sock";
pub const LIBRARY: &str = "library.sock";

pub struct Served {
    provide: Option<Listener>,
    library: Listener,
}

/// Whether a connection's peer process may use `library.sock`.
pub type Admit = Arc<dyn Fn(i32) -> bool + Send + Sync>;

fn own_pid() -> i32 {
    std::process::id() as i32
}

fn supervisor_pid() -> i32 {
    // SAFETY: getppid has no failure mode.
    unsafe { libc::getppid() }
}

/// This plugin's supervisor, as the kernel names it.
pub fn supervisor() -> Admit {
    // SAFETY: getppid has no failure mode.
    let parent = unsafe { libc::getppid() };
    Arc::new(move |pid| pid == parent)
}

/// `provide.sock`'s slots and `library.sock`'s, apart: busy relays never
/// starve the owner's calls.
fn slots() -> (Arc<Slots>, Arc<Slots>) {
    (Slots::new(LIMITS), Slots::new(LIMITS))
}

pub fn start(
    service: &Arc<Service>,
    gateway: &Arc<crate::gateway::Gateway>,
    dir: &Path,
    provide: bool,
    admit: Admit,
) -> Result<Served> {
    let spot = Spot {
        id: "library".into(),
        dir: dir.to_path_buf(),
        inside: dir.to_path_buf(),
        // SAFETY: getuid has no failure mode.
        uid: unsafe { libc::getuid() },
        owner: String::new(),
        handed: false,
    };
    let (slots, owners) = slots();
    let provided = provide
        .then(|| {
            let (service, gateway) = (service.clone(), gateway.clone());
            let handler: Handler = Arc::new(move |stream| {
                // Only this plugin (a worker with no coordinator) or its
                // supervisor, which joins a worker's pipe to it, reach it: a
                // process of the account, such as an agent, never does.
                let allowed = crate::listen::peer_uid(&stream)
                    .is_some_and(|(_, pid)| pid == own_pid() || pid == supervisor_pid());
                if !allowed {
                    return;
                }
                if let Err(error) = provided(&service, &gateway, stream) {
                    quiet_error("library", &error);
                }
            });
            listen(&spot, PROVIDE, &slots, None, handler)
        })
        .transpose()?;
    let handler: Handler = {
        let (service, gateway) = (service.clone(), gateway.clone());
        Arc::new(move |stream| {
            let allowed = crate::listen::peer_uid(&stream).is_some_and(|(_, pid)| admit(pid));
            if !allowed {
                return;
            }
            if let Err(error) = owned(&service, &gateway, stream) {
                quiet_error("library owner", &error);
            }
        })
    };
    let library = listen(&spot, LIBRARY, &owners, None, handler)?;
    Ok(Served {
        provide: provided,
        library,
    })
}

impl Served {
    pub fn stop(self) {
        if let Some(listener) = self.provide {
            stop_listener(listener);
        }
        stop_listener(self.library);
    }
}

/// The coordinator's line, then the request.
fn open(
    stream: &UnixStream,
) -> Result<(
    BufReader<UnixStream>,
    String,
    Value,
    Vec<vendetta_library::File>,
)> {
    // The first two frames whole within FIRST, however slowly they trickle.
    let end = stream.try_clone()?;
    let cut = vendetta_protocol_rt::bounded::CutOff::after(FIRST, move || {
        let _ = end.shutdown(std::net::Shutdown::Both);
    })?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let read = (|| -> Result<_> {
        let (header, _) = read_frame(&mut reader)?;
        let from = header["from"]
            .as_str()
            .filter(|from| !from.is_empty() && from.len() <= 64)
            .context("The first line names the worker")?
            .to_owned();
        let (request, files) = read_frame(&mut reader)?;
        Ok((from, request, files))
    })();
    ensure!(!cut.done(), "The first lines took too long");
    let (from, request, files) = read?;
    Ok((reader, from, request, files))
}

fn reply(stream: &mut UnixStream, header: &Value, files: &[vendetta_library::File]) -> Result<()> {
    // A reader that stopped reading ends this reply, not the thread forever.
    stream.set_write_timeout(Some(KEEPALIVE * 2))?;
    write_frame(stream, header, files)
}

fn provided(
    service: &Arc<Service>,
    gateway: &Arc<crate::gateway::Gateway>,
    mut stream: UnixStream,
) -> Result<()> {
    let (reader, from, request, files) = open(&stream)?;
    if request["relay"].is_object() {
        let relay = request["relay"].clone();
        return crate::gateway::relay::serve(gateway, &from, &relay, stream, reader);
    }
    if request["manifest"] == true {
        stream.set_read_timeout(None)?;
        return manifests(service, gateway, &mut stream);
    }
    let outcome = (|| -> Result<(Value, Vec<vendetta_library::File>)> {
        if let Some(hash) = request["skill"].as_str() {
            let files = service
                .files(hash)
                .map_err(|_| anyhow::anyhow!("unknown"))?;
            return Ok((json!({"hash": hash}), files));
        }
        if request["op"] == "put_live" {
            let name = request["name"]
                .as_str()
                .context("put_live names the skill")?;
            service.put_live(&from, name, &files)?;
            return Ok((json!({"ok": true}), Vec::new()));
        }
        bail!("not served here")
    })();
    match outcome {
        Ok((header, files)) => reply(&mut stream, &header, &files),
        Err(error) => reply(&mut stream, &json!({"error": format!("{error:#}")}), &[]),
    }
}

/// Each server's trouble, in the words the owner reads, and its tools.
fn server_states(gateway: &crate::gateway::Gateway) -> BTreeMap<String, ServerState> {
    use crate::gateway::http::Outcome;
    let listed = gateway.listed();
    gateway
        .server_names()
        .into_iter()
        .map(|name| {
            let reason = gateway.trouble(&name).map(|why| match why {
                Outcome::SignIn => format!("Needs sign-in: `vendetta mcp login {name}`"),
                Outcome::Refused => format!(
                    "Refused its token: `vendetta mcp login {name}`, or check the secret its header names or the key in its URL"
                ),
                Outcome::Confirm => {
                    "Its secrets wait for you: `vendetta secret confirm`".to_owned()
                }
                _ => "Couldn't be reached; the library plugin's log says why".to_owned(),
            });
            let tools = listed.get(&name).map(|tools| {
                tools
                    .iter()
                    .take(crate::gateway::upstream::MAX_TOOLS)
                    .map(|(tool, _)| tool.clone())
                    .collect()
            });
            (name, ServerState { reason, tools })
        })
        .collect()
}

/// A line per change of the manifest or of the servers' states, a keepalive
/// between.
fn manifests(
    service: &Arc<Service>,
    gateway: &crate::gateway::Gateway,
    stream: &mut UnixStream,
) -> Result<()> {
    // A reader that stopped reading ends this connection, nothing else.
    stream.set_write_timeout(Some(KEEPALIVE * 2))?;
    let mut seen = u64::MAX;
    let mut told = BTreeMap::new();
    let mut said = Instant::now();
    loop {
        let tick = service.tick();
        if tick != seen {
            seen = tick;
            let manifest = service.manifest();
            let mut line = json!({"manifest": manifest}).to_string();
            line.push('\n');
            stream.write_all(line.as_bytes())?;
            said = Instant::now();
        }
        let states = server_states(gateway);
        if states != told {
            let mut line = json!({"servers": states}).to_string();
            line.push('\n');
            stream.write_all(line.as_bytes())?;
            told = states;
            said = Instant::now();
        }
        if said.elapsed() >= KEEPALIVE {
            stream.write_all(b"{\"keepalive\":true}\n")?;
            said = Instant::now();
        }
        service.wait_change(seen, LOOK);
    }
}

fn owned(
    service: &Arc<Service>,
    gateway: &Arc<crate::gateway::Gateway>,
    mut stream: UnixStream,
) -> Result<()> {
    let (_, from, request, files) = open(&stream)?;
    let outcome = (|| -> Result<(Value, Vec<vendetta_library::File>)> {
        match request["op"].as_str().unwrap_or_default() {
            "list" => {
                let library = service.view();
                let states: BTreeMap<&str, McpState> = library
                    .mcp
                    .iter()
                    .map(|entry| (entry.name.as_str(), gateway.state(entry)))
                    .collect();
                Ok((json!({"library": library, "states": states}), Vec::new()))
            }
            "get" => {
                let name = request["name"].as_str().context("get names the skill")?;
                let entry = service
                    .view()
                    .skills
                    .into_iter()
                    .find(|skill| skill.name == name)
                    .with_context(|| format!("No skill {name}"))?;
                let files = service.files(&entry.hash)?;
                Ok((json!({"entry": entry}), files))
            }
            "put_skill" => {
                let put: PutSkill = serde_json::from_value(request["request"].clone())
                    .context("put_skill takes a request")?;
                ensure!(!files.is_empty(), "put_skill has no files");
                let entry = service.put_skill(&from, &put, &files)?;
                Ok((json!({"entry": entry}), Vec::new()))
            }
            "remove_skill" => {
                let name = request["name"]
                    .as_str()
                    .context("remove_skill names the skill")?;
                service.remove_skill(name)?;
                Ok((json!({"ok": true}), Vec::new()))
            }
            "add_mcp" => {
                let add: vendetta_protocol::rpc::library::McpAdd =
                    serde_json::from_value(request["request"].clone())
                        .context("add_mcp takes a request")?;
                let entry = vendetta_library::mcp::from_add(&add)?;
                let added = service.add_mcp(entry)?;
                if let Err(error) = gateway.vault.declare(&super::references(&service.view())) {
                    eprintln!("vendetta-library: declaring the servers' references: {error}");
                }
                Ok((json!({"entry": added}), Vec::new()))
            }
            "set_skip" => {
                let names = |key: &str| -> Vec<String> {
                    request[key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|name| name.as_str().map(str::to_owned))
                        .collect()
                };
                let skip = service.set_skip(&names("add"), &names("remove"))?;
                Ok((json!({"skip": skip}), Vec::new()))
            }
            "remove_mcp" => {
                let name = request["name"]
                    .as_str()
                    .context("remove_mcp names the server")?;
                service.remove_mcp(name)?;
                gateway.forget(name);
                if let Err(error) = gateway.vault.declare(&super::references(&service.view())) {
                    eprintln!("vendetta-library: declaring the servers' references: {error}");
                }
                Ok((json!({"ok": true}), Vec::new()))
            }
            "login_begin" => {
                let name = request["name"]
                    .as_str()
                    .context("login_begin names the server")?;
                let redirect = request["redirect"]
                    .as_str()
                    .context("login_begin names the redirect")?;
                ensure!(
                    loopback_redirect(redirect),
                    "A sign-in returns to a loopback address"
                );
                let entry = service
                    .view()
                    .mcp
                    .into_iter()
                    .find(|server| server.name == name)
                    .with_context(|| format!("No server {name}"))?;
                let given = match &entry.client {
                    Some(client) => Some(crate::gateway::oauth::Client {
                        id: client.id.clone(),
                        secret: match &client.secret {
                            Some(reference) => {
                                Some(gateway.vault.resolve(reference).map_err(|error| {
                                    anyhow::anyhow!("The client secret: {error}")
                                })?)
                            }
                            None => None,
                        },
                    }),
                    None => None,
                };
                let (url, pending) =
                    crate::gateway::oauth::begin(name, &entry.url, redirect, given)?;
                let session = pending.state.clone();
                let mut logins = gateway.logins.lock().unwrap();
                logins.retain(|_, kept| !kept.expired());
                logins.insert(session.clone(), pending);
                Ok((json!({"session": session, "url": url}), Vec::new()))
            }
            "login_finish" => {
                let session = request["session"]
                    .as_str()
                    .context("login_finish names the session")?;
                let pending = gateway
                    .logins
                    .lock()
                    .unwrap()
                    .remove(session)
                    .context("No such sign-in: begin again")?;
                let name = pending.name.clone();
                pending.finish(
                    request["code"].as_str().unwrap_or_default(),
                    request["state"].as_str().unwrap_or_default(),
                    &gateway.tokens,
                )?;
                gateway.forget(&name);
                Ok((
                    json!({"entry": service.set_oauth(&name, true)?}),
                    Vec::new(),
                ))
            }
            other => bail!("{other}: not a library operation"),
        }
    })();
    match outcome {
        Ok((header, files)) => reply(&mut stream, &header, &files),
        Err(error) => reply(&mut stream, &json!({"error": format!("{error:#}")}), &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Put;
    use vendetta_library::{File, files, wire};

    fn gateway(dir: &Path) -> Arc<crate::gateway::Gateway> {
        let vault = Arc::new(crate::gateway::vault::fake::Fake::default());
        let tokens = Arc::new(crate::gateway::oauth::Tokens::new(
            vault.clone(),
            "local://Library",
        ));
        crate::gateway::Gateway::new(vault, tokens, dir)
    }

    fn skill(text: &str) -> Vec<File> {
        vec![File {
            path: "SKILL.md".into(),
            mode: files::PLAIN,
            bytes: format!("---\nname: x\ndescription: {text}\n---\n").into_bytes(),
        }]
    }

    fn ask(path: &Path, from: &str, request: &Value, files: &[File]) -> Result<(Value, Vec<File>)> {
        let mut stream = UnixStream::connect(path)?;
        write_frame(&mut stream, &json!({"from": from}), &[])?;
        wire::call(stream, request, files)
    }

    #[test]
    fn the_owner_keeps_a_skill_and_a_worker_fetches_it_by_hash() {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::open(dir.path()).unwrap();
        let served = start(
            &service,
            &gateway(dir.path()),
            dir.path(),
            true,
            Arc::new(|_| true),
        )
        .unwrap();
        let library = dir.path().join(LIBRARY);
        let provide = dir.path().join(PROVIDE);
        let put = PutSkill {
            name: "pass".into(),
            mode: Put::Install,
            description: "d".into(),
            source: Some("o/r/pass".into()),
            git_ref: None,
            commit: Some("a".repeat(40)),
            live_path: None,
            hash: None,
        };
        let (reply, _) = ask(
            &library,
            "laptop",
            &json!({"op": "put_skill", "request": put}),
            &skill("one"),
        )
        .unwrap();
        let hash = reply["entry"]["hash"].as_str().unwrap().to_owned();
        // The worker's pipe reaches the manifest and the files, and not the owner's calls.
        let (got, fetched) = ask(&provide, "desktop", &json!({"skill": hash}), &[]).unwrap();
        assert_eq!(got["hash"], hash);
        assert_eq!(files::hash(&fetched), hash);
        assert!(
            ask(
                &provide,
                "desktop",
                &json!({"skill": "sha256:".to_owned() + &"1".repeat(64)}),
                &[]
            )
            .is_err()
        );
        let refused = ask(
            &provide,
            "desktop",
            &json!({"op": "remove_skill", "name": "pass"}),
            &[],
        );
        assert!(refused.unwrap_err().to_string().contains("not served here"));
        let (listed, _) = ask(&library, "laptop", &json!({"op": "list"}), &[]).unwrap();
        assert_eq!(listed["library"]["skills"].as_array().unwrap().len(), 5);
        let (_, got) = ask(
            &library,
            "laptop",
            &json!({"op": "get", "name": "pass"}),
            &[],
        )
        .unwrap();
        assert_eq!(got, fetched);
        // A manifest line comes at once, and again after a change.
        let mut stream = UnixStream::connect(&provide).unwrap();
        write_frame(&mut stream, &json!({"from": "desktop"}), &[]).unwrap();
        write_frame(&mut stream, &json!({"manifest": true}), &[]).unwrap();
        let mut lines = BufReader::new(stream);
        let (first, _) = read_frame(&mut lines).unwrap();
        assert_eq!(first["manifest"]["skills"].as_array().unwrap().len(), 5);
        ask(
            &library,
            "laptop",
            &json!({"op": "remove_skill", "name": "pass"}),
            &[],
        )
        .unwrap();
        let (second, _) = read_frame(&mut lines).unwrap();
        assert_eq!(second["manifest"]["skills"].as_array().unwrap().len(), 4);
        served.stop();
    }

    #[test]
    fn only_the_supervisor_uses_the_owner_socket() {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::open(dir.path()).unwrap();
        let served = start(
            &service,
            &gateway(dir.path()),
            dir.path(),
            false,
            Arc::new(|_| false),
        )
        .unwrap();
        assert!(!dir.path().join(PROVIDE).exists());
        let result = ask(&dir.path().join(LIBRARY), "w", &json!({"op": "list"}), &[]);
        assert!(result.is_err());
        served.stop();
    }
}

/// Whether a sign-in's redirect is plain http to this machine: parsed, so
/// `http://127.0.0.1:80@evil.com/` is not.
fn loopback_redirect(redirect: &str) -> bool {
    vendetta_library::mcp::server_url(redirect).is_ok_and(|url| !url.tls && url.loopback())
}

#[cfg(test)]
mod redirect_tests {
    #[test]
    fn a_sign_in_returns_only_to_this_machine() {
        assert!(super::loopback_redirect("http://127.0.0.1:4321/callback"));
        assert!(super::loopback_redirect("http://localhost:4321/callback"));
        for bad in [
            "http://127.0.0.1:80@evil.com/cb",
            "http://127.0.0.1.evil.com:80/cb",
            "https://127.0.0.1:1/cb",
            "http://100.64.0.1:1/cb",
        ] {
            assert!(!super::loopback_redirect(bad), "{bad}");
        }
    }
}

#[cfg(test)]
mod slot_tests {
    use std::sync::{Arc, atomic::AtomicUsize};

    #[test]
    fn relays_filling_their_slots_leave_the_owners_free() {
        let (provide, library) = super::slots();
        let target = Arc::new(AtomicUsize::new(0));
        let held: Vec<_> = std::iter::from_fn(|| provide.take(&target, ""))
            .take(1000)
            .collect();
        assert!(provide.take(&target, "").is_none() && !held.is_empty());
        assert!(library.take(&Arc::new(AtomicUsize::new(0)), "").is_some());
    }
}
