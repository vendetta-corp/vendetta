//! A worker's calls to the coordinator it joined (docs/coordinator.md): its
//! URL and this worker's enrollment, one WebSocket exchange, and the
//! releases `vendetta update` uploads, fetches, and reports on.

use crate::coordinator::{Line, Own, endpoint, serve};
use anyhow::{Context, Result, bail, ensure};
use std::{
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};
use tungstenite::{WebSocket, stream::MaybeTlsStream};
use vendetta_base::enrollment::{Enrollment, enrollment};
use vendetta_base::settings::coordinator::Settings;

/// The `[coordinator]` table of the config at `path`, read alone and often:
/// the link follows a `join` or `leave` without a restart.
pub fn settings(path: &Path) -> Option<Settings> {
    read(path).ok().flatten()
}

/// [`settings`], where `Ok(None)` is a config that reads without the table, or none at all.
/// An error says nothing of the table: the file is there but does not parse, or reads empty,
/// as one rewritten in place can mid-write.
pub fn read(path: &Path) -> Result<Option<Settings>> {
    let raw = match std::fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        raw => raw?,
    };
    ensure!(!raw.trim().is_empty(), "{} is empty", path.display());
    let mut table: toml::Table = toml::from_str(&raw)?;
    let settings = table.remove("coordinator").map(toml::Value::try_into);
    Ok(settings.transpose()?)
}

pub fn config_file(config: Option<PathBuf>) -> Result<PathBuf> {
    Ok(std::path::absolute(
        config.unwrap_or_else(vendetta_base::config::default_path),
    )?)
}

/// What the link needs to dial: the coordinator's URL and this worker's enrollment.
pub fn target(path: &Path) -> Option<(String, Enrollment)> {
    Some((settings(path)?.url, enrollment()?))
}

pub type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// Opens `url`'s worker endpoint: resolving, connecting to the first of the
/// name's addresses that answers, and the TLS and WebSocket handshakes all end
/// within `timeout`.
pub fn dial(url: &str, timeout: Duration) -> Result<Socket> {
    dial_with(url, timeout, |host, port| {
        Ok((host, port).to_socket_addrs()?.collect())
    })
}

/// [`dial`], with `lookup` giving a host's addresses in the order to try them.
fn dial_with(
    url: &str,
    timeout: Duration,
    lookup: impl FnOnce(&str, u16) -> std::io::Result<Vec<SocketAddr>> + Send + 'static,
) -> Result<Socket> {
    let deadline = Instant::now() + timeout;
    let endpoint = endpoint(url)?;
    let (host, port) = authority(&endpoint)?;
    let addresses = resolve(&host, port, timeout, lookup)?;
    open(&endpoint, &addresses, timeout, deadline)
}

/// The host and port of a WebSocket URL.
fn authority(url: &str) -> Result<(String, u16)> {
    let uri: tungstenite::http::Uri = url.parse()?;
    let host = uri.host().context("No host")?;
    // An IPv6 address is looked up without its brackets.
    let host = (host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']')))
    .unwrap_or(host)
    .to_owned();
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("wss") {
            443
        } else {
            80
        });
    Ok((host, port))
}

/// Opens the WebSocket `endpoint` at the first of `addresses` that answers.
fn open(
    endpoint: &str,
    addresses: &[SocketAddr],
    timeout: Duration,
    deadline: Instant,
) -> Result<Socket> {
    let (host, port) = authority(endpoint)?;
    let stream = connect(&host, port, addresses, deadline)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.set_nodelay(true)?;
    // A socket timeout restarts on every byte: a peer trickling its
    // handshake is cut off at the deadline.
    let shut = stream.try_clone()?;
    let left = deadline.saturating_duration_since(Instant::now());
    let cut = vendetta_protocol_rt::bounded::CutOff::after(left, move || {
        let _ = shut.shutdown(std::net::Shutdown::Both);
    })?;
    let shaken = tungstenite::client_tls_with_config(
        endpoint,
        stream,
        Some(serve::websocket_config()),
        None,
    );
    // Cut off, the socket is shut even if the handshake came back whole.
    ensure!(
        !cut.done(),
        "The coordinator's WebSocket did not open within {timeout:?}"
    );
    let (socket, _) = shaken.map_err(|error| match error {
        tungstenite::HandshakeError::Failure(error) => {
            anyhow::Error::from(error).context("The coordinator's WebSocket")
        }
        error => anyhow::anyhow!("The coordinator's WebSocket: {error}"),
    })?;
    Ok(socket)
}

