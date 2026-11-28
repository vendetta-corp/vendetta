//! A worker's link to its coordinator (docs/coordinator.md): with a
//! `[coordinator] url` and the id and token `join` wrote to
//! `coordinator/enrollment.json`, the worker dials the coordinator's
//! `/v1/worker`, says hello, and stays linked, pinging, and relinks with
//! backoff when the link ends. With no `[coordinator]` table it never dials,
//! and `coordinator_status` reads `off`: a worker alone works as it did.

use crate::coordinator::{Line, Own, endpoint, now_ms, serve, write_private};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    net::{TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use tungstenite::{WebSocket, stream::MaybeTlsStream};
use vendetta_protocol::{
    Event,
    rpc::coordinator::{CoordinatorStatusReply, Join, Joined, LINK_PROTOCOL, LinkHello, LinkState},
};

/// `[coordinator]` in a worker's config: which coordinator it joined.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub url: String,
}

pub fn validate(settings: &Option<Settings>) -> Result<()> {
    if let Some(settings) = settings {
        endpoint(&settings.url).context("[coordinator] url")?;
    }
    Ok(())
}

/// What `join` gave this worker: `coordinator/enrollment.json`, private.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    worker_id: String,
    token: String,
}

/// Where this worker keeps its keys and enrollment.
fn directory() -> PathBuf {
    vendetta_protocol::state_directory().join("coordinator")
}

