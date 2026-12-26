//! Pinned media streamed over HTTP on the app endpoint's port, for players
//! (`AVURLAsset`, `<video src>`) that cannot add headers: `GET` and `HEAD`
//! `/media/<token>/<name>`, where the token is a capability a paired device
//! asked for over its socket, bound to that device and blob for an hour.
//! Byte ranges, keep-alive, and every wait are bounded.
use anyhow::{Context, Result, bail};
use std::{
    collections::HashMap,
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    net::TcpStream,
    thread,
    time::{Duration, Instant},
};

use crate::media_store::Meta;
use crate::origin::{Asker, Sent};

pub(crate) const PREFIX: &str = "/media/";
/// Media connections at once, apart from the app's own: players open several
/// streams each, a proxy pools its own, and kept-copy downloads run beside them.
pub(crate) const CONNECTIONS: usize = 32;
const URL_LIFETIME_MS: i64 = 60 * 60 * 1000;
const URLS_PER_DEVICE: usize = 64;
const MAX_HEAD: usize = 8 * 1024;
const HEAD_DEADLINE: Duration = Duration::from_secs(5);
const MAX_REQUESTS: usize = 100;

/// How long a connection waits, and for what.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bounds {
    /// Between requests on a kept-alive connection.
    pub idle: Duration,
    /// A response whose reader takes nothing for this long ends: a paused
    /// player stops reading once its buffer is full, and reads on when it plays.
    pub stall: Duration,
    /// A connection this old takes no further request; a response under way
    /// goes on, bounded by its URL's hour and by `stall`.
    pub lifetime: Duration,
    /// How often a response being sent, or waiting on its reader, rechecks
    /// its URL, so revoking the device ends it.
    pub revalidate: Duration,
}

impl Default for Bounds {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(15),
            stall: Duration::from_secs(5 * 60),
            lifetime: Duration::from_secs(10 * 60),
            // Every chunk in tests, so a revocation lands within one.
            revalidate: if cfg!(test) {
                Duration::ZERO
            } else {
                Duration::from_secs(1)
            },
        }
    }
}

/// What answering a connection's requests needs.
struct Serving<'a> {
    bounds: Bounds,
    lookup: &'a dyn Fn(&str) -> Found,
    /// Whether a token still grants its copy, rechecked while a response is sent.
    granted: &'a dyn Fn(&str) -> bool,
    /// The page a request comes from, and whether it may read the answer.
    page: &'a dyn Fn(&Sent) -> Asker,
}
const CHUNK: usize = 64 * 1024;

/// One device's capability for one blob.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Grant {
    pub device: String,
    pub blob: String,
    pub expires_ms: i64,
    issued: u64,
}

/// Live media URLs, in memory only: a restart ends them all.
#[derive(Default)]
pub(crate) struct Grants {
    grants: HashMap<String, Grant>,
    issued: u64,
}

impl Grants {
    /// A new URL token for `device` and `blob`, and when it expires.
    pub(crate) fn issue(&mut self, device: &str, blob: &str, now_ms: i64) -> Result<(String, i64)> {
        self.grants.retain(|_, grant| grant.expires_ms > now_ms);
        let mine: Vec<(u64, String)> = self
            .grants
            .iter()
            .filter(|(_, grant)| grant.device == device)
            .map(|(token, grant)| (grant.issued, token.clone()))
            .collect();
        if mine.len() >= URLS_PER_DEVICE {
            let mut mine = mine;
            mine.sort();
            for (_, token) in &mine[..=mine.len() - URLS_PER_DEVICE] {
                self.grants.remove(token);
            }
        }
        let token = base64url(&crate::random_bytes::<32>()?);
        self.issued += 1;
        let expires_ms = now_ms + URL_LIFETIME_MS;
        self.grants.insert(
            token.clone(),
            Grant {
                device: device.into(),
                blob: blob.into(),
                expires_ms,
                issued: self.issued,
            },
        );
        Ok((token, expires_ms))
    }

    /// The unexpired grant behind a token.
    pub(crate) fn get(&self, token: &str, now_ms: i64) -> Option<Grant> {
        self.grants
            .get(token)
            .filter(|grant| grant.expires_ms > now_ms)
            .cloned()
    }
}

