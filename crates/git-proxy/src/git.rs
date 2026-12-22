//! The admin's git login for each target: git reaches the target's `git.sock`
//! as a SOCKS5 proxy (`socks5h://localhost/PATH`), naming `vendetta-git:80`,
//! then speaks plain HTTP to `http://vendetta-git/HOST/OWNER/REPO...`, which
//! the target's `gitconfig` rewrites its HTTPS and SSH remotes to. Only git's
//! smart-HTTP requests to a configured host go on, with the admin's token, to
//! `https://HOST`; the token never reaches the target.

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::{BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_credentials::TokenSource;
use vendetta_protocol_rt::SocketFile;
use vendetta_socket_proxy::{
    http::{self as forward, Framing, Upstream},
    listen::{Handler, Listener, Slots, Spot, listen, stop_listener},
    now_ms, program,
};

pub const SOCKET: &str = "git.sock";
pub const CONFIG: &str = "gitconfig";
/// The name git asks the SOCKS proxy for. It never resolves, so a git that
/// lost its proxy sends nothing anywhere.
pub const PROXY_HOST: &str = "vendetta-git";
/// A failed token command is run again no sooner than this.
const RETRY_FAILED: Duration = Duration::from_secs(30);
/// A token the host refused is loaded again once it is this old, so a host
/// that refuses every token runs the command at most this often.
const RELOAD_REFUSED: Duration = Duration::from_secs(300);
/// Tests only: seconds for [`RELOAD_REFUSED`], so a rotated token is seen soon.
const RELOAD_TEST_ENV: &str = "VENDETTA_TEST_GIT_RELOAD_SECONDS";

fn reload_refused() -> Duration {
    vendetta_instance::instance_local! {
        static RELOAD: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    }
    *RELOAD.get_or_init(|| {
        vendetta_instance::var(RELOAD_TEST_ENV)
            .ok()
            .and_then(|seconds| seconds.parse().ok())
            .map_or(RELOAD_REFUSED, Duration::from_secs)
    })
}
/// The token command's time.
const TOKEN_DEADLINE: Duration = Duration::from_secs(20);
const MAX_TOKEN: usize = 1024;

/// `[plugins.git-proxy]`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub hosts: BTreeMap<String, HostSettings>,
}

/// One git host your sandboxes reach with your login, named by its host name.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostSettings {
    /// The account the token belongs to, sent with it.
    pub username: String,
    /// Where the token comes from: `{ command = [...] }`, `{ env = "..." }`, or
    /// `{ secret = "pass://Vault/Item" }`.
    pub token: TokenSource,
    /// Whether pushes go through; clone and fetch always do.
    #[serde(default = "yes")]
    pub push: bool,
    /// Environment variables set for the token command, over the plugin's own.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// For tests only: `http://` to a loopback address instead of `https://HOST`.
    pub upstream: Option<String>,
}

fn yes() -> bool {
    true
}

/// A lowercase DNS name, as git and the config name hosts.
pub fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .split('.')
            .all(|label| !label.is_empty() && label.len() <= 63 && !label.starts_with('-'))
        && host
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-.".contains(&byte))
}