fn enrollment() -> Option<Enrollment> {
    let bytes = std::fs::read(directory().join("enrollment.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The `[coordinator]` table of the config at `path`, read alone and often:
/// the link follows a `join` or `leave` without a restart.
fn settings(path: &Path) -> Option<Settings> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut table: toml::Table = toml::from_str(&raw).ok()?;
    table.remove("coordinator")?.try_into().ok()
}

fn config_file(config: Option<PathBuf>) -> Result<PathBuf> {
    Ok(std::path::absolute(
        config.unwrap_or_else(crate::config::default_path),
    )?)
}

static STATUS: Mutex<Option<CoordinatorStatusReply>> = Mutex::new(None);

/// `coordinator_status`.
pub fn status() -> CoordinatorStatusReply {
    let mut status = STATUS.lock().unwrap().clone().unwrap_or_default();
    status.leases = super::leases::held();
    status
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

fn set(publish: &Publish, state: LinkState, url: Option<&str>, worker_id: Option<&str>) {
    let changed = {
        let mut status = STATUS.lock().unwrap();
        let current = status.clone().unwrap_or_default();
        let url = url.map(str::to_owned);
        let worker_id = worker_id.map(str::to_owned);
        if current.state == state && current.url == url && current.worker_id == worker_id {
            false
        } else {
            *status = Some(CoordinatorStatusReply {
                state,
                url,
                worker_id,
                since_ms: (state != LinkState::Off).then(now_ms),
                leases: Vec::new(),
            });
            true
        }
    };
    if changed {
        publish(&Event::Coordinator);
    }
}

/// Starts the link's thread; the worker calls this once.
pub fn start(config: Option<PathBuf>, publish: Publish) {
    let Ok(path) = config_file(config) else {
        return;
    };
    // Before any plugin starts: a joined worker runs leased plugins only under their lease.
    super::leases::enrolled(target(&path).as_ref().map(|(_, e)| e.worker_id.as_str()));
    thread::Builder::new()
        .name("coordinator".into())
        .spawn(move || supervise(&path, &publish))
        .expect("coordinator thread");
}

/// What the link needs to dial: the coordinator's URL and this worker's enrollment.
fn target(path: &Path) -> Option<(String, Enrollment)> {
    Some((settings(path)?.url, enrollment()?))
}

fn supervise(path: &Path, publish: &Publish) {
    let heartbeat = vendetta_protocol::Heartbeat::new("Coordinator link", Duration::from_secs(120));
    let poll = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    let mut backoff = vendetta_link::Backoff::default();
    let mut last: Option<(String, Enrollment)> = None;
    loop {
        heartbeat.beat();
        let Some((url, enrolled)) = target(path) else {
            super::leases::enrolled(None);
            set(publish, LinkState::Off, None, None);
            last = None;
            thread::sleep(poll);
            continue;
        };
        if last.as_ref() != Some(&(url.clone(), enrolled.clone())) {
            // Joined anew, or another coordinator: dial at once.
            backoff.reset();
            last = Some((url.clone(), enrolled.clone()));
            super::leases::enrolled(Some(&enrolled.worker_id));
        }
        if !backoff.ready() {
            if STATUS.lock().unwrap().as_ref().map(|s| s.state) != Some(LinkState::Unreachable) {
                set(
                    publish,
                    LinkState::Unreachable,
                    Some(&url),
                    Some(&enrolled.worker_id),
                );
            }
            thread::sleep(poll.min(backoff.wait()));
            continue;
        }
        set(
            publish,
            LinkState::Linking,
            Some(&url),
            Some(&enrolled.worker_id),
        );
        let result = linked(path, &url, &enrolled, &heartbeat, publish, || {
            backoff.reset();
            set(
                publish,
                LinkState::Linked,
                Some(&url),
                Some(&enrolled.worker_id),
            );
        });
        super::leases::unlinked();
        if let Err(error) = &result {
            eprintln!("Coordinator link ({url}): {error:#}");
        }
        backoff.failed();
        if target(path).is_some() {
            set(
                publish,
                LinkState::Unreachable,
                Some(&url),
                Some(&enrolled.worker_id),
            );
        }
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// Opens `url`'s worker endpoint, bounded by `timeout` each step.
fn dial(url: &str, timeout: Duration) -> Result<Socket> {
    let endpoint = endpoint(url)?;
    let uri: tungstenite::http::Uri = endpoint.parse()?;
    let host = uri.host().context("No host")?;
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("wss") {
            443
        } else {
            80
        });
    let address = (host, port)
        .to_socket_addrs()?
        .next()
        .with_context(|| format!("{host} has no address"))?;
    let stream = TcpStream::connect_timeout(&address, timeout)
        .with_context(|| format!("Connect to {host}:{port}"))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.set_nodelay(true)?;
    let (socket, _) = tungstenite::client_tls_with_config(
        endpoint,
        stream,
        Some(serve::websocket_config()),
        None,
    )
    .map_err(|error| anyhow::anyhow!("The coordinator's WebSocket: {error}"))?;
    Ok(socket)
}

fn tick(socket: &Socket, every: Duration) -> Result<()> {
    let stream = match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => stream,
        MaybeTlsStream::Rustls(stream) => stream.get_ref(),
        _ => bail!("Unexpected stream"),
    };
    stream.set_read_timeout(Some(every))?;
    Ok(())
}

/// The first line a coordinator answers, within `timeout`.
fn answer(socket: &mut Socket, timeout: Duration) -> Result<Own> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(line) = receive(socket)? {
            return match line {
                Line::Other(own) => Ok(own),
                _ => bail!("The coordinator answered with no reply"),
            };
        }
        ensure!(Instant::now() < deadline, "The coordinator did not answer");
    }
}

fn receive(socket: &mut Socket) -> Result<Option<Line>> {
    Ok(serve::receive(socket)?)
}

/// The channel this worker's calls to its coordinator go on.
const CALLS: u32 = 1;

/// One link: hello, then pings and lease calls until it ends, goes silent,
/// or this worker leaves or changes coordinator. `up` runs once it is welcome.
fn linked(
    path: &Path,
    url: &str,
    enrolled: &Enrollment,
    heartbeat: &vendetta_protocol::Heartbeat,
    publish: &Publish,
    up: impl FnOnce(),
) -> Result<()> {
    let mut socket = dial(url, Duration::from_secs(10))?;
    let build = crate::people::sharing::build_info();
    serve::send(
        &mut socket,
        &Line::Other(Own::Hello(LinkHello {
            worker_id: enrolled.worker_id.clone(),
            token: enrolled.token.clone(),
            protocol: LINK_PROTOCOL,
            version: build.version,
            revision: build.revision,
            build: build.build,
            app_url: None,
        })),
    )?;
    tick(&socket, Duration::from_millis(500))?;
    match answer(&mut socket, Duration::from_secs(10))? {
        Own::Welcome { worker_id, .. } if worker_id == enrolled.worker_id => {}
        Own::Refused { error } => bail!("The coordinator refused this worker: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    }
    up();
    serve::send(&mut socket, &Line::Open { c: CALLS })?;
    let silence = crate::coordinator::silence();
    let check = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    let (mut heard, mut pinged, mut checked) = (Instant::now(), Instant::now(), Instant::now());
    loop {
        heartbeat.beat();
        let (calls, changed) = super::leases::calls();
        for call in calls {
            let frame = serde_json::value::RawValue::from_string(serde_json::to_string(&call)?)?;
            serve::send(&mut socket, &Line::Frame { c: CALLS, frame })?;
        }
        if changed {
            publish(&Event::Coordinator);
        }
        match receive(&mut socket)? {
            Some(Line::Other(Own::Leases { grants })) => {
                heard = Instant::now();
                if super::leases::told(&grants) {
                    publish(&Event::Coordinator);
                }
            }
            Some(Line::Frame { c: CALLS, frame }) => {
                heard = Instant::now();
                if let Ok(vendetta_protocol::Frame::Response { id, result, error }) =
                    serde_json::from_str(frame.get())
                    && super::leases::answered(id, result, error)
                {
                    publish(&Event::Coordinator);
                }
            }
            Some(Line::Closed { c: CALLS, error }) => {
                bail!(
                    "The coordinator closed this worker's calls: {}",
                    error.unwrap_or_default()
                )
            }
            Some(Line::Other(Own::Ping)) => {
                heard = Instant::now();
                serve::send(&mut socket, &Line::Other(Own::Pong))?;
            }
            Some(Line::Other(Own::Pong)) => heard = Instant::now(),
            Some(Line::Other(Own::Refused { error })) => {
                bail!("The coordinator ended the link: {error}")
            }
            // The worker serves no channels of the coordinator's yet (stage 3).
            Some(Line::Open { c }) => {
                heard = Instant::now();
                serve::send(
                    &mut socket,
                    &Line::Closed {
                        c,
                        error: Some("This worker serves no channels yet".into()),
                    },
                )?;
            }
            Some(_) => heard = Instant::now(),
            None => {}
        }
        ensure!(heard.elapsed() < silence, "The coordinator went silent");
        if pinged.elapsed() >= crate::coordinator::ping_every() {
            pinged = Instant::now();
            serve::send(&mut socket, &Line::Other(Own::Ping))?;
        }
        if checked.elapsed() >= check {
            checked = Instant::now();
            if target(path).is_none_or(|(now, again)| now != url || again != *enrolled) {
                let _ = socket.close(None);
                let _ = socket.flush();
                return Ok(());
            }
        }
    }
}

/// This worker's keys, made at its first join and kept: an Ed25519 identity
/// (PKCS#8) and an X25519 sealing key, both 0600. Their public halves, base64.
fn keys() -> Result<(String, String)> {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let dir = directory();
    let identity_path = dir.join("identity.pk8");
    let identity = match std::fs::read(&identity_path) {
        Ok(bytes) => bytes,
        Err(_) => {
            let made = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
                .map_err(|_| anyhow::anyhow!("Making an identity key"))?;
            write_private(&identity_path, made.as_ref())?;
            made.as_ref().to_vec()
        }
    };
    let identity = Ed25519KeyPair::from_pkcs8(&identity)
        .map_err(|_| anyhow::anyhow!("{} is no Ed25519 key", identity_path.display()))?;
    let seal_path = dir.join("seal.key");
    let seal: [u8; 32] = match std::fs::read(&seal_path) {
        Ok(bytes) => bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("{} is no X25519 key", seal_path.display()))?,
        Err(_) => {
            let made = crate::coordinator::random::<32>()?;
            write_private(&seal_path, &made)?;
            made
        }
    };
    let seal_pub = curve25519_dalek::montgomery::MontgomeryPoint::mul_base_clamped(seal);
    Ok((
        STANDARD.encode(identity.public_key().as_ref()),
        STANDARD.encode(seal_pub.to_bytes()),
    ))
}

fn host_name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: gethostname writes at most the buffer's length.
    let ok = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0;
    let name = if ok {
        let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
        String::from_utf8_lossy(&buffer[..end]).into_owned()
    } else {
        String::new()
    };
    let name = name.split('.').next().unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        "worker".into()
    } else {
        name
    }
}