/// The path of an app's endpoint.
const APP_PATH: &str = "/v1";

/// Whether a worker's app endpoint `url` serves, asked from this host within
/// `timeout`: its WebSocket opens, or nothing serves there ([`unserved`]).
/// None for anything else, such as a name, a route, or a certificate only the
/// devices' networks know, and for a path that is not the app's. Nothing is
/// sent, so the app counts no failed attempt.
pub(super) fn app_answers(url: &str, timeout: Duration) -> Option<bool> {
    let deadline = Instant::now() + timeout;
    let uri: tungstenite::http::Uri = url.parse().ok()?;
    if uri.path() != APP_PATH || uri.query().is_some() {
        return None;
    }
    let (host, port) = authority(url).ok()?;
    let addresses = resolve(&host, port, timeout, |host, port| {
        Ok((host, port).to_socket_addrs()?.collect())
    })
    .ok()?;
    match open(url, &addresses, timeout, deadline) {
        Ok(mut socket) => {
            let _ = socket.close(None);
            let _ = socket.flush();
            Some(true)
        }
        Err(error) => unserved(&error).then_some(false),
    }
}

/// Whether [`open`]'s error proves that nothing serves there: every address
/// refused the connection, or HTTP answered with no WebSocket, as a proxy
/// with no app behind it does.
fn unserved(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        let refused = (cause.downcast_ref::<std::io::Error>())
            .is_some_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused);
        let answered = (cause.downcast_ref::<tungstenite::Error>())
            .is_some_and(|error| matches!(error, tungstenite::Error::Http(_)));
        refused || answered
    })
}

/// Connects to the first of `addresses` that answers by `deadline`. Each gets
/// an even share of what is left, so one that never answers leaves the next
/// ones their time.
fn connect(
    host: &str,
    port: u16,
    addresses: &[SocketAddr],
    deadline: Instant,
) -> Result<TcpStream> {
    let mut tried = Vec::new();
    for (index, address) in addresses.iter().enumerate() {
        let left = deadline.saturating_duration_since(Instant::now());
        let share = left / (addresses.len() - index) as u32;
        // No time at all is an error of its own, which names no address.
        match TcpStream::connect_timeout(address, share.max(Duration::from_millis(1))) {
            Ok(stream) => return Ok(stream),
            Err(error) => tried.push((address, error)),
        }
    }
    let advice = format!(
        "No coordinator answers at {host}:{port}: check the URL, and that `vendetta coordinator run` runs there"
    );
    if tried.len() == 1 {
        return Err(anyhow::Error::from(tried.remove(0).1).context(advice));
    }
    let all_refused = !tried.is_empty()
        && (tried.iter()).all(|(_, error)| error.kind() == std::io::ErrorKind::ConnectionRefused);
    let tried: Vec<_> = (tried.iter())
        .map(|(address, error)| format!("{address}: {error}"))
        .collect();
    let said = format!(
        "{advice}, and that your network's rules let this machine reach one of its addresses. Tried {}",
        tried.join("; ")
    );
    Err(if all_refused {
        std::io::Error::new(std::io::ErrorKind::ConnectionRefused, said).into()
    } else {
        anyhow::anyhow!(said)
    })
}

/// `host:port`'s addresses within `wait`: the system resolver may wait
/// on unreachable name servers far longer. A lookup past it is left to end
/// on its own thread.
fn resolve(
    host: &str,
    port: u16,
    wait: Duration,
    lookup: impl FnOnce(&str, u16) -> std::io::Result<Vec<SocketAddr>> + Send + 'static,
) -> Result<Vec<SocketAddr>> {
    let (sender, answer) = mpsc::sync_channel(1);
    let name = host.to_owned();
    vendetta_instance::Builder::new()
        .name("coordinator resolve".into())
        .spawn(move || {
            let _ = sender.send(lookup(&name, port));
        })?;
    let found = match answer.recv_timeout(wait) {
        Ok(found) => found?,
        Err(_) => bail!("{host} did not resolve within {wait:?}"),
    };
    ensure!(!found.is_empty(), "{host} has no address");
    Ok(found)
}

