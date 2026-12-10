//! A worker's calls to the coordinator it joined (docs/coordinator.md): its
//! URL and this worker's enrollment, one WebSocket exchange, and the
//! releases `vendetta update` uploads, fetches, and reports on.

use crate::coordinator::{Line, Own, endpoint, serve};
use anyhow::{Context, Result, bail, ensure};
use std::{
    net::{TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tungstenite::{WebSocket, stream::MaybeTlsStream};
use vendetta_base::enrollment::{Enrollment, enrollment};
use vendetta_base::settings::coordinator::Settings;

/// The `[coordinator]` table of the config at `path`, read alone and often:
/// the link follows a `join` or `leave` without a restart.
pub fn settings(path: &Path) -> Option<Settings> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut table: toml::Table = toml::from_str(&raw).ok()?;
    table.remove("coordinator")?.try_into().ok()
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

/// Opens `url`'s worker endpoint, bounded by `timeout` each step.
pub fn dial(url: &str, timeout: Duration) -> Result<Socket> {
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
        .with_context(|| {
            format!("No coordinator answers at {host}:{port}: check the URL, and that `vendetta coordinator run` runs there")
        })?;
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

/// The first line a coordinator answers, within `timeout`.
pub fn answer(socket: &mut Socket, timeout: Duration) -> Result<Own> {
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