fn valid_variable(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// The token command's environment: the configured variables, and the
/// session bus when neither they nor the plugin name one and this user's
/// bus socket is there (a worker started outside the desktop may lack it).
fn environment(configured: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = configured
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    // SAFETY: getuid has no failure mode.
    let uid = unsafe { libc::getuid() };
    let runtime = format!("/run/user/{uid}");
    let named =
        |key: &str| configured.contains_key(key) || vendetta_instance::var_os(key).is_some();
    if !named("DBUS_SESSION_BUS_ADDRESS") {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let bus = format!("{runtime}/bus");
        if std::fs::symlink_metadata(&bus)
            .is_ok_and(|meta| meta.file_type().is_socket() && meta.uid() == uid)
        {
            out.push((
                "DBUS_SESSION_BUS_ADDRESS".into(),
                format!("unix:path={bus}"),
            ));
        }
    }
    if !named("XDG_RUNTIME_DIR") && Path::new(&runtime).is_dir() {
        out.push(("XDG_RUNTIME_DIR".into(), runtime));
    }
    out
}

/// One host's login: its token, loaded on the first request and kept in
/// memory only.
pub struct Login {
    host: String,
    source: TokenSource,
    environment: Vec<(String, String)>,
    state: Mutex<TokenState>,
}

#[derive(Default)]
struct TokenState {
    token: Option<Arc<String>>,
    loaded_at: Option<Instant>,
    failed_at: Option<Instant>,
}

impl Login {
    fn new(host: &str, source: TokenSource, environment: Vec<(String, String)>) -> Self {
        Self {
            host: host.to_owned(),
            source,
            environment,
            state: Mutex::default(),
        }
    }

    /// The token, loaded when there is none; `None` while it cannot be.
    pub fn token(&self) -> Option<Arc<String>> {
        let mut state = self.state.lock().unwrap();
        if let Some(token) = &state.token {
            return Some(token.clone());
        }
        if state
            .failed_at
            .is_some_and(|at| at.elapsed() < RETRY_FAILED)
        {
            return None;
        }
        let stop = AtomicBool::new(false);
        match self.source.load_with_environment(
            &stop,
            Instant::now() + TOKEN_DEADLINE,
            MAX_TOKEN,
            &self.environment,
        ) {
            Ok(token) => {
                let token = Arc::new(token);
                state.token = Some(token.clone());
                state.loaded_at = Some(Instant::now());
                state.failed_at = None;
                Some(token)
            }
            Err(error) => {
                // The error names no output: `crates/credentials` keeps it private.
                eprintln!(
                    "{}: git login unavailable for {}: {error:#}",
                    program(),
                    self.host
                );
                state.failed_at = Some(Instant::now());
                None
            }
        }
    }

    /// The host refused the token: the next request loads it again, at most
    /// once per [`RELOAD_REFUSED`] (5 minutes).
    pub fn refused(&self) {
        let mut state = self.state.lock().unwrap();
        if state
            .loaded_at
            .is_none_or(|at| at.elapsed() >= reload_refused())
        {
            state.token = None;
        }
    }
}

/// Where a host's token comes from, for whoever serves it: the admin's
/// configured command here, a person's own connected account elsewhere.
pub trait Credential: Send + Sync {
    /// The account name sent with the token.
    fn username(&self) -> String;
    /// The token, or `None` while there is none.
    fn token(&self) -> Option<Arc<String>>;
    /// The host refused the token.
    fn refused(&self);
    /// What git shows while there is no token.
    fn unavailable(&self, host: &str) -> String;
}

/// The admin's configured login for one host.
struct Configured {
    username: String,
    login: Login,
}

impl Credential for Configured {
    fn username(&self) -> String {
        self.username.clone()
    }

    fn token(&self) -> Option<Arc<String>> {
        self.login.token()
    }

    fn refused(&self) {
        self.login.refused();
    }

    fn unavailable(&self, host: &str) -> String {
        format!(
            "Vendetta: the owner's git login for {host} is unavailable; see vendetta git-proxy status"
        )
    }
}

/// One host, ready to serve.
pub struct Host {
    pub name: String,
    push: bool,
    upstream: Upstream,
    pub credential: Arc<dyn Credential>,
}

impl Host {
    pub fn new(
        name: &str,
        push: bool,
        upstream: Upstream,
        credential: Arc<dyn Credential>,
    ) -> Self {
        Self {
            name: name.to_owned(),
            push,
            upstream,
            credential,
        }
    }
}

/// The configured hosts, checked.
pub fn hosts(settings: Settings) -> Result<Vec<Host>> {
    let mut hosts = Vec::new();
    for (name, host) in settings.hosts {
        ensure!(
            valid_host(&name),
            "plugins.git-proxy.hosts: {name:?} is not a lowercase host name"
        );
        ensure!(
            !host.username.is_empty()
                && !host.username.contains([':', '\r', '\n'])
                && !host.username.chars().any(char::is_control),
            "plugins.git-proxy.hosts.{name}.username is a plain account name"
        );
        host.token
            .validate()
            .with_context(|| format!("plugins.git-proxy.hosts.{name}.token"))?;
        for key in host.env.keys() {
            ensure!(
                valid_variable(key),
                "plugins.git-proxy.hosts.{name}.env: {key:?} is not a variable name"
            );
        }
        let upstream = match &host.upstream {
            Some(url) => Upstream::parse(url)?,
            None => Upstream::parse(&format!("https://{name}"))?,
        };
        hosts.push(Host {
            credential: Arc::new(Configured {
                username: host.username,
                login: Login::new(&name, host.token, environment(&host.env)),
            }),
            name,
            push: host.push,
            upstream,
        });
    }
    Ok(hosts)
}

/// A target's `gitconfig`: each host's HTTPS and SSH remotes rewritten to the
/// proxy's name, which goes through `socket`.
pub fn gitconfig(hosts: &[String], socket: &Path) -> String {
    let mut out = String::from(
        "# Vendetta: git to these hosts goes through a login Vendetta holds, on this socket.\n",
    );
    for host in hosts {
        out.push_str(&format!(
            "[url \"http://{PROXY_HOST}/{host}/\"]\n\tinsteadOf = https://{host}/\n\tinsteadOf = ssh://git@{host}/\n\tinsteadOf = git@{host}:\n"
        ));
    }
    out.push_str(&format!(
        "[http \"http://{PROXY_HOST}/\"]\n\tproxy = \"socks5h://localhost{}\"\n",
        socket.display()
    ));
    out
}

/// The target's `gitconfig`, replaced whole, private.
fn write_gitconfig(spot: &Spot, hosts: &[String]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let text = gitconfig(hosts, &spot.inside.join(SOCKET));
    let mode = 0o600;
    let temporary = spot.dir.join(".gitconfig.tmp");
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)
        .with_context(|| format!("Write {}", temporary.display()))?;
    file.write_all(text.as_bytes())?;
    drop(file);
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&temporary, spot.dir.join(CONFIG))?;
    Ok(())
}

