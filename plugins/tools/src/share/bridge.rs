//! One connection from a target's `vendetta mcp-bridge`, served as the admin:
//! a stdio server started for it with the admin's command and environment,
//! or an HTTP server reached with the admin's headers and the admin's own
//! sign-in to it (`oauth`). Lines are JSON-RPC messages; the definition and
//! the sign-in never cross the socket.
use super::inventory::{Server, Transport, environment};
use super::oauth::Store;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::{net::UnixStream, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use vendetta_git_proxy::http::{Upstream, read_response_head};

/// The largest message either way.
pub const MAX_LINE: usize = 4 * 1024 * 1024;
/// How long a stopped server has before SIGKILL.
const GRACE: Duration = Duration::from_secs(5);
/// The header naming the agent a call is for (docs/dev/plans/secrets.md,
/// "Filling a page"): only the gateway's verified caller sets it, never the
/// admin's headers.
pub const CALLER_HEADER: &str = "X-Vendetta-Caller";
/// The member of a line from the gateway that carries a call's caller token;
/// taken off before the message goes on.
pub const CALLER_FIELD: &str = "vendetta/caller";

/// How a connection to a server went, for the admin's picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Started,
    /// It would not start; the cause is in this plugin's log.
    Failed,
    /// It asks for a sign-in the admin hasn't, or that could not be renewed.
    SignIn,
}

/// `started` hears how the server started, for the admin's picker.
pub fn serve(
    stream: UnixStream,
    server: &Server,
    cwd: &Path,
    store: &Arc<Store>,
    started: &dyn Fn(Outcome),
) -> Result<()> {
    match server.transport {
        Transport::Stdio => stdio(stream, server, cwd, started),
        Transport::Http => http(stream, server, store, started),
        Transport::Sse => bail!("{}: SSE servers are not shared", server.name),
    }
}

fn string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn signal_group(pid: u32, signal: i32) {
    // SAFETY: a negative pid names the process group the child leads.
    unsafe {
        libc::kill(-(pid as i32), signal);
    }
}

/// Tells the target only that the server would not start: its bridge answers
/// calls with "NAME couldn't start on ADMIN's side".
fn start_failed(stream: &UnixStream, name: &str) {
    let mut line = json!({"jsonrpc": "2.0", "method": vendetta_protocol::MCP_START_FAILED,
        "params": {"server": name}})
    .to_string();
    line.push('\n');
    let mut stream = stream;
    let _ = stream.write_all(line.as_bytes());
}

fn stdio(stream: UnixStream, server: &Server, cwd: &Path, started: &dyn Fn(Outcome)) -> Result<()> {
    let definition = &server.definition;
    let program = definition["command"]
        .as_str()
        .context("A stdio server names a command")?;
    let mut command = Command::new(program);
    command
        .args(
            definition["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(string),
        )
        .envs(
            environment(definition)
                .iter()
                .filter_map(|(key, value)| Some((key.clone(), string(value)?))),
        )
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Its own log may hold what it was given: never kept.
        .stderr(Stdio::null())
        .process_group(0);
    if let Some(root) = &server.root {
        command.env("CLAUDE_PLUGIN_ROOT", root);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            // The target hears only that it would not start; the cause stays
            // in this log.
            started(Outcome::Failed);
            start_failed(&stream, &server.name);
            return Err(error).with_context(|| format!("{}: start the server", server.name));
        }
    };
    started(Outcome::Started);
    let pid = child.id();
    let mut stdin = child.stdin.take().context("The server's stdin")?;
    let mut stdout = child.stdout.take().context("The server's stdout")?;
    let mut from_client = stream.try_clone()?;
    let client_gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let gone = client_gone.clone();
    let inbound = thread::Builder::new()
        .name("mcp bridge in".into())
        .spawn(move || {
            let _ = pump(&mut from_client, &mut stdin);
            drop(stdin);
            // The client is gone: the server goes with it.
            gone.store(true, std::sync::atomic::Ordering::SeqCst);
            signal_group(pid, libc::SIGTERM);
        })?;
    let mut to_client = stream.try_clone()?;
    let sent = pump(&mut stdout, &mut to_client).unwrap_or(1);
    // It ended before saying anything, while the client was still there: it
    // would not start, which the target is told as such, not as a change.
    let silent = sent == 0 && !client_gone.load(std::sync::atomic::Ordering::SeqCst);
    if silent {
        started(Outcome::Failed);
        start_failed(&stream, &server.name);
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
    signal_group(pid, libc::SIGTERM);
    let deadline = Instant::now() + GRACE;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            _ => {
                signal_group(pid, libc::SIGKILL);
                let _ = child.wait();
                break;
            }
        }
    }
    // Anything it left in its group goes too.
    signal_group(pid, libc::SIGKILL);
    let _ = inbound.join();
    ensure!(
        !silent,
        "{}: the server ended before answering",
        server.name
    );
    Ok(())
}