/// The config at `path` with `[coordinator] url = URL` added.
fn with_table(raw: &str, url: &str) -> String {
    let mut text = raw.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&format!(
        "[coordinator]\nurl = {}\n",
        toml::Value::String(url.to_owned())
    ));
    text
}

/// The config `raw` without its `[coordinator]` table, every other line kept.
fn without_table(raw: &str) -> String {
    let mut kept = Vec::new();
    let mut skipping = false;
    for line in raw.lines() {
        let header = line.trim_start();
        if header.starts_with('[') {
            let name = header.trim_start_matches('[').trim_start();
            skipping = name.starts_with("coordinator]")
                || name.starts_with("coordinator.")
                || name.starts_with("coordinator ]");
        }
        if !skipping {
            kept.push(line);
        }
    }
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }
    let mut text = kept.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

fn one_exchange(url: &str, own: Own) -> Result<Own> {
    let mut socket = dial(url, Duration::from_secs(15))?;
    serve::send(&mut socket, &Line::Other(own))?;
    tick(&socket, Duration::from_millis(500))?;
    let answer = answer(&mut socket, Duration::from_secs(15));
    let _ = socket.close(None);
    let _ = socket.flush();
    answer
}

/// `vendetta coordinator join URL CODE`.
pub fn join(
    config: Option<PathBuf>,
    url: &str,
    code: &str,
    name: Option<String>,
    tags: Vec<String>,
) -> Result<()> {
    endpoint(url)?;
    let path = config_file(config)?;
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
    };
    let current: toml::Table =
        toml::from_str(&raw).with_context(|| format!("Parse {}", path.display()))?;
    ensure!(
        !current.contains_key("coordinator") && enrollment().is_none(),
        "This worker has joined a coordinator already: `vendetta coordinator leave` first"
    );
    let updated = with_table(&raw, url);
    crate::config::Config::parse(&updated, &path)?;
    // Tags given here, else the worker's own `[worker] tags`.
    let tags = if tags.is_empty() {
        crate::config::Config::parse(&updated, &path)?.worker.tags
    } else {
        tags
    };
    let (identity_pub, seal_pub) = keys()?;
    let build = crate::people::sharing::build_info();
    let join = Join {
        code: code.to_owned(),
        name: name.unwrap_or_else(host_name),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        tags,
        version: build.version,
        revision: build.revision,
        build: build.build,
        identity_pub,
        seal_pub,
    };
    let Joined { worker_id, token } = match one_exchange(url, Own::Join(join))? {
        Own::Joined(joined) => joined,
        Own::Refused { error } => bail!("The coordinator refused: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    };
    ensure!(
        vendetta_protocol::rpc::coordinator::valid_worker_id(&worker_id),
        "The coordinator gave no worker id"
    );
    write_private(
        &directory().join("enrollment.json"),
        &serde_json::to_vec_pretty(&Enrollment {
            worker_id: worker_id.clone(),
            token,
        })?,
    )?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, updated).with_context(|| format!("Write {}", path.display()))?;
    println!("Joined {url} as worker {worker_id}; the worker links within a few seconds.");
    Ok(())
}