/// Serves a target: its socket, then its `gitconfig` for `hosts`, so a
/// gitconfig always names a socket that is there.
pub fn serve_target(
    spot: &Spot,
    hosts: &[Host],
    slots: &Arc<Slots>,
    handler: Handler,
) -> Result<Listener> {
    let listener = listen(spot, SOCKET, slots, None, handler)?;
    let names: Vec<String> = hosts.iter().map(|host| host.name.clone()).collect();
    if let Err(error) = write_gitconfig(spot, &names) {
        stop_listener(listener);
        return Err(error);
    }
    Ok(listener)
}

/// Removes a target's `gitconfig` once its socket is gone. One beside a
/// socket still there is that socket's: another proxy serves the target now.
pub fn remove_gitconfig(dir: &Path) {
    if SocketFile::at(&dir.join(SOCKET)).is_none() {
        let _ = std::fs::remove_file(dir.join(CONFIG));
    }
}

/// What the client sent the SOCKS proxy, refused unless it is a no-auth
/// CONNECT to `vendetta-git:80`.
fn socks(stream: &mut (impl Read + Write)) -> Result<()> {
    let mut greeting = [0u8; 2];
    stream.read_exact(&mut greeting)?;
    ensure!(greeting[0] == 5, "SOCKS: not version 5");
    let mut methods = vec![0u8; greeting[1] as usize];
    stream.read_exact(&mut methods)?;
    if !methods.contains(&0) {
        stream.write_all(&[5, 0xff])?;
        bail!("SOCKS: no method without authentication");
    }
    stream.write_all(&[5, 0])?;
    let mut request = [0u8; 4];
    stream.read_exact(&mut request)?;
    ensure!(request[0] == 5, "SOCKS: not version 5");
    let name = match request[3] {
        3 => {
            let mut length = [0u8; 1];
            stream.read_exact(&mut length)?;
            let mut name = vec![0u8; length[0] as usize];
            stream.read_exact(&mut name)?;
            Some(name)
        }
        1 => {
            stream.read_exact(&mut [0u8; 4])?;
            None
        }
        4 => {
            stream.read_exact(&mut [0u8; 16])?;
            None
        }
        _ => bail!("SOCKS: unknown address type"),
    };
    let mut port = [0u8; 2];
    stream.read_exact(&mut port)?;
    if request[1] != 1 || name.as_deref() != Some(PROXY_HOST.as_bytes()) || port != [0, 80] {
        stream.write_all(&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0])?;
        bail!("SOCKS: only CONNECT to {PROXY_HOST}:80");
    }
    stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
    stream.flush()?;
    Ok(())
}

