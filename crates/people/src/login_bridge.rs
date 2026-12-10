//! The Codex and Antigravity logins for this worker's own agents while they
//! take the coordinator's (#298, #299): both CLIs speak HTTP over TCP only,
//! so the worker serves one loopback port that pipes each connection to the
//! host's `codex.sock` or `agy.sock` (`base::proxies`), and on to the
//! coordinator's proxy. Each CLI runs on a placeholder, a key of this port,
//! which every connection's first request must carry, and which names the
//! socket: another local account reaching the port gets nothing. Codex takes
//! its key as a personal access token; agy reads its from its token file
//! (`agy_slot`), written only where no login of its own is. Neither side
//! holds a token. In a sandbox the sandbox's worker serves it the same way,
//! piping to the sockets its link serves (`claude_proxy::LINK`) for the
//! logins its project is granted (#342, #350).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::Mutex,
    thread,
    time::Duration,
};

/// Codex reads an `at-` access token as a personal access token, checked
/// once with `whoami`, which the proxy answers.
const CODEX_PREFIX: &str = "at-vendetta-";
/// agy's placeholder, in its token file.
pub(crate) const AGY_PREFIX: &str = "vendetta-agy-";
const FILE: &str = "login-bridge.json";
/// The most a connection's first request head may be.
const MAX_HEAD: usize = 64 * 1024;
/// How long that head may take.
const HEAD_TIME: Duration = Duration::from_secs(10);

fn file() -> PathBuf {
    vendetta_protocol::state_directory()
        .join("coordinator")
        .join(FILE)
}

fn kept() -> Option<Bridge> {
    std::fs::read(file())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Bridge>(&bytes).ok())
        .filter(|bridge| {
            bridge.port != 0
                && bridge.codex_key.starts_with(CODEX_PREFIX)
                && bridge.agy_key.starts_with(AGY_PREFIX)
        })
}

fn new_key(prefix: &str) -> Result<String> {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("No randomness for the login bridge's key"))?;
    Ok(format!(
        "{prefix}{}",
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ))
}

vendetta_instance::instance_local! {
    /// The bridge this worker serves, started once: on the port it kept when it
    /// is free, else a new one.
    static SERVING: Mutex<Option<Bridge>> = Mutex::new(None);
}

/// The bridge agents launch with. In the worker, started if it is not
/// yet; elsewhere, what the worker kept.
pub fn ensure() -> Option<Bridge> {
    if !vendetta_base::in_worker() {
        return kept();
    }
    let mut serving = SERVING.lock().unwrap();
    if serving.is_none() {
        match start(kept()) {
            Ok(bridge) => *serving = Some(bridge),
            Err(error) => eprintln!("Login bridge: {error:#}"),
        }
    }
    serving.clone()
}

fn start(kept: Option<Bridge>) -> Result<Bridge> {
    let listener = kept
        .as_ref()
        .and_then(|bridge| TcpListener::bind((Ipv4Addr::LOCALHOST, bridge.port)).ok())
        .map_or_else(|| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)), Ok)
        .context("Bind the login bridge on loopback")?;
    let port = listener.local_addr()?.port();
    let bridge = match kept {
        Some(kept) => Bridge { port, ..kept },
        None => Bridge {
            port,
            codex_key: new_key(CODEX_PREFIX)?,
            agy_key: new_key(AGY_PREFIX)?,
        },
    };
    if self::kept().as_ref() != Some(&bridge) {
        vendetta_protocol::write_private(&file(), &serde_json::to_vec(&bridge)?)
            .context("Keep the login bridge")?;
    }
    let keys = [
        (
            format!("Bearer {}", bridge.codex_key),
            vendetta_base::proxies::CODEX_SOCKET,
        ),
        (
            format!("Bearer {}", bridge.agy_key),
            vendetta_base::proxies::AGY_SOCKET,
        ),
    ];
    vendetta_instance::Builder::new()
        .name("login bridge".into())
        .spawn(move || accept(&listener, &keys))
        .context("Start the login bridge")?;
    Ok(bridge)
}

fn accept(listener: &TcpListener, keys: &[(String, &'static str); 2]) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        let keys = keys.clone();
        let _ = vendetta_instance::Builder::new()
            .name("login bridge conn".into())
            .spawn(move || {
                if let Err(error) = serve(stream, &keys) {
                    eprintln!("Login bridge: {error:#}");
                }
            });
    }
}

/// The value of header `name` in a request head, the first one.
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.split("\r\n").skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then_some(value.trim())
    })
}