/// Copies until the end, each read written at once: messages are lines and
/// must not wait for a fuller buffer. Ok is how many bytes went across.
fn pump(from: &mut impl Read, to: &mut impl Write) -> std::io::Result<usize> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut sent = 0;
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => return Ok(sent),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        to.write_all(&buffer[..read])?;
        to.flush()?;
        sent += read;
    }
}

/// An HTTP server's address, split for a request.
struct Address {
    origin: String,
    path: String,
    authority: String,
}

/// Whether a server takes the caller header: an HTTP server on this
/// computer, the only place a filler can use it.
pub fn takes_caller(server: &Server) -> bool {
    server.transport == Transport::Http
        && server.definition["url"]
            .as_str()
            .and_then(|url| address(url).ok())
            .is_some_and(|address| loopback(&address.authority))
}

fn loopback(authority: &str) -> bool {
    let host = match authority.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host),
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// A caller token as a header value: plain token characters, bounded.
fn caller_value(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|token| {
            !token.is_empty()
                && token.len() <= 1024
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
        .map(str::to_owned)
}

fn address(url: &str) -> Result<Address> {
    let (scheme, rest) = url.split_once("://").context("The server's URL")?;
    ensure!(
        scheme == "https" || scheme == "http",
        "The server's URL is http or https"
    );
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    ensure!(!authority.contains('@'), "The server's URL has a user part");
    Ok(Address {
        origin: format!("{scheme}://{authority}"),
        path: path.to_owned(),
        authority: authority.to_owned(),
    })
}

/// How long a server's `headersHelper` may run, and the most it may print.
/// A password manager under load can take half a minute.
const HELPER_TIME: Duration = Duration::from_secs(30);
const HELPER_OUTPUT: usize = 64 * 1024;
/// After a helper fails, connections within this wait (doubling with each
/// failure in a row, up to [`HELPER_PAUSE_MAX`]) are told the server would
/// not start without running it again.
const HELPER_PAUSE: Duration = Duration::from_secs(15);
const HELPER_PAUSE_MAX: Duration = Duration::from_secs(5 * 60);

/// A helper's failures in a row, and until when it is not run again.
struct Pause {
    failures: u32,
    /// When the last failure was counted.
    at: Instant,
    until: Instant,
}

/// Paused helpers, by command.
static PAUSED: std::sync::LazyLock<Mutex<std::collections::HashMap<String, Pause>>> =
    std::sync::LazyLock::new(Default::default);

fn pause_after(failures: u32) -> Duration {
    HELPER_PAUSE
        .saturating_mul(1 << failures.saturating_sub(1).min(16))
        .min(HELPER_PAUSE_MAX)
}

/// The admin's headers for the server: its `headers`, then what its
/// `headersHelper` prints, run as the admin within [`HELPER_TIME`]. Every
/// connection that starts while it runs shares that one run (the
/// credentials crate's one load per command), and after a failure it is
/// not run again until its pause ends.
fn headers(definition: &Value) -> Result<Vec<(String, String)>> {
    headers_within(definition, HELPER_TIME)
}

fn headers_within(definition: &Value, limit: Duration) -> Result<Vec<(String, String)>> {
    let mut headers: Vec<(String, String)> = definition["headers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), string(value)?)))
        .collect();
    if let Some(helper) = definition["headersHelper"].as_str() {
        if let Some(pause) = PAUSED.lock().unwrap().get(helper)
            && Instant::now() < pause.until
        {
            bail!("The server's headers helper failed; it runs again later");
        }
        let ran = Instant::now();
        let output = helper_output(helper, limit);
        let mut paused = PAUSED.lock().unwrap();
        let output = match output {
            Ok(output) => {
                if paused.remove(helper).is_some() {
                    eprintln!("vendetta-tools: a headers helper works again");
                }
                output
            }
            Err(error) => {
                let pause = paused.entry(helper.to_owned()).or_insert(Pause {
                    failures: 0,
                    at: ran,
                    until: ran,
                });
                // Connections that shared this run count it once.
                if pause.failures > 0 && pause.at >= ran {
                    return Err(error);
                }
                pause.failures += 1;
                pause.at = Instant::now();
                let wait = pause_after(pause.failures);
                pause.until = Instant::now() + wait;
                if pause.failures == 1 {
                    // Once per run of failures; the helper's text is never logged.
                    eprintln!(
                        "vendetta-tools: a headers helper failed ({error:#}); \
                         its server is told it couldn't start, and the helper runs \
                         again in {} s, waiting longer after each failure",
                        wait.as_secs()
                    );
                }
                return Err(error);
            }
        };
        drop(paused);
        let printed: Value =
            serde_json::from_str(&output).context("The headers helper's output")?;
        for (name, value) in printed.as_object().into_iter().flatten() {
            if let Some(value) = string(value) {
                headers.retain(|(known, _)| !known.eq_ignore_ascii_case(name));
                headers.push((name.clone(), value));
            }
        }
    }
    // Whom a call is for is the gateway's word alone, per call.
    headers.retain(|(name, _)| !name.eq_ignore_ascii_case(CALLER_HEADER));
    for (name, value) in &headers {
        ensure!(
            !name.contains(['\r', '\n', ':']) && !value.contains(['\r', '\n']),
            "A header of the server is not a plain header"
        );
    }
    Ok(headers)
}

/// Runs the helper as the admin, bounded, its whole process group ended
/// with it.
fn helper_output(helper: &str, limit: Duration) -> Result<String> {
    static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let command = vendetta_credentials::TokenSource::Command {
        command: vec!["/bin/sh".into(), "-c".into(), helper.into()],
    };
    command
        .load_with_limits(&STOP, Instant::now() + limit, HELPER_OUTPUT)
        .context("The server's headers helper")
}

struct Session {
    name: String,
    url: String,
    address: Address,
    upstream: Upstream,
    headers: Vec<(String, String)>,
    store: Arc<Store>,
    /// The key of the admin's sign-in to the server, when its headers carry
    /// no `Authorization` of their own.
    oauth: Option<String>,
    /// The admin's access token sent now: never logged or sent back.
    bearer: Mutex<Option<String>>,
    /// Set once the sign-in failed: the connection ends with it.
    signed_out: std::sync::atomic::AtomicBool,
    id: Mutex<Option<String>>,
    version: Mutex<Option<String>>,
    client: Mutex<UnixStream>,
    /// Whether calls may carry their caller's header ([`takes_caller`]).
    takes_caller: bool,
}

fn error(id: &Value, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": message}})
}

impl Session {
    fn send(&self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        let _ = self.client.lock().unwrap().write_all(line.as_bytes());
    }

    /// The sign-in can't be used: the target hears only that the server
    /// would not start, and the connection ends, so its bridge tries again.
    /// Not logged: the picker says it, and a failed renewal is logged once.
    fn sign_in_failed(&self) {
        if !self
            .signed_out
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            let client = self.client.lock().unwrap();
            start_failed(&client, &self.name);
            let _ = client.shutdown(std::net::Shutdown::Both);
        }
    }

    /// The admin's token at the start, when the admin is signed in: a stale
    /// one renewed now. Err when that sign-in can't be used.
    fn sign_in(&self) -> Result<(), super::oauth::SignIn> {
        let Some(key) = &self.oauth else {
            return Ok(());
        };
        if !self.store.signed_in(key) {
            return Ok(());
        }
        let token = self.store.token(key, &self.url, None)?;
        *self.bearer.lock().unwrap() = Some(token);
        Ok(())
    }

    /// After a 401: a renewed token to try once more with, if there is one.
    fn renewed(&self) -> bool {
        let Some(key) = &self.oauth else {
            return false;
        };
        if !self.store.signed_in(key) {
            return false;
        }
        let refused = self.bearer.lock().unwrap().clone();
        match self.store.token(key, &self.url, refused.as_deref()) {
            Ok(token) => {
                *self.bearer.lock().unwrap() = Some(token);
                true
            }
            Err(_) => false,
        }
    }

    fn post(&self, body: &[u8], id: &Value, caller: Option<&str>) -> Result<u16> {
        let status = self.post_once(body, id, caller)?;
        if status != 401 {
            return Ok(status);
        }
        if self.renewed() {
            let status = self.post_once(body, id, caller)?;
            if status != 401 {
                return Ok(status);
            }
        }
        self.sign_in_failed();
        Ok(401)
    }

    /// One request, its answer relayed; a 401 is left to [`Self::post`].
    fn post_once(&self, body: &[u8], id: &Value, caller: Option<&str>) -> Result<u16> {
        let mut connection = self.upstream.connect()?;
        let mut head = format!(
            "POST {} HTTP/1.1\r\nhost: {}\r\ncontent-type: application/json\r\naccept: application/json, text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n",
            self.address.path,
            self.address.authority,
            body.len()
        );
        if let Some(session) = self.id.lock().unwrap().as_ref() {
            head.push_str(&format!("mcp-session-id: {session}\r\n"));
        }
        if let Some(version) = self.version.lock().unwrap().as_ref() {
            head.push_str(&format!("mcp-protocol-version: {version}\r\n"));
        }
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        if let Some(token) = self.bearer.lock().unwrap().as_ref() {
            head.push_str(&format!("authorization: Bearer {token}\r\n"));
        }
        if let Some(caller) = caller {
            head.push_str(&format!("{CALLER_HEADER}: {caller}\r\n"));
        }
        head.push_str("\r\n");
        connection.write_all(head.as_bytes())?;
        connection.write_all(body)?;
        connection.flush()?;
        let mut reader = BufReader::new(connection);
        let (status, _, headers) = read_response_head(&mut reader)?;
        let header = |name: &str| {
            headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| String::from_utf8_lossy(value).into_owned())
        };
        if let Some(session) = header("mcp-session-id")
            && !session.contains(['\r', '\n'])
        {
            *self.id.lock().unwrap() = Some(session);
        }
        // Left to `post`, which renews the sign-in once.
        if status == 401 {
            return Ok(401);
        }
        if status == 202 || (status == 200 && id.is_null()) {
            return Ok(status);
        }
        if !(200..300).contains(&status) {
            if !id.is_null() {
                self.send(&error(id, &format!("The server answered {status}")));
            }
            return Ok(status);
        }
        let chunked = header("transfer-encoding")
            .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
        let length = header("content-length").and_then(|value| value.trim().parse::<u64>().ok());
        let body: Box<dyn Read> = if chunked {
            Box::new(Chunked::new(reader))
        } else if let Some(length) = length {
            Box::new(reader.take(length))
        } else {
            Box::new(reader)
        };
        let mut body = BufReader::new(body.take(MAX_LINE as u64 * 4));
        let sse = header("content-type").is_some_and(|value| value.contains("text/event-stream"));
        if sse {
            let mut data = String::new();
            let mut line = String::new();
            loop {
                line.clear();
                if body.read_line(&mut line)? == 0 {
                    break;
                }
                let text = line.trim_end_matches(['\r', '\n']);
                if let Some(rest) = text.strip_prefix("data:") {
                    data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
                } else if text.is_empty() && !data.is_empty() {
                    self.relay(&data);
                    data.clear();
                }
            }
            if !data.is_empty() {
                self.relay(&data);
            }
        } else {
            let mut text = String::new();
            body.read_to_string(&mut text)?;
            self.relay(&text);
        }
        Ok(status)
    }

    /// One response body: a message or a batch, each sent on as a line.
    fn relay(&self, text: &str) {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let messages = match value {
            Value::Array(items) => items,
            other => vec![other],
        };
        for message in messages {
            if let Some(version) = message["result"]["protocolVersion"].as_str()
                && !version.contains(['\r', '\n'])
            {
                *self.version.lock().unwrap() = Some(version.to_owned());
            }
            self.send(&message);
        }
    }
}