fn base64url(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The path of a media URL: the token, then a readable name so players see
/// an extension.
/// The cosmetic name at the end of a copy's URL: its file's name, a track's
/// as `.vtt`, since what it serves is WebVTT.
pub(crate) fn url_name(meta: &crate::media_store::Meta) -> String {
    let name = meta
        .name
        .clone()
        .unwrap_or_else(|| format!("media.{}", meta.mime.rsplit('/').next().unwrap_or("bin")));
    if meta.mime != "text/vtt" {
        return name;
    }
    let stem = std::path::Path::new(&name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "track".into());
    format!("{stem}.vtt")
}

pub(crate) fn url(token: &str, name: &str) -> String {
    format!("{PREFIX}{token}/{}", percent(name))
}

/// Every byte but RFC 3986's unreserved ones percent-encoded.
fn percent(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// Whether a request's query asks to save the file: `download`, with any value.
fn wants_download(target: &str) -> bool {
    let query = target.split('#').next().unwrap_or_default();
    query.split_once('?').is_some_and(|(_, query)| {
        query
            .split('&')
            .any(|pair| pair.split('=').next() == Some("download"))
    })
}

/// A `Content-Disposition` saving the file as `name` (RFC 6266): an ASCII
/// fallback with anything else as `_`, and the name itself as UTF-8.
fn attachment(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|char| match char {
            ' '..='~' if char != '"' && char != '\\' => char,
            _ => '_',
        })
        .collect();
    format!(
        "attachment; filename=\"{fallback}\"; filename*=UTF-8''{}",
        percent(name)
    )
}

/// What a request's token finds.
pub(crate) enum Found {
    /// Unknown, expired, or revoked: ask for a new URL.
    Missing,
    /// The copy was removed from the store.
    Gone,
    File {
        file: File,
        meta: Meta,
        etag: String,
        expires_ms: i64,
    },
}

/// Whether a connection's first request asks for `/media/…`. Peeks at its
/// first line only, leaving it to be read.
pub(crate) fn is_media(stream: &TcpStream) -> Result<bool> {
    let deadline = Instant::now() + HEAD_DEADLINE;
    let mut buffer = [0; 256];
    loop {
        let read = match stream.peek(&mut buffer) {
            Ok(0) => bail!("closed"),
            Ok(read) => read,
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => 0,
            Err(error) => return Err(error.into()),
        };
        let line = &buffer[..read];
        if let Some(space) = line.iter().position(|byte| *byte == b' ') {
            let target = &line[space + 1..];
            if target.len() >= PREFIX.len() || target.contains(&b' ') {
                return Ok(target.starts_with(PREFIX.as_bytes()));
            }
        }
        if read == buffer.len() || line.contains(&b'\n') {
            return Ok(false);
        }
        if Instant::now() >= deadline {
            bail!("Request head timed out");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// The request heads of one connection, with whatever followed each.
struct Heads {
    stream: TcpStream,
    buffer: Vec<u8>,
}

impl Heads {
    /// The next head, or `None` when the client closed or went idle.
    fn next(&mut self, wait: Duration) -> Result<Option<String>> {
        let deadline = Instant::now() + wait;
        let mut chunk = [0; 4096];
        loop {
            if let Some(end) = self.buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&self.buffer[..end]).into_owned();
                self.buffer.drain(..end + 4);
                return Ok(Some(head));
            }
            if self.buffer.len() > MAX_HEAD {
                bail!("Request head too large");
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            self.stream.set_read_timeout(Some(left))?;
            match self.stream.read(&mut chunk) {
                Ok(0) => return Ok(None),
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// A byte range a request asks for, already checked against the size.
#[derive(Debug, PartialEq)]
enum Range {
    Whole,
    Part(u64, u64),
    Unsatisfiable,
}

fn range(header: Option<&str>, size: u64) -> Range {
    let Some(spec) = header.and_then(|value| value.trim().strip_prefix("bytes=")) else {
        return Range::Whole;
    };
    // Several ranges: answered whole, as RFC 9110 lets a server.
    if spec.contains(',') {
        return Range::Whole;
    }
    let Some((start, end)) = spec.trim().split_once('-') else {
        return Range::Whole;
    };
    let number = |text: &str| text.trim().parse::<u64>().ok();
    match (start.trim().is_empty(), end.trim().is_empty()) {
        // The last n bytes.
        (true, false) => match number(end) {
            Some(0) => Range::Unsatisfiable,
            Some(last) if size > 0 => Range::Part(size - last.min(size), size - 1),
            Some(_) => Range::Unsatisfiable,
            None => Range::Whole,
        },
        (false, open) => {
            let Some(start) = number(start) else {
                return Range::Whole;
            };
            let end = if open { Some(u64::MAX) } else { number(end) };
            match end {
                None => Range::Whole,
                Some(end) if end < start => Range::Whole,
                Some(_) if start >= size => Range::Unsatisfiable,
                Some(end) => Range::Part(start, end.min(size - 1)),
            }
        }
        (true, true) => Range::Whole,
    }
}

/// Serves media requests on one connection until it closes, idles, or ends
/// its bounds.
/// `granted` says whether a token still grants its copy, checked again while
/// a response is sent.
pub(crate) fn serve(
    stream: TcpStream,
    lookup: impl Fn(&str) -> Found,
    granted: impl Fn(&str) -> bool,
    page: impl Fn(&Sent) -> Asker,
) -> Result<()> {
    serve_within(stream, Bounds::default(), lookup, granted, page)
}

pub(crate) fn serve_within(
    stream: TcpStream,
    bounds: Bounds,
    lookup: impl Fn(&str) -> Found,
    granted: impl Fn(&str) -> bool,
    page: impl Fn(&Sent) -> Asker,
) -> Result<()> {
    let born = Instant::now();
    let serving = Serving {
        bounds,
        lookup: &lookup,
        granted: &granted,
        page: &page,
    };
    // Short, so a reader that waits still has its URL checked.
    stream.set_write_timeout(Some(bounds.revalidate.max(Duration::from_millis(10))))?;
    let mut heads = Heads {
        stream: stream.try_clone()?,
        buffer: Vec::new(),
    };
    let mut out = stream;
    for count in 1..=MAX_REQUESTS {
        let wait = if count == 1 {
            HEAD_DEADLINE
        } else {
            bounds.idle
        };
        let Some(head) = heads.next(wait)? else {
            return Ok(());
        };
        let mut lines = head.lines();
        let mut first = lines.next().unwrap_or_default().split(' ');
        let (method, target, version) = (
            first.next().unwrap_or_default(),
            first.next().unwrap_or_default(),
            first.next().unwrap_or_default(),
        );
        let headers: Vec<(String, String)> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        // A proxy pools connections: a later request for anything else came
        // down this one by reuse, and closing unanswered makes it retry on a
        // new one. A body is never read, so it would read as the next request.
        let body = header(&headers, "transfer-encoding").is_some()
            || header(&headers, "content-length").is_some_and(|length| length.trim() != "0");
        if body || (count > 1 && !target.starts_with(PREFIX)) {
            return Ok(());
        }
        let close = version != "HTTP/1.1"
            || header(&headers, "connection")
                .is_some_and(|value| value.eq_ignore_ascii_case("close"))
            || count == MAX_REQUESTS
            || born.elapsed() >= bounds.lifetime;
        answer(&mut out, method, target, &headers, close, &serving)?;
        if close {
            return Ok(());
        }
    }
    Ok(())
}

fn answer(
    out: &mut TcpStream,
    method: &str,
    target: &str,
    headers: &[(String, String)],
    close: bool,
    serving: &Serving,
) -> Result<()> {
    let stall = serving.bounds.stall;
    let all = |name: &str| -> Vec<&[u8]> {
        let values = headers.iter().filter(|(found, _)| found == name);
        values.map(|(_, value)| value.as_bytes()).collect()
    };
    let asker = (serving.page)(&Sent {
        origin: all("origin"),
        host: all("host"),
        proto: all("x-forwarded-proto"),
    });
    // Said always: a copy cached for an `<img>`, which names no page, must
    // not answer the page's own read of the same bytes.
    let mut shared = vec![("Vary", "Origin".to_owned())];
    if let Asker::Page(origin) = &asker {
        shared.push(("Access-Control-Allow-Origin", origin.clone()));
        shared.push(("Access-Control-Expose-Headers", "Content-Range".to_owned()));
    }
    let plain = |out: &mut TcpStream, status: &str, extra: &[(&str, String)]| {
        respond(out, status, &[&shared, extra].concat(), 0, close, stall)
    };
    if asker == Asker::Refused {
        return plain(out, "403 Forbidden", &[]);
    }
    if method != "GET" && method != "HEAD" {
        return plain(
            out,
            "405 Method Not Allowed",
            &[("Allow", "GET, HEAD".into())],
        );
    }
    let path = target.split(['?', '#']).next().unwrap_or_default();
    let token = path
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default();
    let (mut file, meta, etag, expires_ms) = match (serving.lookup)(token) {
        Found::Missing => return plain(out, "404 Not Found", &[]),
        Found::Gone => return plain(out, "410 Gone", &[]),
        Found::File {
            file,
            meta,
            etag,
            expires_ms,
        } => (file, meta, etag, expires_ms),
    };
    let size = meta.size;
    let quoted = format!("\"{etag}\"");
    let asked = match header(headers, "if-range") {
        Some(value) if value != quoted => None,
        _ => header(headers, "range"),
    };
    let age = ((expires_ms - crate::app_devices::now_ms()) / 1000).max(0);
    // An owner's document is only ever saved: served as bytes, never as a
    // page on this origin.
    let document = !(meta.mime.starts_with("image/")
        || meta.mime.starts_with("video/")
        || meta.mime.starts_with("audio/")
        || meta.mime == "text/vtt");
    let mut fields = vec![
        (
            "Content-Type",
            // A track is text, always UTF-8.
            if document {
                "application/octet-stream".to_owned()
            } else if meta.mime.starts_with("text/") {
                format!("{}; charset=utf-8", meta.mime)
            } else {
                meta.mime.clone()
            },
        ),
        ("Accept-Ranges", "bytes".to_owned()),
        ("ETag", quoted),
        ("Cache-Control", format!("private, max-age={age}")),
        ("X-Content-Type-Options", "nosniff".to_owned()),
    ];
    if document || wants_download(target) {
        fields.push(("Content-Disposition", attachment(&url_name(&meta))));
    }
    let (status, start, length) = match range(asked, size) {
        Range::Whole => ("200 OK", 0, size),
        Range::Part(start, end) => {
            fields.push(("Content-Range", format!("bytes {start}-{end}/{size}")));
            ("206 Partial Content", start, end - start + 1)
        }
        Range::Unsatisfiable => {
            return plain(
                out,
                "416 Range Not Satisfiable",
                &[("Content-Range", format!("bytes */{size}"))],
            );
        }
    };
    fields.extend(shared.iter().cloned());
    respond(out, status, &fields, length, close, stall)?;
    if method == "HEAD" {
        return Ok(());
    }
    file.seek(SeekFrom::Start(start))?;
    let mut left = length;
    let mut buffer = vec![0; CHUNK];
    let mut checked = Instant::now();
    let mut still_granted = || {
        if checked.elapsed() >= serving.bounds.revalidate {
            if !(serving.granted)(token) {
                bail!("The media URL was revoked while being sent");
            }
            checked = Instant::now();
        }
        Ok(())
    };
    while left > 0 {
        still_granted()?;
        let want = left.min(CHUNK as u64) as usize;
        file.read_exact(&mut buffer[..want])
            .context("The media copy changed while being sent")?;
        send_all(
            out,
            &buffer[..want],
            serving.bounds.stall,
            &mut still_granted,
        )?;
        left -= want as u64;
    }
    out.flush()?;
    Ok(())
}

/// Writes all of `bytes` while the reader takes some within `stall`,
/// rechecking the URL with `still_granted` while it waits.
fn send_all(
    out: &mut TcpStream,
    mut bytes: &[u8],
    stall: Duration,
    still_granted: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    let mut moved = Instant::now();
    while !bytes.is_empty() {
        match out.write(bytes) {
            Ok(0) => bail!("The media connection closed"),
            Ok(written) => {
                bytes = &bytes[written..];
                moved = Instant::now();
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if moved.elapsed() >= stall {
                    bail!("The media reader took nothing for {}s", stall.as_secs());
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
        still_granted()?;
    }
    Ok(())
}

/// Refuses a media connection over the limit with 503, so a player or proxy
/// sees why instead of a closed connection.
pub(crate) fn busy(mut stream: TcpStream) -> Result<()> {
    respond(
        &mut stream,
        "503 Service Unavailable",
        &[("Retry-After", "1".into())],
        0,
        true,
        HEAD_DEADLINE,
    )?;
    // Its unread head would turn the close into a reset that loses the answer.
    let _ = stream.shutdown(std::net::Shutdown::Write);
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    let mut drain = [0; MAX_HEAD];
    let _ = stream.read(&mut drain);
    Ok(())
}

/// Whether a response ended because its reader closed the connection, as a
/// player does on every seek.
pub(crate) fn reader_left(error: &anyhow::Error) -> bool {
    error.downcast_ref::<std::io::Error>().is_some_and(|error| {
        matches!(
            error.kind(),
            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
        )
    }) || error.to_string() == "The media connection closed"
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(found, _)| found == name)
        .map(|(_, value)| value.as_str())
}

fn respond(
    out: &mut TcpStream,
    status: &str,
    headers: &[(&str, String)],
    length: u64,
    close: bool,
    stall: Duration,
) -> Result<()> {
    let mut text = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: {}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
        if close { "close" } else { "keep-alive" }
    );
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str("\r\n");
    send_all(out, text.as_bytes(), stall, &mut || Ok(()))?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests;