/// `vendetta coordinator leave`.
pub fn leave(config: Option<PathBuf>) -> Result<()> {
    let path = config_file(config)?;
    let raw = std::fs::read_to_string(&path).unwrap_or_default();
    let url = settings(&path).map(|settings| settings.url);
    let enrolled = enrollment();
    ensure!(
        url.is_some() || enrolled.is_some(),
        "This worker has joined no coordinator"
    );
    let told = match (&url, &enrolled) {
        (Some(url), Some(enrolled)) => one_exchange(
            url,
            Own::Leave {
                worker_id: enrolled.worker_id.clone(),
                token: enrolled.token.clone(),
            },
        )
        .and_then(|own| match own {
            Own::Left => Ok(()),
            Own::Refused { error } => bail!("{error}"),
            other => bail!("Unexpected answer: {other:?}"),
        }),
        _ => Err(anyhow::anyhow!("no enrollment to revoke")),
    };
    if raw
        .lines()
        .any(|line| line.trim_start().starts_with("[coordinator"))
    {
        std::fs::write(&path, without_table(&raw))
            .with_context(|| format!("Write {}", path.display()))?;
    }
    let file = directory().join("enrollment.json");
    if file.exists() {
        std::fs::remove_file(&file).with_context(|| format!("Remove {}", file.display()))?;
    }
    match told {
        Ok(()) => println!("Left the coordinator; this worker works alone."),
        Err(error) => println!(
            "This worker works alone now, but the coordinator was not told ({error:#}): run `vendetta coordinator remove` there."
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_adds_the_table_and_leave_takes_only_it() {
        let raw = "# mine\n[master]\nenabled = false\n";
        let joined = with_table(raw, "https://c.example");
        assert_eq!(
            joined,
            "# mine\n[master]\nenabled = false\n\n[coordinator]\nurl = \"https://c.example\"\n"
        );
        let mut later = joined.clone();
        later.push_str("\n[plugins.app]\nenabled = true\n");
        assert_eq!(
            without_table(&later),
            "# mine\n[master]\nenabled = false\n\n[plugins.app]\nenabled = true\n"
        );
        assert_eq!(without_table(&with_table("", "http://x")), "");
        assert_eq!(without_table(raw), raw);
    }

    #[test]
    fn settings_read_the_url_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(settings(&path), None);
        std::fs::write(&path, "[coordinator]\nurl = \"http://127.0.0.1:1\"\n").unwrap();
        assert_eq!(settings(&path).unwrap().url, "http://127.0.0.1:1");
        assert!(validate(&Some(Settings { url: "nope".into() })).is_err());
    }
}
