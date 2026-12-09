//! The Codex login for this worker's own agents while they take the
//! coordinator's (#298): Codex speaks HTTP over TCP only, so the worker
//! serves one loopback port that pipes each connection to the host's
//! `codex.sock` (`worker::proxies`), and on to the coordinator's proxy.
//! Codex runs on a placeholder personal access token, this port's key,
//! which every connection's first request must carry: another local
//! account reaching the port gets nothing. Neither side holds a token.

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

/// The placeholder's prefix: Codex reads an `at-` access token as a
/// personal access token, checked once with `whoami`, which the proxy answers.
const PREFIX: &str = "at-vendetta-";
const FILE: &str = "codex-bridge.json";
/// The most a connection's first request head may be.
const MAX_HEAD: usize = 64 * 1024;
/// How long that head may take.
const HEAD_TIME: Duration = Duration::from_secs(10);

/// The port and the key, kept so agents started before a restart keep both.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bridge {
    pub port: u16,
    pub key: String,
}

impl Bridge {
    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

fn file() -> PathBuf {
    vendetta_protocol::state_directory()
        .join("coordinator")
        .join(FILE)
}

fn kept() -> Option<Bridge> {
    std::fs::read(file())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Bridge>(&bytes).ok())
        .filter(|bridge| bridge.port != 0 && bridge.key.starts_with(PREFIX))
}

fn new_key() -> Result<String> {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("No randomness for the Codex bridge's key"))?;
    Ok(format!(
        "{PREFIX}{}",
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ))
}

/// The bridge this worker serves, started once: on the port it kept when it
/// is free, else a new one.
static SERVING: Mutex<Option<Bridge>> = Mutex::new(None);

/// The bridge agents launch with. In the worker, started if it is not
/// yet; elsewhere, what the worker kept.
pub fn ensure() -> Option<Bridge> {
    if !crate::worker::in_worker() {
        return kept();
    }
    let mut serving = SERVING.lock().unwrap();
    if serving.is_none() {
        match start(kept()) {
            Ok(bridge) => *serving = Some(bridge),
            Err(error) => eprintln!("Codex bridge: {error:#}"),
        }
    }
    serving.clone()
}

fn start(kept: Option<Bridge>) -> Result<Bridge> {
    let listener = kept
        .as_ref()
        .and_then(|bridge| TcpListener::bind((Ipv4Addr::LOCALHOST, bridge.port)).ok())
        .map_or_else(|| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)), Ok)
        .context("Bind the Codex bridge on loopback")?;
    let port = listener.local_addr()?.port();
    let key = match kept {
        Some(bridge) => bridge.key,
        None => new_key()?,
    };
    let bridge = Bridge { port, key };
    if kept_differs(&bridge) {
        vendetta_protocol::write_private(&file(), &serde_json::to_vec(&bridge)?)
            .context("Keep the Codex bridge")?;
    }
    let expected = format!("Bearer {}", bridge.key);
    thread::Builder::new()
        .name("codex bridge".into())
        .spawn(move || accept(&listener, &expected))
        .context("Start the Codex bridge")?;
    Ok(bridge)
}

fn kept_differs(bridge: &Bridge) -> bool {
    kept().as_ref() != Some(bridge)
}

fn accept(listener: &TcpListener, expected: &str) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        let expected = expected.to_owned();
        let _ = thread::Builder::new()
            .name("codex bridge conn".into())
            .spawn(move || {
                if let Err(error) = serve(stream, &expected) {
                    eprintln!("Codex bridge: {error:#}");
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

/// Whether a request head carries the key, compared in constant time.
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

fn serve(mut stream: TcpStream, expected: &str) -> Result<()> {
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
    if !admitted(&text, expected) {
        answer(
            stream,
            "403 Forbidden",
            "Vendetta's Codex bridge takes only the agents this worker started",
        );
        return Ok(());
    }
    let socket = crate::worker::proxies::dir().join(crate::worker::proxies::CODEX_SOCKET);
    let Ok(upstream) = UnixStream::connect(&socket) else {
        answer(
            stream,
            "503 Service Unavailable",
            "Vendetta: this Codex login comes from the coordinator, which does not serve it now",
        );
        return Ok(());
    };
    stream.set_read_timeout(None)?;
    let mut to_proxy = upstream.try_clone()?;
    to_proxy.write_all(&head)?;
    let mut from_client = stream.try_clone()?;
    let pump = thread::Builder::new()
        .name("codex bridge up".into())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_key_gets_through() {
        let expected = "Bearer at-vendetta-abc";
        let head = |auth: &str| format!("GET /x HTTP/1.1\r\nHost: h\r\nAuthorization: {auth}");
        assert!(admitted(&head("Bearer at-vendetta-abc"), expected));
        assert!(!admitted(&head("Bearer at-vendetta-abd"), expected));
        assert!(!admitted(&head("Bearer at-vendetta-ab"), expected));
        assert!(!admitted("GET /x HTTP/1.1\r\nHost: h", expected));
        assert!(new_key().unwrap().starts_with(PREFIX));
        assert_ne!(new_key().unwrap(), new_key().unwrap());
    }
}
