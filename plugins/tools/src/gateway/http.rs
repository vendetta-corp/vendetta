//! The streamable-HTTP MCP client: one connection from the gateway's
//! upstream session, served as the admin to an HTTP server with the headers
//! its references name and, when the owner signed in to it (`mcp login`), its
//! bearer token (`oauth`). Lines are JSON-RPC messages; the definition, the
//! references' values and the token never cross the socket.
use super::{
    oauth::{self, Tokens},
    upstream::Server,
    vault::{Vault, VaultError},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    sync::{Arc, Mutex},
    thread,
};
use vendetta_library::mcp::{ServerUrl, header_safe, server_url};
use vendetta_socket_proxy::http::{Upstream, read_response_head};

/// The largest message either way.
pub const MAX_LINE: usize = 4 * 1024 * 1024;
/// The header naming the agent a call is for (docs/dev/plans/secrets.md,
/// "Filling a page"): only the gateway's verified caller sets it, never the
/// admin's headers.
pub const CALLER_HEADER: &str = vendetta_library::mcp::CALLER_HEADER;
/// The member of a line from the gateway that carries a call's caller token;
/// taken off before the message goes on.
pub const CALLER_FIELD: &str = "vendetta/caller";

/// How a connection to a server went, for `mcp list`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Started,
    /// It would not start; the cause is in this plugin's log.
    Failed,
    /// It asks for a sign-in the owner hasn't made, or that ran out:
    /// `vendetta mcp login NAME`.
    SignIn,
    /// It refused the secret it was given: the sign-in's, a header's or the URL's.
    Refused,
    /// A header's reference waits for the owner: `vendetta secret confirm`.
    Confirm,
}