fn http(
    stream: UnixStream,
    server: &Server,
    store: &Arc<Store>,
    started: &dyn Fn(Outcome),
) -> Result<()> {
    let url = server.definition["url"]
        .as_str()
        .context("An HTTP server names a url")?;
    let address = address(url)?;
    let upstream = Upstream::parse(&address.origin)?;
    let headers = match headers(&server.definition) {
        Ok(headers) => headers,
        Err(error) => {
            // Told as would not start, so the target's bridge waits before
            // it connects again instead of at once.
            started(Outcome::Failed);
            start_failed(&stream, &server.name);
            return Err(error);
        }
    };
    // Claude uses its own sign-in only when the headers carry none.
    let oauth = (!headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("authorization")))
    .then(|| super::oauth::key(&server.name, &server.definition));
    let session = Arc::new(Session {
        name: server.name.clone(),
        url: url.to_owned(),
        address,
        upstream,
        headers,
        store: store.clone(),
        oauth,
        bearer: Mutex::new(None),
        signed_out: std::sync::atomic::AtomicBool::new(false),
        id: Mutex::new(None),
        version: Mutex::new(None),
        client: Mutex::new(stream.try_clone()?),
        takes_caller: takes_caller(server),
    });
    if session.sign_in().is_err() {
        session.sign_in_failed();
        started(Outcome::SignIn);
        return Ok(());
    }
    let result = relay_http(&session, stream, started);
    if session.signed_out.load(std::sync::atomic::Ordering::SeqCst) {
        started(Outcome::SignIn);
    }
    result
}