/// A request the proxy forwards: to which host, at which path, and whether it pushes.
#[derive(Debug, PartialEq)]
pub struct Route {
    pub host: usize,
    pub path: String,
    pub push: bool,
    /// `OWNER/REPO`, for the log.
    pub repo: String,
}

fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 100
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Only git's smart-HTTP requests to a configured host's `OWNER/REPO`.
pub fn route(method: &str, target: &str, hosts: &[String]) -> Option<Route> {
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (target, None),
    };
    let mut segments = path.strip_prefix('/')?.split('/');
    let host = segments.next()?;
    let index = hosts.iter().position(|known| known == host)?;
    let owner = segments.next()?;
    let repo = segments.next()?;
    if !valid_segment(owner) || !valid_segment(repo) {
        return None;
    }
    let rest: Vec<&str> = segments.collect();
    let push = match (method, rest.as_slice(), query) {
        ("GET", ["info", "refs"], Some("service=git-upload-pack")) => false,
        ("GET", ["info", "refs"], Some("service=git-receive-pack")) => true,
        ("POST", ["git-upload-pack"], None) => false,
        ("POST", ["git-receive-pack"], None) => true,
        _ => return None,
    };
    let upstream = &target[1 + host.len()..];
    Some(Route {
        host: index,
        path: upstream.to_owned(),
        push,
        repo: format!("{owner}/{repo}"),
    })
}

/// Headers never forwarded: the client's credentials and cookies, the host,
/// hop-by-hop headers, and its framing (the proxy states its own).
const DROPPED: [&str; 12] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "host",
    "forwarded",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "upgrade",
    "expect",
    "content-length",
];

fn rewrite(
    headers: &[(String, Vec<u8>)],
    framing: Framing,
    host: &str,
    username: &str,
    token: &str,
) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = headers
        .iter()
        .filter(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            !DROPPED.contains(&lower.as_str())
                && lower != "transfer-encoding"
                && !lower.starts_with("x-forwarded-")
        })
        .cloned()
        .collect();
    match framing {
        Framing::Length(length) => {
            out.push(("Content-Length".into(), length.to_string().into_bytes()))
        }
        Framing::Chunked => out.push(("Transfer-Encoding".into(), b"chunked".to_vec())),
        Framing::None | Framing::Close => {}
    }
    out.push(("Host".into(), host.as_bytes().to_vec()));
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{token}"));
    out.push((
        "Authorization".into(),
        format!("Basic {basic}").into_bytes(),
    ));
    out.push(("Connection".into(), b"close".to_vec()));
    out
}

/// Response headers never given to the client: the host's cookies and
/// challenges, and hop-by-hop headers.
fn kept_response_header(name: &str) -> bool {
    !matches!(
        name.to_ascii_lowercase().as_str(),
        "connection" | "keep-alive" | "set-cookie" | "www-authenticate" | "proxy-authenticate"
    )
}