/// Whether a request head carries `expected`, compared in constant time.
pub fn admitted(head: &str, expected: &str) -> bool {
    header(head, "authorization").is_some_and(|given| {
        given.len() == expected.len()
            && given
                .bytes()
                .zip(expected.bytes())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0
    })
}

fn answer(mut stream: TcpStream, status: &str, message: &str) {
    let body =
        serde_json::json!({"error": {"type": "vendetta_proxy", "message": message}}).to_string();
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.shutdown(Shutdown::Both);
}

fn serve(mut stream: TcpStream, keys: &[(String, &'static str); 2]) -> Result<()> {
    stream.set_read_timeout(Some(HEAD_TIME))?;
    let (mut head, mut buffer) = (Vec::new(), [0u8; 8192]);
    let end = loop {
        if let Some(at) = head.windows(4).position(|four| four == b"\r\n\r\n") {
            break at;
        }
        anyhow::ensure!(head.len() < MAX_HEAD, "a request head too large");
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        head.extend_from_slice(&buffer[..read]);
    };
    let text = String::from_utf8_lossy(&head[..end]);
    let Some(socket) = keys
        .iter()
        .find(|(expected, _)| admitted(&text, expected))
        .map(|(_, socket)| *socket)
    else {
        answer(
            stream,
            "403 Forbidden",
            "Vendetta's login bridge takes only the agents this worker started",
        );
        return Ok(());
    };
    let path = sockets().join(socket);
    let Ok(upstream) = UnixStream::connect(&path) else {
        answer(
            stream,
            "503 Service Unavailable",
            "Vendetta: this login comes from the coordinator, which does not serve it now",
        );
        return Ok(());
    };
    stream.set_read_timeout(None)?;
    let mut to_proxy = upstream.try_clone()?;
    to_proxy.write_all(&head)?;
    let mut from_client = stream.try_clone()?;
    let pump = vendetta_instance::Builder::new()
        .name("login bridge up".into())
        .spawn(move || {
            let _ = std::io::copy(&mut from_client, &mut to_proxy);
            let _ = to_proxy.shutdown(Shutdown::Write);
        })?;
    let mut from_proxy = upstream;
    let _ = std::io::copy(&mut from_proxy, &mut stream);
    let _ = stream.shutdown(Shutdown::Both);
    let _ = pump.join();
    Ok(())
}

/// Where the login sockets are: the link's folder in a sandbox, else the
/// host's mirror of the coordinator's.
pub fn sockets() -> PathBuf {
    if vendetta_base::settings::sandboxes::inside() {
        PathBuf::from(vendetta_base::proxies::LINK)
    } else {
        vendetta_base::proxies::dir()
    }
}

/// agy's token file, where it keeps a login without a keyring and where
/// it reads one with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE`.
pub(crate) fn agy_slot() -> PathBuf {
    PathBuf::from(vendetta_protocol::dirs::var_os("HOME").unwrap_or_default())
        .join(".gemini/antigravity-cli/antigravity-oauth-token")
}

/// The access token in agy's token file, if it holds one.
fn slot_token(bytes: &[u8]) -> Option<String> {
    serde_json::from_slice::<serde_json::Value>(bytes).ok()?["token"]["access_token"]
        .as_str()
        .map(str::to_owned)
}

/// agy's stored login holding `key`, a token that never expires, which agy
/// then sends to the bridge; never anyone's credential.
fn placeholder(key: &str) -> Vec<u8> {
    serde_json::json!({
        "auth_method": "consumer",
        "token": {"access_token": key, "token_type": "Bearer", "expiry": "2099-01-01T00:00:00Z"},
    })
    .to_string()
    .into_bytes()
}

/// Puts `key` in agy's token file when it holds no login, or a placeholder;
/// whether agy will read the key. A login of the host's own stays, and agy
/// then runs on it.
pub(crate) fn place_agy(key: &str) -> bool {
    let path = agy_slot();
    match std::fs::read(&path) {
        Ok(bytes) => match slot_token(&bytes) {
            Some(token) if token == key => true,
            // An earlier key of this worker's.
            Some(token) if token.starts_with(AGY_PREFIX) => write_slot(&path, key),
            // The host's own login, or what agy wrote that is not read here.
            Some(_) => false,
            None if bytes.iter().all(u8::is_ascii_whitespace) => write_slot(&path, key),
            None => false,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => write_slot(&path, key),
        Err(_) => false,
    }
}

fn write_slot(path: &std::path::Path, key: &str) -> bool {
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .map_err(anyhow::Error::from)
        .and_then(|()| vendetta_protocol::write_private(path, &placeholder(key)));
    if let Err(error) = &written {
        eprintln!("Login bridge: agy's placeholder: {error:#}");
    }
    written.is_ok()
}

/// Takes a placeholder out of agy's token file, so agy run by hand signs in
/// again; a login there stays.
pub fn clear_agy() {
    let path = agy_slot();
    if std::fs::read(&path)
        .ok()
        .and_then(|bytes| slot_token(&bytes))
        .is_some_and(|token| token.starts_with(AGY_PREFIX))
    {
        let _ = std::fs::remove_file(&path);
    }
}

/// The port and the keys, kept so agents started before a restart keep them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bridge {
    pub port: u16,
    pub codex_key: String,
    pub agy_key: String,
}

impl Bridge {
    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

/// Where Codex's base URLs point under the bridge's origin, as the Claude
/// proxy's Codex side serves them (`plugins/claude-proxy/src/codex`).
const CODEX_AUTHAPI_PATH: &str = "/authapi";
const CODEX_OPENAI_PATH: &str = "/backend-api/codex";
const CODEX_CHATGPT_PATH: &str = "/backend-api/";

/// The variables that give Codex the login behind `bridge`: its key as a
/// personal access token, which only the bridge takes, and where Codex
/// checks it. Neither is a credential of the owner's.
pub(crate) fn codex_login_environment(bridge: &Bridge) -> Vec<String> {
    vec![
        format!("CODEX_ACCESS_TOKEN={}", bridge.codex_key),
        format!(
            "CODEX_AUTHAPI_BASE_URL={}{}",
            bridge.origin(),
            CODEX_AUTHAPI_PATH
        ),
    ]
}

/// Codex's base URLs on `bridge`, which it reads only from its config:
/// `-c` overrides at launch, never kept in its own config.
pub(crate) fn codex_login_arguments(bridge: &Bridge) -> Vec<String> {
    let origin = bridge.origin();
    vec![
        "-c".into(),
        format!("openai_base_url=\"{origin}{}\"", CODEX_OPENAI_PATH),
        "-c".into(),
        format!("chatgpt_base_url=\"{origin}{}\"", CODEX_CHATGPT_PATH),
    ]
}

/// Where agy's user info goes under the bridge's origin, as the Claude
/// proxy's Antigravity side serves it (`plugins/claude-proxy/src/agy`).
const AGY_USERINFO_PATH: &str = "/userinfo";

/// The variables that send agy to the login behind `bridge`: Cloud Code and
/// its user info there, and its login read from its token file, which holds
/// the bridge's key (`login_bridge::place_agy`), not the keyring.
pub(crate) fn agy_login_environment(bridge: &Bridge) -> Vec<String> {
    let origin = bridge.origin();
    vec![
        format!("CLOUD_CODE_URL={origin}"),
        format!("USER_INFO_OVERRIDE_URL={origin}{AGY_USERINFO_PATH}"),
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_keys_get_through() {
        let expected = "Bearer at-vendetta-abc";
        let head = |auth: &str| format!("GET /x HTTP/1.1\r\nHost: h\r\nAuthorization: {auth}");
        assert!(admitted(&head("Bearer at-vendetta-abc"), expected));
        assert!(!admitted(&head("Bearer at-vendetta-abd"), expected));
        assert!(!admitted(&head("Bearer at-vendetta-ab"), expected));
        assert!(!admitted("GET /x HTTP/1.1\r\nHost: h", expected));
        assert!(new_key(CODEX_PREFIX).unwrap().starts_with(CODEX_PREFIX));
        assert_ne!(new_key(AGY_PREFIX).unwrap(), new_key(AGY_PREFIX).unwrap());
    }

    #[test]
    fn agys_placeholder_never_takes_a_logins_place() {
        let placed = placeholder("vendetta-agy-1");
        assert_eq!(slot_token(&placed).as_deref(), Some("vendetta-agy-1"));
        let login = br#"{"token":{"access_token":"ya29.own"},"auth_method":"consumer"}"#;
        assert_eq!(slot_token(login).as_deref(), Some("ya29.own"));
        assert!(slot_token(b"not json").is_none());
    }
}