fn relay_http(session: &Arc<Session>, stream: UnixStream, started: &dyn Fn(Outcome)) -> Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        ensure!(line.len() <= MAX_LINE, "A message over 4 MiB");
        let Ok(mut message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let caller = message
            .as_object_mut()
            .and_then(|fields| fields.remove(CALLER_FIELD))
            .and_then(|token| caller_value(&token))
            .filter(|_| session.takes_caller);
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let body = message.to_string().into_bytes();
        // The session starts with initialize, which the rest need.
        if message["method"] == "initialize" {
            match session.post(&body, &id, None) {
                Ok(status) if (200..300).contains(&status) => started(Outcome::Started),
                Ok(_) => {}
                Err(failure) => session.send(&error(
                    &id,
                    &format!("The server could not be reached: {failure:#}"),
                )),
            }
            continue;
        }
        let session = session.clone();
        let _ = thread::Builder::new()
            .name("mcp bridge post".into())
            .spawn(move || {
                if let Err(failure) = session.post(&body, &id, caller.as_deref())
                    && !id.is_null()
                {
                    session.send(&error(
                        &id,
                        &format!("The server could not be reached: {failure:#}"),
                    ));
                }
            });
    }
}

/// A chunked body, decoded.
struct Chunked<R> {
    inner: R,
    left: u64,
    done: bool,
}