/// Counters for one target's git.
#[derive(Default)]
pub struct Stats {
    pub requests: AtomicU64,
    pub refused: AtomicU64,
    pub last_used_ms: AtomicU64,
}

pub struct Connection {
    pub id: String,
    pub hosts: Arc<Vec<Host>>,
    pub stats: Arc<Stats>,
}

fn respond(client: &mut impl Write, status: u16, reason: &str, message: &str) -> Result<()> {
    write!(
        client,
        "HTTP/1.1 {status} {reason}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{message}\n",
        message.len() + 1
    )?;
    client.flush()?;
    Ok(())
}

/// Serves one connection: the SOCKS handshake, then one request.
pub fn serve(mut client: UnixStream, context: &Connection) -> Result<()> {
    client.set_write_timeout(Some(Duration::from_secs(60)))?;
    client.set_read_timeout(Some(forward::HEAD_DEADLINE))?;
    socks(&mut client)?;
    let mut reader = BufReader::with_capacity(64 * 1024, client);
    reader
        .get_ref()
        .set_read_timeout(Some(forward::HEAD_READ))?;
    let Some(request) =
        forward::read_head(&mut reader, forward::HEAD_IDLE, forward::HEAD_DEADLINE)?
    else {
        return Ok(());
    };
    reader
        .get_ref()
        .set_read_timeout(Some(forward::BODY_READ))?;
    let started = Instant::now();
    let names: Vec<String> = context.hosts.iter().map(|host| host.name.clone()).collect();
    let refuse = |reader: &mut BufReader<UnixStream>, status, reason, message: &str| {
        context.stats.refused.fetch_add(1, Ordering::Relaxed);
        let class = request.target.split('?').next().unwrap_or_default();
        let class: String = class.split('/').take(2).collect::<Vec<_>>().join("/");
        eprintln!(
            "{}: {} git refused {} {class}/... {status}",
            program(),
            context.id,
            request.method
        );
        respond(reader.get_mut(), status, reason, message)
    };
    let framing = match forward::request_framing(&request.headers) {
        Ok(framing) => framing,
        Err(_) => {
            return refuse(
                &mut reader,
                400,
                "Bad Request",
                "Vendetta's git proxy takes one Content-Length or chunked transfer encoding",
            );
        }
    };
    let Some(route) = route(&request.method, &request.target, &names) else {
        let _ = forward::discard(framing, &mut reader);
        return refuse(
            &mut reader,
            403,
            "Forbidden",
            "Vendetta's git proxy forwards only git's clone, fetch, and push to the owner's git hosts",
        );
    };
    let host = &context.hosts[route.host];
    if route.push && !host.push {
        let _ = forward::discard(framing, &mut reader);
        return refuse(
            &mut reader,
            403,
            "Forbidden",
            &format!("Vendetta's git proxy does not push to {}", host.name),
        );
    }
    let log = |status: u16, bytes: u64| {
        eprintln!(
            "{}: {} git {} {}/{} {} {status} {bytes}B {}ms",
            program(),
            context.id,
            request.method,
            host.name,
            route.repo,
            if route.push { "push" } else { "fetch" },
            started.elapsed().as_millis()
        );
    };
    let Some(token) = host.credential.token() else {
        let _ = forward::discard(framing, &mut reader);
        respond(
            reader.get_mut(),
            502,
            "Bad Gateway",
            &host.credential.unavailable(&host.name),
        )?;
        log(502, 0);
        return Ok(());
    };
    let upstream = match host.upstream.connect() {
        Ok(upstream) => upstream,
        Err(error) => {
            eprintln!(
                "{}: {} git upstream {}: {error:#}",
                program(),
                context.id,
                host.name
            );
            let _ = forward::discard(framing, &mut reader);
            respond(
                reader.get_mut(),
                502,
                "Bad Gateway",
                &format!("Vendetta's git proxy could not reach {}", host.name),
            )?;
            log(502, 0);
            return Ok(());
        }
    };
    context.stats.requests.fetch_add(1, Ordering::Relaxed);
    context
        .stats
        .last_used_ms
        .store(now_ms(), Ordering::Relaxed);
    let mut upstream = BufReader::with_capacity(64 * 1024, upstream);
    let headers = rewrite(
        &request.headers,
        framing,
        &host.upstream.authority(),
        &host.credential.username(),
        &token,
    );
    drop(token);
    let mut head = format!("{} {} HTTP/1.1\r\n", request.method, route.path).into_bytes();
    for (name, value) in &headers {
        head.extend_from_slice(name.as_bytes());
        head.extend_from_slice(b": ");
        head.extend_from_slice(value);
        head.extend_from_slice(b"\r\n");
    }
    head.extend_from_slice(b"\r\n");
    upstream.get_mut().write_all(&head)?;
    drop(head);
    drop(headers);
    // The client waits for this before a large body; the host never sees Expect.
    let expects = forward::header(&request.headers, "expect")
        .is_some_and(|value| value.trim_ascii().eq_ignore_ascii_case(b"100-continue"));
    if expects && framing != Framing::None {
        reader
            .get_mut()
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        reader.get_mut().flush()?;
    }
    forward::relay(framing, &mut reader, upstream.get_mut(), None, &mut |_| {})?;
    upstream.get_mut().flush()?;
    let (status, reason, response_headers) = forward::read_response_head(&mut upstream)?;
    if status == 401 {
        host.credential.refused();
        respond(
            reader.get_mut(),
            403,
            "Forbidden",
            &format!("Vendetta: {} refused the git login", host.name),
        )?;
        log(401, 0);
        return Ok(());
    }
    let no_body =
        request.method == "HEAD" || status == 204 || status == 304 || (100..200).contains(&status);
    let response_framing = if no_body {
        Framing::None
    } else {
        forward::framing(&response_headers, false)?
    };
    let mut out = format!("HTTP/1.1 {status} {reason}\r\n").into_bytes();
    for (name, value) in &response_headers {
        if kept_response_header(name) {
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(b": ");
            out.extend_from_slice(value);
            out.extend_from_slice(b"\r\n");
        }
    }
    out.extend_from_slice(b"connection: close\r\n\r\n");
    let client = reader.get_mut();
    client.write_all(&out)?;
    client.flush()?;
    let bytes = forward::relay(response_framing, &mut upstream, client, None, &mut |_| {})?;
    context
        .stats
        .last_used_ms
        .store(now_ms(), Ordering::Relaxed);
    log(status, bytes);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        vec!["git.example.dev".into(), "other.dev".into()]
    }

    #[test]
    fn only_smart_http_to_a_configured_hosts_repo_is_routed() {
        let names = names();
        let fetch = route(
            "GET",
            "/git.example.dev/o/r.git/info/refs?service=git-upload-pack",
            &names,
        )
        .unwrap();
        assert_eq!(
            fetch,
            Route {
                host: 0,
                path: "/o/r.git/info/refs?service=git-upload-pack".into(),
                push: false,
                repo: "o/r.git".into(),
            }
        );
        let push = route("POST", "/other.dev/team/site/git-receive-pack", &names).unwrap();
        assert!(push.push && push.host == 1 && push.path == "/team/site/git-receive-pack");
        assert!(
            route(
                "GET",
                "/git.example.dev/o/r/info/refs?service=git-receive-pack",
                &names
            )
            .unwrap()
            .push
        );
        assert!(
            !route("POST", "/git.example.dev/o/r/git-upload-pack", &names)
                .unwrap()
                .push
        );
        for (method, target) in [
            (
                "GET",
                "/elsewhere.dev/o/r/info/refs?service=git-upload-pack",
            ),
            ("GET", "/git.example.dev/api/v1/user"),
            ("GET", "/git.example.dev/o/r/info/refs"),
            (
                "GET",
                "/git.example.dev/o/r/info/refs?service=git-upload-pack&x=1",
            ),
            ("GET", "/git.example.dev/o/r/git-upload-pack"),
            ("POST", "/git.example.dev/o/r/info/lfs/objects/batch"),
            ("POST", "/git.example.dev/o/../git-upload-pack"),
            ("POST", "/git.example.dev/o/%2e%2e/git-upload-pack"),
            ("POST", "/git.example.dev/o/r/x/git-upload-pack"),
            ("GET", "/git.example.dev/o/r/raw/branch/main/secret"),
            ("POST", "/git.example.dev/o/r/git-upload-pack?x"),
            ("PUT", "/git.example.dev/o/r/git-receive-pack"),
        ] {
            assert_eq!(route(method, target, &names), None, "{method} {target}");
        }
    }

    #[test]
    fn rewrite_drops_the_clients_credentials_and_sends_basic() {
        let input = vec![
            ("Authorization".into(), b"Basic Zm9vOmJhcg==".to_vec()),
            ("Cookie".into(), b"c".to_vec()),
            ("Host".into(), b"vendetta-git".to_vec()),
            ("Expect".into(), b"100-continue".to_vec()),
            ("Transfer-Encoding".into(), b"chunked".to_vec()),
            ("Content-Encoding".into(), b"gzip".to_vec()),
            ("Git-Protocol".into(), b"version=2".to_vec()),
            ("X-Forwarded-For".into(), b"1.2.3.4".to_vec()),
        ];
        let out = rewrite(
            &input,
            Framing::Chunked,
            "git.example.dev",
            "owner",
            "TOKEN",
        );
        let get = |name: &str| {
            out.iter()
                .filter(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(get("authorization"), ["Basic b3duZXI6VE9LRU4="]);
        assert_eq!(get("host"), ["git.example.dev"]);
        assert_eq!(get("transfer-encoding"), ["chunked"]);
        assert_eq!(get("content-encoding"), ["gzip"]);
        assert_eq!(get("git-protocol"), ["version=2"]);
        assert_eq!(get("connection"), ["close"]);
        assert!(get("cookie").is_empty() && get("expect").is_empty());
        assert!(get("x-forwarded-for").is_empty());
        let length = rewrite(&input, Framing::Length(4), "h", "u", "t");
        assert!(
            length
                .iter()
                .all(|(n, _)| !n.eq_ignore_ascii_case("transfer-encoding"))
        );
        assert!(!kept_response_header("Set-Cookie") && !kept_response_header("WWW-Authenticate"));
        assert!(kept_response_header("Content-Type"));
    }

    fn handshake(bytes: &[u8]) -> (Result<()>, Vec<u8>) {
        struct Pipe(std::io::Cursor<Vec<u8>>, Vec<u8>);
        impl Read for Pipe {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(buffer)
            }
        }
        impl Write for Pipe {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.1.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut pipe = Pipe(std::io::Cursor::new(bytes.to_vec()), Vec::new());
        let result = socks(&mut pipe);
        (result, pipe.1)
    }

    #[test]
    fn socks_takes_only_a_connect_to_the_proxys_name() {
        let mut good = vec![5, 2, 0, 1, 5, 1, 0, 3, PROXY_HOST.len() as u8];
        good.extend_from_slice(PROXY_HOST.as_bytes());
        good.extend_from_slice(&[0, 80]);
        let (result, answer) = handshake(&good);
        result.unwrap();
        assert_eq!(answer, [5, 0, 5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        // Another name, another port, an address, or BIND.
        let mut other = vec![5, 1, 0, 5, 1, 0, 3, 15];
        other.extend_from_slice(b"git.example.dev");
        other.extend_from_slice(&[0, 80]);
        let mut port = good.clone();
        let at = port.len() - 1;
        port[at] = 81;
        let mut bind = good.clone();
        bind[5] = 2;
        for bad in [
            other,
            port,
            bind,
            vec![5, 1, 0, 5, 1, 0, 1, 127, 0, 0, 1, 0, 80],
        ] {
            let (result, answer) = handshake(&bad);
            assert!(result.is_err(), "{bad:?}");
            assert_eq!(&answer[answer.len() - 10..answer.len() - 8], [5, 2]);
        }
        // Only username/password offered.
        let (result, answer) = handshake(&[5, 1, 2]);
        assert!(result.is_err());
        assert_eq!(answer, [5, 0xff]);
    }

    #[test]
    fn gitconfig_rewrites_each_hosts_remotes_to_the_socket() {
        let text = gitconfig(
            &["git.example.dev".into()],
            Path::new("/run/vendetta-claude/git.sock"),
        );
        assert!(text.contains("[url \"http://vendetta-git/git.example.dev/\"]\n\tinsteadOf = https://git.example.dev/\n\tinsteadOf = ssh://git@git.example.dev/\n\tinsteadOf = git@git.example.dev:\n"), "{text}");
        assert!(
            text.contains("[http \"http://vendetta-git/\"]\n\tproxy = \"socks5h://localhost/run/vendetta-claude/git.sock\"\n"),
            "{text}"
        );
    }

    #[test]
    fn hosts_are_checked() {
        let parse = |text: &str| hosts(toml::from_str::<Settings>(text).unwrap());
        let good = parse(
            "[hosts.\"git.example.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\nenv = { PROTON_PASS_AGENT_REASON = \"git proxy\" }\n",
        )
        .unwrap();
        assert!(good[0].push);
        assert_eq!(good[0].upstream.authority(), "git.example.dev");
        assert!(
            parse("[hosts.\"Git.Example\"]\nusername = \"o\"\ntoken = { env = \"T\" }\n").is_err()
        );
        assert!(parse("[hosts.\"g.dev\"]\nusername = \"o:x\"\ntoken = { env = \"T\" }\n").is_err());
        assert!(
            parse("[hosts.\"g.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\nenv = { \"A-B\" = \"x\" }\n")
                .is_err()
        );
        assert!(
            parse("[hosts.\"g.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\nupstream = \"http://example.com\"\n")
                .is_err()
        );
    }

    #[test]
    fn a_failed_token_is_not_asked_again_at_once_and_a_refused_one_is_reloaded() {
        let directory = tempfile::tempdir().unwrap();
        let count = directory.path().join("count");
        let script = directory.path().join("token");
        // BSD wc pads its count with spaces: stripped, as on Linux.
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho x >> {}\n[ \"$REASON\" = git ] || exit 1\necho \"t$(wc -l < {} | tr -d ' ')\"\n",
                count.display(),
                count.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let source = TokenSource::Command {
            command: vec![script.display().to_string()],
        };
        let failing = Login::new("h", source.clone(), Vec::new());
        assert!(failing.token().is_none());
        assert!(failing.token().is_none());
        let runs = || std::fs::read_to_string(&count).unwrap().lines().count();
        assert_eq!(runs(), 1, "a failed command ran again at once");
        let login = Login::new("h", source, vec![("REASON".into(), "git".into())]);
        assert_eq!(login.token().unwrap().as_str(), "t2");
        assert_eq!(login.token().unwrap().as_str(), "t2");
        assert_eq!(RELOAD_REFUSED, Duration::from_secs(300));
        // Refused soon after loading: kept, not reloaded in a loop.
        login.refused();
        assert_eq!(login.token().unwrap().as_str(), "t2");
        login.state.lock().unwrap().loaded_at = Some(Instant::now() - reload_refused());
        login.refused();
        assert_eq!(login.token().unwrap().as_str(), "t3");
    }
}