impl From<oauth::SignIn> for Outcome {
    fn from(why: oauth::SignIn) -> Self {
        match why {
            oauth::SignIn::Missing => Self::SignIn,
            oauth::SignIn::Refused => Self::Refused,
            oauth::SignIn::Failed => Self::Failed,
        }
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

/// Whether a server is sent the caller header: the owner marked it, and it
/// is on this host or the tailnet (the add refused any other).
pub fn takes_caller(server: &Server) -> bool {
    server.caller && vendetta_library::mcp::caller_host(&server.url)
}

struct Session {
    name: String,
    url: String,
    address: ServerUrl,
    upstream: Upstream,
    headers: Vec<(String, String)>,
    tokens: Arc<Tokens>,
    /// The owner signed in to the server (`mcp login`) and its headers carry
    /// no `Authorization` of their own.
    oauth: bool,
    /// Its headers or its URL carry a secret of the owner's.
    keyed: bool,
    /// The admin's access token sent now: never logged or sent back.
    bearer: Mutex<Option<String>>,
    /// Set once the server can't be used with what it is given: the
    /// connection ends with it.
    ended: Mutex<Option<Outcome>>,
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

    /// A request that got no answer: the agent hears only that, the owner's
    /// log why (the addresses and names it tried stay off the agent's side).
    fn unreachable(&self, id: &Value, failure: &anyhow::Error) {
        eprintln!(
            "vendetta-library: {} could not be reached: {failure:#}",
            self.name
        );
        self.send(&error(
            id,
            &format!(
                "The MCP server {} could not be reached; the owner's log says why",
                self.name
            ),
        ));
    }

    /// The sign-in or the headers can't be used: the target hears only that
    /// the server would not start, and the connection ends, so its bridge
    /// tries again. Not logged: `mcp list` says it, and a failed renewal is
    /// logged once.
    fn end(&self, why: Outcome) {
        {
            let mut ended = self.ended.lock().unwrap();
            if ended.is_some() {
                return;
            }
            *ended = Some(why);
        }
        let client = self.client.lock().unwrap();
        start_failed(&client, &self.name);
        let _ = client.shutdown(std::net::Shutdown::Both);
    }

    /// The owner's token at the start, when they signed in: a stale one
    /// renewed now. Err when that sign-in can't be used.
    fn sign_in(&self) -> Result<(), oauth::SignIn> {
        if !self.oauth {
            return Ok(());
        }
        let token = self.tokens.token(&self.name, &self.url, None)?;
        *self.bearer.lock().unwrap() = Some(token);
        Ok(())
    }

    /// After a 401: a renewed token to try once more with, or how the
    /// connection ends with none.
    fn renewed(&self) -> Result<(), Outcome> {
        if !self.oauth {
            // With no secret sent there was none to refuse: it asks for a sign-in.
            return Err(if self.keyed {
                Outcome::Refused
            } else {
                Outcome::SignIn
            });
        }
        let refused = self.bearer.lock().unwrap().clone();
        let token = self
            .tokens
            .token(&self.name, &self.url, refused.as_deref())?;
        *self.bearer.lock().unwrap() = Some(token);
        Ok(())
    }

    fn post(&self, body: &[u8], id: &Value, caller: Option<&str>) -> Result<u16> {
        let status = self.post_once(body, id, caller)?;
        if status != 401 {
            return Ok(status);
        }
        let why = match self.renewed() {
            Ok(()) => {
                let status = self.post_once(body, id, caller)?;
                if status != 401 {
                    return Ok(status);
                }
                Outcome::Refused
            }
            Err(why) => why,
        };
        self.end(why);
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
            // A token is sent only as one header line; the words name no value.
            ensure!(
                header_safe(token),
                "{}'s access token holds a line break or a control character",
                self.name
            );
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
            && header_safe(&session)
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
                && header_safe(version)
            {
                *self.version.lock().unwrap() = Some(version.to_owned());
            }
            self.send(&message);
        }
    }
}

/// The headers of `server` with each reference read through `vault`.
fn headers(server: &Server, vault: &dyn Vault) -> Result<Vec<(String, String)>, VaultError> {
    server
        .headers
        .iter()
        .map(|(name, value)| {
            let value = match vendetta_library::mcp::pieces(value) {
                Some(pieces) => {
                    let mut text = String::new();
                    for piece in pieces {
                        match piece {
                            vendetta_library::mcp::Piece::Text(literal) => text.push_str(literal),
                            vendetta_library::mcp::Piece::Reference(reference) => {
                                text.push_str(&vault.resolve(reference)?);
                            }
                        }
                    }
                    text
                }
                None => value.clone(),
            };
            // A value is sent only as one header line; the words name no value.
            let name_ok = !name.is_empty()
                && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                && !name.eq_ignore_ascii_case(CALLER_HEADER);
            if !header_safe(&value) || !name_ok {
                return Err(VaultError::Failed(format!(
                    "the {name} header's value holds a line break or a control character, or the header is Vendetta's own"
                )));
            }
            Ok((name.clone(), value))
        })
        .collect()
}

/// Where a server's requests go, by the one parser `mcp add` used: plain
/// http only to this machine or the tailnet.
fn upstream(url: &str) -> Result<(ServerUrl, Upstream)> {
    let address = server_url(url)?;
    let upstream = Upstream::new(address.host.clone(), address.port, address.tls);
    Ok((address, upstream))
}

/// Serves one upstream connection until it ends. `started` hears how the
/// start went, for `mcp list`.
pub fn serve(
    stream: UnixStream,
    server: &Server,
    vault: &dyn Vault,
    tokens: &Arc<Tokens>,
    started: &dyn Fn(Outcome),
) -> Result<()> {
    let (address, upstream) = upstream(&server.url)?;
    let headers = match headers(server, vault) {
        Ok(headers) => headers,
        Err(error) => {
            // Told as would not start, so the target's bridge waits before
            // it connects again instead of at once.
            started(if error == VaultError::NeedsConfirm {
                Outcome::Confirm
            } else {
                Outcome::Failed
            });
            start_failed(&stream, &server.name);
            return Err(anyhow::anyhow!("{}'s headers: {error}", server.name));
        }
    };
    let oauth = server.oauth
        && !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("authorization"));
    let keyed = vendetta_library::mcp::url_keyed(&server.url)
        || server
            .headers
            .iter()
            .any(|(_, value)| !vendetta_library::mcp::references_in(value).is_empty());
    let session = Arc::new(Session {
        name: server.name.clone(),
        url: server.url.clone(),
        address,
        upstream,
        headers,
        tokens: tokens.clone(),
        oauth,
        keyed,
        bearer: Mutex::new(None),
        ended: Mutex::new(None),
        id: Mutex::new(None),
        version: Mutex::new(None),
        client: Mutex::new(stream.try_clone()?),
        takes_caller: takes_caller(server),
    });
    if let Err(why) = session.sign_in() {
        started(why.into());
        session.end(why.into());
        return Ok(());
    }
    let result = relay_http(&session, stream, started);
    let ended = *session.ended.lock().unwrap();
    if let Some(why) = ended {
        started(why);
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
                // `post` ended the connection, and `serve` says why.
                Ok(401) => {}
                Ok(_) => started(Outcome::Failed),
                Err(failure) => {
                    started(Outcome::Failed);
                    session.unreachable(&id, &failure);
                }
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
                    session.unreachable(&id, &failure);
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

/// The longest chunk-size line: a size and its extensions.
const MAX_SIZE_LINE: u64 = 1024;

impl<R: BufRead> Chunked<R> {
    /// One chunk-size line, read up to [`MAX_SIZE_LINE`] bytes: a server
    /// sending an endless one is cut off.
    fn size_line(&mut self) -> std::io::Result<String> {
        let mut line = String::new();
        (&mut self.inner).take(MAX_SIZE_LINE).read_line(&mut line)?;
        if !line.ends_with('\n') && line.len() as u64 >= MAX_SIZE_LINE {
            return Err(std::io::Error::other("A chunk size line too long"));
        }
        Ok(line)
    }
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.done {
            return Ok(0);
        }
        if self.left == 0 {
            let mut size = self.size_line()?;
            if size.trim().is_empty() {
                size = self.size_line()?;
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
mod chunked_tests {
    use super::*;

    #[test]
    fn chunks_are_read_and_an_endless_size_line_is_cut_off() {
        let body = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let mut text = String::new();
        Chunked::new(&body[..]).read_to_string(&mut text).unwrap();
        assert_eq!(text, "hello world");
        let endless = std::io::BufReader::new(std::io::repeat(b'0'));
        let mut sink = Vec::new();
        assert!(Chunked::new(endless).read_to_end(&mut sink).is_err());
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;
    use crate::gateway::vault::fake::Fake;

    #[test]
    fn each_reference_in_a_header_is_read_when_the_call_is_made() {
        let vault = Fake::default();
        vault.put("pass://Homelab/Brave/token", "T-1");
        vault.put("local://Library/a/user", "ana");
        let server = Server {
            name: "brave".into(),
            url: "https://x.test/mcp".into(),
            headers: vec![
                (
                    "Authorization".into(),
                    "Bearer {pass://Homelab/Brave/token}".into(),
                ),
                (
                    "X-User".into(),
                    "{local://Library/a/user}:{local://Library/a/user}".into(),
                ),
                ("Accept".into(), "text/event-stream".into()),
            ],
            oauth: false,
            caller: false,
            hash: String::new(),
        };
        let made = headers(&server, &vault).unwrap();
        assert_eq!(made[0].1, "Bearer T-1");
        assert_eq!(made[1].1, "ana:ana");
        assert_eq!(made[2].1, "text/event-stream");
        vault
            .pending
            .lock()
            .unwrap()
            .push("pass://Homelab/Brave/token".into());
        assert_eq!(
            headers(&server, &vault).unwrap_err(),
            VaultError::NeedsConfirm
        );
    }
}

#[cfg(test)]
mod caller_tests {
    use super::*;
    use vendetta_library::entries::McpEntry;

    fn server(url: &str, caller: bool) -> Server {
        Server::of(&McpEntry {
            name: "s".into(),
            url: url.into(),
            headers: Default::default(),
            oauth: false,
            client: None,
            caller,
            installed_ms: 0,
        })
    }

    #[test]
    fn the_caller_goes_only_to_a_flagged_server_on_this_machine_or_the_tailnet() {
        assert!(
            !takes_caller(&server("http://127.0.0.1:1/mcp", false)),
            "loopback with no flag"
        );
        assert!(takes_caller(&server("http://127.0.0.1:1/mcp", true)));
        assert!(takes_caller(&server("http://100.100.1.1:1/mcp", true)));
        assert!(
            !takes_caller(&server("https://mcp.example.com/mcp", true)),
            "a public host"
        );
        assert_ne!(
            server("http://127.0.0.1:1/mcp", false).hash,
            server("http://127.0.0.1:1/mcp", true).hash,
            "the flag changes the definition"
        );
    }
}

#[cfg(test)]
mod send_tests {
    use super::*;
    use crate::gateway::vault::fake::Fake;

    /// The gateway reaches exactly the servers `mcp add` takes.
    #[test]
    fn the_gateway_takes_what_mcp_add_takes() {
        for url in [
            "http://100.64.0.1:47865/mcp",
            "http://[fd7a:115c:a1e0::1]:47865/mcp",
            "http://arch.tail1234.ts.net/mcp",
            "http://127.0.0.1:1/mcp",
            "https://mcp.example.com/mcp",
            "http://mcp.example.com/mcp",
            "http://127.evil.com/mcp",
            "http://[::1].evil.com/mcp",
        ] {
            let added = vendetta_library::mcp::entry("a", url, Default::default()).is_ok();
            assert_eq!(upstream(url).is_ok(), added, "{url}");
        }
        let (address, upstream) = upstream("http://100.64.0.1:47865/mcp?x=1").unwrap();
        assert_eq!(
            (upstream.host.as_str(), upstream.port),
            ("100.64.0.1", 47865)
        );
        assert!(upstream.tls.is_none());
        assert_eq!(address.path, "/mcp?x=1");
    }

    /// A resolved value that would end its header line is never sent.
    #[test]
    fn a_resolved_value_with_a_line_break_is_refused() {
        let vault = Fake::default();
        vault.put("local://Library/a/key", "good");
        vault.put("local://Library/a/bad", "x\r\nX-Evil: 1");
        let server = |value: &str| Server {
            name: "a".into(),
            url: "https://mcp.example.com/mcp".into(),
            headers: vec![("Authorization".into(), value.into())],
            oauth: false,
            caller: false,
            hash: String::new(),
        };
        assert_eq!(
            headers(&server("Bearer {local://Library/a/key}"), &vault).unwrap(),
            [("Authorization".to_owned(), "Bearer good".to_owned())]
        );
        assert!(headers(&server("Bearer {local://Library/a/bad}"), &vault).is_err());
        assert!(headers(&server("local://Library/a/bad"), &vault).is_err());
        let mut caller = server("local://Library/a/key");
        caller.headers[0].0 = "x-vendetta-caller".into();
        assert!(headers(&caller, &vault).is_err());
    }
}

#[cfg(test)]
mod failure_tests {
    use super::*;
    use crate::gateway::vault::fake::Fake;
    use std::io::BufRead;

    /// An initialize that reaches no server marks the start failed, and the
    /// agent hears no address of it.
    #[test]
    fn an_unreachable_server_fails_its_start_and_names_no_address() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let server = Server {
            name: "gone".into(),
            url: format!("http://127.0.0.1:{port}/mcp"),
            headers: Vec::new(),
            oauth: false,
            caller: false,
            hash: String::new(),
        };
        let (ours, theirs) = UnixStream::pair().unwrap();
        let outcomes: Arc<Mutex<Vec<Outcome>>> = Arc::default();
        let heard = outcomes.clone();
        let vault: Arc<Fake> = Arc::default();
        let tokens = Arc::new(Tokens::new(vault.clone(), "local://Library"));
        let serving = std::thread::spawn(move || {
            serve(theirs, &server, &*vault, &tokens, &|outcome| {
                heard.lock().unwrap().push(outcome)
            })
        });
        (&ours)
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n")
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(&ours).read_line(&mut line).unwrap();
        ours.shutdown(std::net::Shutdown::Both).unwrap();
        let _ = serving.join();
        assert!(line.contains("could not be reached"), "{line}");
        assert!(
            !line.contains("127.0.0.1") && !line.contains(&port.to_string()),
            "{line}"
        );
        assert_eq!(*outcomes.lock().unwrap(), vec![Outcome::Failed]);
    }

    /// A 401 from a server sent no secret asks for a sign-in; one sent a
    /// secret, in a header or its URL, refused it.
    #[test]
    fn a_401_asks_for_a_sign_in_or_refuses_the_secret_sent() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let mut length = 0;
                while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length: ")
                    {
                        length = value.trim().parse().unwrap_or(0);
                    }
                    line.clear();
                }
                let mut body = vec![0u8; length];
                let _ = std::io::Read::read_exact(&mut reader, &mut body);
                let _ = stream.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                );
            }
        });
        let plain = ("Accept", "text/event-stream");
        let secret = ("Authorization", "Bearer {local://Library/fixed/key}");
        for (header, query, outcome) in [
            (plain, "", Outcome::SignIn),
            (secret, "", Outcome::Refused),
            (plain, "?api_key=hunter2", Outcome::Refused),
        ] {
            let server = Server {
                name: "fixed".into(),
                url: format!("http://127.0.0.1:{port}/mcp{query}"),
                headers: vec![(header.0.into(), header.1.into())],
                oauth: false,
                caller: false,
                hash: String::new(),
            };
            let (ours, theirs) = UnixStream::pair().unwrap();
            let outcomes: Arc<Mutex<Vec<Outcome>>> = Arc::default();
            let heard = outcomes.clone();
            let vault: Arc<Fake> = Arc::default();
            vault.put("local://Library/fixed/key", "x");
            let tokens = Arc::new(Tokens::new(vault.clone(), "local://Library"));
            let serving = std::thread::spawn(move || {
                serve(theirs, &server, &*vault, &tokens, &|outcome| {
                    heard.lock().unwrap().push(outcome)
                })
            });
            (&ours)
                .write_all(
                    b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
                )
                .unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&ours).read_line(&mut line).unwrap();
            // The serving end closed it: macOS then refuses a shutdown here.
            let _ = ours.shutdown(std::net::Shutdown::Both);
            let _ = serving.join();
            assert_eq!(
                *outcomes.lock().unwrap(),
                vec![outcome],
                "{header:?} {query}"
            );
        }
    }
}