impl<R: BufRead> Chunked<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            left: 0,
            done: false,
        }
    }
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.done {
            return Ok(0);
        }
        if self.left == 0 {
            let mut size = String::new();
            self.inner.read_line(&mut size)?;
            if size.trim().is_empty() {
                size.clear();
                self.inner.read_line(&mut size)?;
            }
            let hex = size.trim().split(';').next().unwrap_or("");
            self.left = u64::from_str_radix(hex, 16)
                .map_err(|_| std::io::Error::other("A bad chunk size"))?;
            if self.left == 0 {
                self.done = true;
                return Ok(0);
            }
        }
        let want = buffer.len().min(self.left as usize);
        let read = self.inner.read(&mut buffer[..want])?;
        if read == 0 {
            return Err(std::io::Error::other("The body ended inside a chunk"));
        }
        self.left -= read as u64;
        if self.left == 0 {
            let mut end = [0u8; 2];
            self.inner.read_exact(&mut end)?;
        }
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::super::inventory::State;
    use super::*;
    use std::io::{BufRead, BufReader};

    #[test]
    fn the_headers_helper_is_bounded_and_wins_over_headers() {
        let found = headers(&json!({
            "headers": {"X-A": "kept", "X-B": "replaced"},
            "headersHelper": r#"printf '{"x-b": "helper"}'"#,
        }))
        .unwrap();
        assert_eq!(
            found,
            [
                ("X-A".to_owned(), "kept".to_owned()),
                ("x-b".to_owned(), "helper".to_owned())
            ]
        );
        let started = Instant::now();
        assert!(
            headers_within(
                &json!({"headersHelper": "sleep 30"}),
                Duration::from_millis(300)
            )
            .is_err()
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(headers(&json!({"headersHelper": "exit 1"})).is_err());
    }

    #[test]
    fn a_failed_headers_helper_pauses_and_its_server_is_told_would_not_start() {
        let directory = tempfile::tempdir().unwrap();
        let runs = directory.path().join("runs");
        let helper = format!("echo run >> '{}'; exit 1", runs.display());
        let definition =
            json!({"type": "http", "url": "http://127.0.0.1:9/mcp", "headersHelper": helper});
        let ran = || std::fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
        assert!(headers(&definition).is_err());
        assert_eq!(ran(), 1);
        // Within its pause the helper is not run again, and the target hears
        // only that the server would not start.
        let store = Arc::new(Store::new(directory.path().join(".credentials.json")));
        let stand = server(Transport::Http, definition.clone());
        let (client, served) = UnixStream::pair().unwrap();
        let said = Mutex::new(Vec::new());
        assert!(
            serve(served, &stand, Path::new("/"), &store, &|outcome| {
                said.lock().unwrap().push(outcome)
            })
            .is_err()
        );
        assert_eq!(ran(), 1);
        assert_eq!(*said.lock().unwrap(), [Outcome::Failed]);
        let mut line = String::new();
        BufReader::new(client).read_line(&mut line).unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(message["method"], vendetta_protocol::MCP_START_FAILED);
        // Once the pause ends it runs again, and fails into a longer one.
        PAUSED
            .lock()
            .unwrap()
            .get_mut(helper.as_str())
            .unwrap()
            .until = Instant::now();
        assert!(headers(&definition).is_err());
        assert_eq!(ran(), 2);
        let pause = PAUSED.lock().unwrap();
        let pause = pause.get(helper.as_str()).unwrap();
        assert_eq!(pause.failures, 2);
        assert!(pause.until > Instant::now() + HELPER_PAUSE);
    }

    #[test]
    fn a_helpers_pause_doubles_up_to_its_limit() {
        assert_eq!(pause_after(1), HELPER_PAUSE);
        assert_eq!(pause_after(2), HELPER_PAUSE * 2);
        assert_eq!(pause_after(3), HELPER_PAUSE * 4);
        assert_eq!(pause_after(40), HELPER_PAUSE_MAX);
    }

    fn server(transport: Transport, definition: Value) -> Server {
        Server {
            name: "stand".into(),
            transport,
            source: "user".into(),
            state: State::Ok,
            reason: None,
            definition,
            root: None,
            hash: String::new(),
        }
    }

    #[test]
    fn a_server_that_would_not_start_says_only_that() {
        let directory = tempfile::tempdir().unwrap();
        let (client, served) = UnixStream::pair().unwrap();
        let stand = server(
            Transport::Stdio,
            json!({"command": "/nonexistent/stand-SECRET-PATH"}),
        );
        let said = std::sync::Mutex::new(None);
        let store = Arc::new(Store::new(directory.path().join(".credentials.json")));
        let error = serve(served, &stand, directory.path(), &store, &|outcome| {
            *said.lock().unwrap() = Some(outcome)
        })
        .unwrap_err();
        assert_eq!(*said.lock().unwrap(), Some(Outcome::Failed));
        assert!(
            format!("{error:#}").contains("start the server"),
            "{error:#}"
        );
        let mut line = String::new();
        BufReader::new(client).read_line(&mut line).unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(message["method"], vendetta_protocol::MCP_START_FAILED);
        assert_eq!(message["params"], json!({"server": "stand"}));
        assert!(
            !line.contains("SECRET"),
            "the cause reached the target: {line}"
        );
    }

    #[test]
    fn a_stdio_server_runs_with_its_environment_and_ends_with_the_client() {
        let directory = tempfile::tempdir().unwrap();
        let (client, served) = UnixStream::pair().unwrap();
        let definition = json!({
            "command": "/bin/sh",
            "args": ["-c", "while read line; do echo \"{\\\"echo\\\":\\\"$MARK\\\"}\"; done"],
            "env": {"MARK": "M1"},
        });
        let stand = server(Transport::Stdio, definition);
        let cwd = directory.path().to_path_buf();
        let store = Arc::new(Store::new(cwd.join(".credentials.json")));
        let handle = thread::spawn(move || serve(served, &stand, &cwd, &store, &|_| {}));
        let mut writer = client.try_clone().unwrap();
        writer
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n")
            .unwrap();
        let mut reader = BufReader::new(client.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), r#"{"echo":"M1"}"#);
        client.shutdown(std::net::Shutdown::Both).unwrap();
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn a_stdio_server_ending_before_it_answers_is_told_as_would_not_start() {
        let directory = tempfile::tempdir().unwrap();
        let (client, served) = UnixStream::pair().unwrap();
        let stand = server(
            Transport::Stdio,
            json!({"command": "/bin/sh", "args": ["-c", "read line; exit 1"]}),
        );
        let cwd = directory.path().to_path_buf();
        let store = Arc::new(Store::new(cwd.join(".credentials.json")));
        let said = Arc::new(Mutex::new(Vec::new()));
        let heard = said.clone();
        let handle = thread::spawn(move || {
            serve(served, &stand, &cwd, &store, &|outcome| {
                heard.lock().unwrap().push(outcome)
            })
        });
        let mut writer = client.try_clone().unwrap();
        writer
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\n")
            .unwrap();
        let mut line = String::new();
        BufReader::new(client).read_line(&mut line).unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(message["method"], vendetta_protocol::MCP_START_FAILED);
        assert!(handle.join().unwrap().is_err());
        assert_eq!(*said.lock().unwrap(), [Outcome::Started, Outcome::Failed]);
    }

    #[test]
    fn a_server_asking_for_a_sign_in_the_admin_has_not_is_told_as_would_not_start() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for stream in listener.incoming().take(1) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                    line.clear();
                }
                stream
                    .write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n")
                    .unwrap();
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(directory.path().join(".credentials.json")));
        let stand = server(
            Transport::Http,
            json!({"type": "http", "url": format!("http://127.0.0.1:{port}/mcp")}),
        );
        let (client, served) = UnixStream::pair().unwrap();
        let said = Arc::new(Mutex::new(Vec::new()));
        let heard = said.clone();
        let handle = thread::spawn(move || {
            serve(served, &stand, Path::new("/"), &store, &|outcome| {
                heard.lock().unwrap().push(outcome)
            })
        });
        let mut writer = client.try_clone().unwrap();
        writer
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n")
            .unwrap();
        let mut line = String::new();
        BufReader::new(client).read_line(&mut line).unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(message["method"], vendetta_protocol::MCP_START_FAILED);
        assert_eq!(message["params"], json!({"server": "stand"}));
        handle.join().unwrap().unwrap();
        assert_eq!(*said.lock().unwrap(), [Outcome::SignIn]);
    }

    #[test]
    fn only_an_http_server_on_this_computer_takes_the_caller() {
        let http = |url: &str| server(Transport::Http, json!({"type": "http", "url": url}));
        for url in [
            "http://127.0.0.1:8931/mcp",
            "http://localhost:1/mcp",
            "http://[::1]:2/",
            "https://localhost",
        ] {
            assert!(takes_caller(&http(url)), "{url}");
        }
        for url in ["https://example.com/mcp", "https://127.0.0.1.example.com/"] {
            assert!(!takes_caller(&http(url)), "{url}");
        }
        let stdio = server(Transport::Stdio, json!({"command": "/bin/true"}));
        assert!(!takes_caller(&stdio));
        assert_eq!(
            caller_value(&json!("vc1.a-b.c_d")).as_deref(),
            Some("vc1.a-b.c_d")
        );
        for bad in [json!("vc1.a\r\nx: y"), json!(""), json!(7), json!("a b")] {
            assert_eq!(caller_value(&bad), None, "{bad}");
        }
    }

    #[test]
    fn an_http_server_gets_the_admins_headers_and_its_session() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let record = seen.clone();
        thread::spawn(move || {
            for (index, stream) in listener.incoming().take(2).enumerate() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    head.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                head.push_str(&String::from_utf8_lossy(&body));
                record.lock().unwrap().push(head);
                let reply = if index == 0 {
                    let body =
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nmcp-session-id: S1\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    let event = "{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[]}}";
                    let chunk = format!("data: {event}\n\n");
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{chunk}\r\n0\r\n\r\n",
                        chunk.len()
                    )
                };
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        let stand = server(
            Transport::Http,
            json!({"type": "http", "url": format!("http://127.0.0.1:{port}/mcp"),
                   "headers": {"Authorization": "Bearer ADMIN", "X-Vendetta-Caller": "vc1.admin.x"}}),
        );
        let (client, served) = UnixStream::pair().unwrap();
        let store = Arc::new(Store::new("/nonexistent/.credentials.json".into()));
        thread::spawn(move || serve(served, &stand, Path::new("/"), &store, &|_| {}));
        let mut writer = client.try_clone().unwrap();
        let mut reader = BufReader::new(client.try_clone().unwrap());
        writer
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n")
            .unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("2025-06-18"), "{line}");
        writer
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"vendetta/caller\":\"vc1.agent.tag\"}\n",
            )
            .unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("\"tools\":[]"), "{line}");
        let heads = seen.lock().unwrap().clone();
        assert!(
            heads[0].contains("Authorization: Bearer ADMIN"),
            "{}",
            heads[0]
        );
        assert!(heads[1].contains("mcp-session-id: S1"), "{}", heads[1]);
        // Whom a call is for is the gateway's per call, never the admin's header,
        // and the field is taken off the message.
        assert!(!heads[0].contains("vc1.admin"), "{}", heads[0]);
        assert!(!heads[0].contains("X-Vendetta-Caller"), "{}", heads[0]);
        assert!(
            heads[1].contains("X-Vendetta-Caller: vc1.agent.tag\r\n"),
            "{}",
            heads[1]
        );
        assert!(!heads[1].contains("vendetta/caller"), "{}", heads[1]);
        assert!(
            heads[1].contains("mcp-protocol-version: 2025-06-18"),
            "{}",
            heads[1]
        );
    }
}