pub fn tcp(socket: &Socket) -> Result<&TcpStream> {
    Ok(match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => stream,
        MaybeTlsStream::Rustls(stream) => stream.get_ref(),
        _ => bail!("Unexpected stream"),
    })
}

pub fn tick(socket: &Socket, every: Duration) -> Result<()> {
    tcp(socket)?.set_read_timeout(Some(every))?;
    Ok(())
}

/// The first line a coordinator answers, within `timeout`. A read restarts
/// its socket timeout on every byte and reads on while a frame is partial, so
/// past `timeout` the socket is shut: a trickled answer ends too.
pub fn answer(socket: &mut Socket, timeout: Duration) -> Result<Own> {
    let shut = tcp(socket)?.try_clone()?;
    let cut = vendetta_protocol_rt::bounded::CutOff::after(timeout, move || {
        let _ = shut.shutdown(std::net::Shutdown::Both);
    })?;
    let answered = first_answer(socket, Instant::now() + timeout);
    ensure!(
        !cut.done(),
        "The coordinator did not answer within {timeout:?}"
    );
    answered
}

fn first_answer(socket: &mut Socket, deadline: Instant) -> Result<Own> {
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

pub fn receive(socket: &mut Socket) -> Result<Option<Line>> {
    Ok(serve::receive(socket)?)
}

pub fn one_exchange(url: &str, own: Own) -> Result<Own> {
    exchange_within(url, own, Duration::from_secs(15))
}

/// One line to the coordinator and its answer, each step within `wait`.
pub fn exchange_within(url: &str, own: Own, wait: Duration) -> Result<Own> {
    let mut socket = dial(url, wait)?;
    serve::send(&mut socket, &Line::Other(own))?;
    tick(&socket, Duration::from_millis(500))?;
    let answer = answer(&mut socket, wait);
    let _ = socket.close(None);
    let _ = socket.flush();
    answer
}

/// The coordinator this worker joined: its URL and this worker's enrollment.
pub fn joined(config: Option<PathBuf>) -> Result<(String, Enrollment)> {
    target(&config_file(config)?)
        .context("This worker has joined no coordinator: `vendetta coordinator join` first")
}

/// The archive's pieces on the wire.
const PIECE: usize = 1 << 20;

/// Uploads the release in `folder`, this worker's own: its name there.
pub fn upload(config: Option<PathBuf>, folder: &Path) -> Result<String> {
    let (url, enrolled) = joined(config)?;
    let release: vendetta_protocol::rpc::coordinator::Release =
        serde_json::from_slice(&std::fs::read(folder.join("release.json"))?)?;
    let mut socket = dial(&url, Duration::from_secs(30))?;
    serve::send(
        &mut socket,
        &Line::Other(Own::Upload {
            worker_id: enrolled.worker_id,
            token: enrolled.token,
            release,
        }),
    )?;
    use std::io::Read;
    let mut archive = std::fs::File::open(folder.join("files.tar.gz"))?;
    let mut piece = vec![0; PIECE];
    loop {
        let read = archive.read(&mut piece)?;
        if read == 0 {
            break;
        }
        socket.send(tungstenite::Message::binary(piece[..read].to_vec()))?;
    }
    serve::send(&mut socket, &Line::Other(Own::UploadEnd))?;
    tick(&socket, Duration::from_millis(500))?;
    let answered = answer(&mut socket, Duration::from_secs(120));
    let _ = socket.close(None);
    let _ = socket.flush();
    match answered? {
        Own::Uploaded { name } => Ok(name),
        Own::Refused { error } => bail!("The coordinator refused the release: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    }
}

/// Fetches `revision` for this platform into `into`, as `release publish` writes one.
pub fn fetch(config: Option<PathBuf>, revision: &str, into: &Path) -> Result<()> {
    let (url, enrolled) = joined(config)?;
    let mut socket = dial(&url, Duration::from_secs(30))?;
    serve::send(
        &mut socket,
        &Line::Other(Own::Fetch {
            worker_id: enrolled.worker_id,
            token: enrolled.token,
            revision: revision.to_owned(),
        }),
    )?;
    let release = match answer(&mut socket, Duration::from_secs(60))? {
        Own::Release(release) => release,
        Own::Refused { error } => bail!("The coordinator has no such release: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    };
    std::fs::create_dir_all(into)?;
    std::fs::write(into.join("release.json"), serde_json::to_vec(&release)?)?;
    use std::io::Write;
    let mut archive = std::fs::File::create(into.join("files.tar.gz"))?;
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        ensure!(
            Instant::now() < deadline,
            "The release took too long to arrive"
        );
        match socket.read() {
            Ok(tungstenite::Message::Binary(piece)) => archive.write_all(&piece)?,
            Ok(tungstenite::Message::Text(text)) => match Line::parse(text.as_bytes())? {
                Line::Other(Own::FetchEnd) => break,
                Line::Other(Own::Refused { error }) => bail!("The coordinator: {error}"),
                _ => bail!("Unexpected line while fetching"),
            },
            Ok(tungstenite::Message::Close(_)) => bail!("The coordinator closed mid-release"),
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    archive.sync_all()?;
    let _ = socket.close(None);
    let _ = socket.flush();
    Ok(())
}

/// Tells the coordinator what this worker's apply or rollback of `revision` did.
pub fn report(
    config: Option<PathBuf>,
    revision: &str,
    state: &str,
    error: Option<String>,
) -> Result<()> {
    let (url, enrolled) = joined(config)?;
    match one_exchange(
        &url,
        Own::UpdateReport {
            worker_id: enrolled.worker_id,
            token: enrolled.token,
            revision: revision.to_owned(),
            state: state.to_owned(),
            error,
        },
    )? {
        Own::Noted => Ok(()),
        Own::Refused { error } => bail!("The coordinator refused the report: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        os::fd::AsRawFd,
    };

    /// A port of loopback that refuses.
    fn refuses() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    }

    /// A port of loopback that never answers, as one a firewall drops: its
    /// queue is full and nobody accepts. It stays so while the streams live.
    fn silent() -> (SocketAddr, TcpListener, Vec<TcpStream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        // SAFETY: a listening socket this function owns; again, for a short queue.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 1) }, 0);
        let address = listener.local_addr().unwrap();
        let mut queued = Vec::new();
        while let Ok(stream) = TcpStream::connect_timeout(&address, Duration::from_millis(200)) {
            queued.push(stream);
        }
        (address, listener, queued)
    }

    /// A coordinator that opens one WebSocket, and its address.
    fn opens() -> (SocketAddr, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            tungstenite::accept(stream).unwrap();
        });
        (address, server)
    }

    /// Dials a name that has `addresses`.
    fn dial_at(addresses: Vec<SocketAddr>, wait: Duration) -> Result<Socket> {
        dial_with("https://name.example", wait, |_, _| Ok(addresses))
    }

    #[test]
    fn a_name_is_dialed_at_each_address_until_one_connects() {
        let (stuck, _listener, _queued) = silent();
        for first in [refuses(), stuck] {
            let (address, server) = opens();
            let wait = Duration::from_secs(2);
            let dialed = dial_with("http://name.example", wait, move |host, port| {
                assert_eq!((host, port), ("name.example", 80));
                Ok(vec![first, address])
            });
            assert!(dialed.is_ok(), "{first}: {:#}", dialed.err().unwrap());
            assert_eq!(tcp(&dialed.unwrap()).unwrap().peer_addr().unwrap(), address);
            server.join().unwrap();
        }
    }

    #[test]
    fn an_app_answers_only_with_its_websocket() {
        let wait = Duration::from_secs(2);
        let (address, server) = opens();
        assert_eq!(app_answers(&format!("ws://{address}/v1"), wait), Some(true));
        server.join().unwrap();
        // Nothing published there.
        let refused = format!("ws://{}/v1", refuses());
        assert_eq!(app_answers(&refused, wait), Some(false));
        // Published, with no app behind it: the proxy answers for it.
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = proxy.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = proxy.accept().unwrap();
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });
        assert_eq!(
            app_answers(&format!("ws://{address}/v1"), wait),
            Some(false)
        );
        server.join().unwrap();
        // A name unknown here may be known where the devices are.
        assert_eq!(app_answers("wss://name.invalid/v1", wait), None);
    }

    #[test]
    fn only_proof_that_nothing_serves_says_an_app_does_not_answer() {
        let wait = Duration::from_millis(600);
        // No answer from here, as behind a firewall that lets the devices through.
        let (stuck, _listener, _queued) = silent();
        assert_eq!(app_answers(&format!("ws://{stuck}/v1"), wait), None);
        // One address refuses and another is silent: no proof either.
        let failed = |addresses| dial_at(addresses, wait).err().unwrap();
        assert!(!unserved(&failed(vec![refuses(), stuck])));
        assert!(unserved(&failed(vec![refuses(), refuses()])));
        // Another path is none of the app's, and is not asked.
        let elsewhere = format!("ws://{}/admin", refuses());
        assert_eq!(app_answers(&elsewhere, wait), None);
        assert_eq!(
            authority("wss://[::1]:8743/v1").unwrap(),
            ("::1".to_owned(), 8743)
        );
    }

    #[test]
    fn when_no_address_connects_the_error_names_each_within_the_deadline() {
        let (stuck, _listener, _queued) = silent();
        let refused = refuses();
        let wait = Duration::from_millis(600);
        let started = Instant::now();
        let error = dial_at(vec![stuck, refused, stuck], wait).err().unwrap();
        assert!(started.elapsed() < wait + Duration::from_secs(3));
        let error = format!("{error:#}");
        for part in [
            "name.example:443",
            "your network's rules",
            &format!("{stuck}: "),
            &format!("{refused}: Connection refused"),
        ] {
            assert!(error.contains(part), "no {part:?}: {error}");
        }
        // One address is no list.
        let error = format!("{:#}", dial_at(vec![refused], wait).err().unwrap());
        assert!(
            error.contains("runs there: Connection refused") && !error.contains("Tried"),
            "{error}"
        );
        let error = format!("{:#}", dial_at(vec![], wait).err().unwrap());
        assert_eq!(error, "name.example has no address");
    }

    #[test]
    fn the_lookup_the_connects_and_the_handshake_share_one_deadline() {
        let (stuck, _listener, _queued) = silent();
        // It takes the connection, and never answers the handshake.
        let mute = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = mute.local_addr().unwrap();
        let wait = Duration::from_secs(4);
        let started = Instant::now();
        let error = dial_at(vec![stuck, address], wait).err().unwrap();
        // Two seconds went to the first address; the handshake has the other two.
        let took = started.elapsed();
        assert!(
            format!("{error:#}").contains("did not open within"),
            "{error:#}"
        );
        assert!(took < Duration::from_millis(5500), "{took:?}");
    }

    #[test]
    fn a_coordinator_that_trickles_its_handshake_is_cut_off_by_the_deadline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut reader = BufReader::new(&stream);
            while reader.read_line(&mut request).is_ok_and(|read| read > 2) {}
            // A byte each 50 ms keeps a per-read timeout from firing; the
            // answer's head never ends.
            // sleep-ok: the stand-in's pace is what is under test.
            let _ = (&stream).write_all(b"HTTP/1.1 101 Switching Protocols\r\n");
            while (&stream).write_all(b"X").is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let wait = Duration::from_millis(300);
        let started = Instant::now();
        let error = dial(&format!("ws://127.0.0.1:{port}"), wait).err().unwrap();
        assert!(
            format!("{error:#}").contains("did not open within"),
            "{error:#}"
        );
        assert!(started.elapsed() < wait + Duration::from_secs(3));
        server.join().unwrap();
    }

    #[test]
    fn a_coordinator_that_trickles_its_answer_is_cut_off_by_the_deadline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let _ = socket.read();
            // A text frame's header promising 100 bytes, then a byte each
            // 50 ms: the frame never completes.
            let stream = socket.get_mut();
            let _ = stream.write_all(&[0x81, 100]);
            // sleep-ok: the stand-in's pace is what is under test.
            while stream.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let wait = Duration::from_millis(500);
        let mut socket = dial(&format!("ws://127.0.0.1:{port}"), wait).unwrap();
        serve::send(&mut socket, &Line::Other(Own::Left)).unwrap();
        tick(&socket, Duration::from_millis(200)).unwrap();
        let started = Instant::now();
        let error = answer(&mut socket, wait).err().unwrap();
        assert!(
            format!("{error:#}").contains("did not answer within"),
            "{error:#}"
        );
        assert!(started.elapsed() < wait + Duration::from_secs(3));
        drop(socket);
        server.join().unwrap();
    }
}
