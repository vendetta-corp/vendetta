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

pub(crate) const PREFIX: &str = "/media/";
/// Media connections at once, apart from the app's own.
pub(crate) const CONNECTIONS: usize = 8;
const URL_LIFETIME_MS: i64 = 60 * 60 * 1000;
const URLS_PER_DEVICE: usize = 64;
const MAX_HEAD: usize = 8 * 1024;
const HEAD_DEADLINE: Duration = Duration::from_secs(5);
const IDLE: Duration = Duration::from_secs(15);
/// A write that moves nothing for this long ends the connection.
const STALL: Duration = Duration::from_secs(15);
const LIFETIME: Duration = Duration::from_secs(10 * 60);
const MAX_REQUESTS: usize = 100;
/// How often a response being sent rechecks its URL, so revoking the device
/// ends it.
#[cfg(not(test))]
const REVALIDATE: Duration = Duration::from_secs(1);
#[cfg(test)]
const REVALIDATE: Duration = Duration::ZERO;

/// What answering a connection's requests needs.
struct Serving<'a> {
    born: Instant,
    lookup: &'a dyn Fn(&str) -> Found,
    /// Whether a token still grants its copy, rechecked while a response is sent.
    granted: &'a dyn Fn(&str) -> bool,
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
        let token = base64url(&crate::app_devices::random_bytes::<32>()?);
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
    if spec.contains(',') {
        return Range::Unsatisfiable;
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
) -> Result<()> {
    let born = Instant::now();
    let serving = Serving {
        born,
        lookup: &lookup,
        granted: &granted,
    };
    stream.set_write_timeout(Some(STALL))?;
    let mut heads = Heads {
        stream: stream.try_clone()?,
        buffer: Vec::new(),
    };
    let mut out = stream;
    for count in 1..=MAX_REQUESTS {
        let wait = if count == 1 { HEAD_DEADLINE } else { IDLE };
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
            || born.elapsed() >= LIFETIME;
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
    let plain = |out: &mut TcpStream, status: &str, extra: &[(&str, String)]| {
        respond(out, status, extra, 0, close)
    };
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
    let mut fields = vec![
        (
            "Content-Type",
            // A track is text, always UTF-8.
            if meta.mime.starts_with("text/") {
                format!("{}; charset=utf-8", meta.mime)
            } else {
                meta.mime.clone()
            },
        ),
        ("Accept-Ranges", "bytes".to_owned()),
        ("ETag", quoted),
        ("Cache-Control", format!("private, max-age={age}")),
    ];
    if wants_download(target) {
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
    respond(out, status, &fields, length, close)?;
    if method == "HEAD" {
        return Ok(());
    }
    file.seek(SeekFrom::Start(start))?;
    let mut left = length;
    let mut buffer = vec![0; CHUNK];
    let mut checked = Instant::now();
    while left > 0 {
        if serving.born.elapsed() >= LIFETIME {
            bail!("Media connection outlived its bound");
        }
        if checked.elapsed() >= REVALIDATE {
            if !(serving.granted)(token) {
                bail!("The media URL was revoked while being sent");
            }
            checked = Instant::now();
        }
        let want = left.min(CHUNK as u64) as usize;
        file.read_exact(&mut buffer[..want])
            .context("The media copy changed while being sent")?;
        out.write_all(&buffer[..want])?;
        left -= want as u64;
    }
    out.flush()?;
    Ok(())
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
) -> Result<()> {
    let mut text = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: {}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
        if close { "close" } else { "keep-alive" }
    );
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str("\r\n");
    out.write_all(text.as_bytes())?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn ranges_follow_rfc_9110() {
        assert_eq!(range(None, 100), Range::Whole);
        assert_eq!(range(Some("bytes=0-1"), 100), Range::Part(0, 1));
        assert_eq!(range(Some("bytes=10-"), 100), Range::Part(10, 99));
        assert_eq!(range(Some("bytes=10-500"), 100), Range::Part(10, 99));
        assert_eq!(range(Some("bytes=-30"), 100), Range::Part(70, 99));
        assert_eq!(range(Some("bytes=-300"), 100), Range::Part(0, 99));
        assert_eq!(range(Some("bytes=100-"), 100), Range::Unsatisfiable);
        assert_eq!(range(Some("bytes=-0"), 100), Range::Unsatisfiable);
        assert_eq!(range(Some("bytes=0-1,5-6"), 100), Range::Unsatisfiable);
        // Invalid ones are ignored, as the RFC says.
        for invalid in ["items=0-1", "bytes=x-1", "bytes=5-2", "bytes=-"] {
            assert_eq!(range(Some(invalid), 100), Range::Whole, "{invalid}");
        }
    }

    #[test]
    fn grants_expire_and_stay_bounded_per_device() {
        let mut grants = Grants::default();
        let (token, expires) = grants.issue("d1", "m-a", 1_000).unwrap();
        assert_eq!(expires, 1_000 + URL_LIFETIME_MS);
        assert_eq!(token.len(), 43);
        let grant = grants.get(&token, 2_000).unwrap();
        assert_eq!((grant.device.as_str(), grant.blob.as_str()), ("d1", "m-a"));
        assert!(grants.get(&token, expires).is_none());
        let first = grants.issue("d1", "m-b", 3_000).unwrap().0;
        let other = grants.issue("d2", "m-b", 3_000).unwrap().0;
        for _ in 0..URLS_PER_DEVICE {
            grants.issue("d1", "m-c", 3_000).unwrap();
        }
        assert!(grants.get(&first, 3_000).is_none(), "the oldest went");
        assert!(
            grants.get(&other, 3_000).is_some(),
            "another device keeps its own"
        );
        assert_eq!(url("tok", "my clip.mp4"), "/media/tok/my%20clip.mp4");
        let meta = |mime: &str, name: Option<&str>| crate::media_store::Meta {
            mime: mime.into(),
            size: 1,
            width: 0,
            height: 0,
            duration_ms: None,
            frame_rate: None,
            name: name.map(str::to_owned),
            cues: None,
            topics: Vec::new(),
            owner: false,
            pinned_ms: 0,
        };
        // A track serves WebVTT, whatever the agent's file was.
        assert_eq!(
            url_name(&meta("text/vtt", Some("intro.narration.srt"))),
            "intro.narration.vtt"
        );
        assert_eq!(
            url_name(&meta("text/vtt", Some("intro.onscreen.vtt"))),
            "intro.onscreen.vtt"
        );
        assert_eq!(url_name(&meta("video/mp4", Some("intro.mp4"))), "intro.mp4");
        assert_eq!(url_name(&meta("audio/mpeg", None)), "media.mpeg");
    }

    struct Server {
        address: std::net::SocketAddr,
    }

    fn server(bytes: &'static [u8]) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                thread::spawn(move || {
                    assert!(is_media(&stream).unwrap());
                    let _ = serve(
                        stream,
                        |token| match token {
                            "good" => {
                                let dir = tempfile::tempdir().unwrap();
                                let path = dir.path().join("v.mp4");
                                std::fs::write(&path, bytes).unwrap();
                                Found::File {
                                    file: File::open(&path).unwrap(),
                                    meta: Meta {
                                        mime: "video/mp4".into(),
                                        size: bytes.len() as u64,
                                        width: 1,
                                        height: 1,
                                        duration_ms: Some(1),
                                        frame_rate: None,
                                        name: Some("clip é.mp4".into()),
                                        cues: None,
                                        topics: Vec::new(),
                                        owner: false,
                                        pinned_ms: 0,
                                    },
                                    etag: "m-1".into(),
                                    expires_ms: crate::app_devices::now_ms() + 60_000,
                                }
                            }
                            "gone" => Found::Gone,
                            _ => Found::Missing,
                        },
                        |token| token == "good",
                    );
                });
            }
        });
        Server { address }
    }

    /// Sends requests on one connection and reads every response whole.
    fn exchange(server: &Server, requests: &[&str]) -> Vec<(String, Vec<u8>)> {
        let mut stream = TcpStream::connect(server.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut responses = Vec::new();
        for request in requests {
            stream.write_all(request.as_bytes()).unwrap();
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            let head = String::from_utf8(head).unwrap();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("Content-Length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![
                0;
                if request.starts_with("HEAD") {
                    0
                } else {
                    length
                }
            ];
            stream.read_exact(&mut body).unwrap();
            responses.push((head, body));
        }
        responses
    }

    const BYTES: &[u8] = b"0123456789abcdefghij";

    #[test]
    fn downloads_are_asked_by_query_and_named_safely() {
        assert!(wants_download("/media/t/a.mp4?download"));
        assert!(wants_download("/media/t/a.mp4?download=1"));
        assert!(wants_download("/media/t/a.mp4?a=b&download=0#x"));
        assert!(!wants_download("/media/t/a.mp4"));
        assert!(!wants_download("/media/t/a.mp4#download"));
        assert!(!wants_download("/media/t/a.mp4?downloaded=1"));
        assert_eq!(
            attachment("say \"hi\"\\.mp4"),
            "attachment; filename=\"say _hi__.mp4\"; filename*=UTF-8''say%20%22hi%22%5C.mp4"
        );
        assert_eq!(
            attachment("Видео.mov"),
            "attachment; filename=\"_____.mov\"; filename*=UTF-8''%D0%92%D0%B8%D0%B4%D0%B5%D0%BE.mov"
        );
    }

    #[test]
    fn serves_whole_files_ranges_and_refusals_over_keep_alive() {
        let server = server(BYTES);
        let get = |range: &str| format!("GET /media/good/v.mp4 HTTP/1.1\r\nHost: x\r\n{range}\r\n");
        let probe = get("Range: bytes=0-1\r\n");
        let open = get("Range: bytes=2-\r\n");
        let suffix = get("Range: bytes=-3\r\n");
        let whole = get("");
        let late = get("Range: bytes=20-\r\n");
        let other = get("If-Range: \"m-2\"\r\nRange: bytes=0-1\r\n");
        let head = "HEAD /media/good/v.mp4 HTTP/1.1\r\n\r\n".to_owned();
        let responses = exchange(
            &server,
            &[&probe, &open, &suffix, &whole, &late, &other, &head],
        );
        let (status, body): (Vec<&str>, Vec<&[u8]>) = responses
            .iter()
            .map(|(head, body)| (head.lines().next().unwrap(), body.as_slice()))
            .unzip();
        assert_eq!(
            status,
            [
                "HTTP/1.1 206 Partial Content",
                "HTTP/1.1 206 Partial Content",
                "HTTP/1.1 206 Partial Content",
                "HTTP/1.1 200 OK",
                "HTTP/1.1 416 Range Not Satisfiable",
                "HTTP/1.1 200 OK",
                "HTTP/1.1 200 OK",
            ]
        );
        assert_eq!(body[0], b"01");
        // An open-ended range gets everything it asked for.
        assert_eq!(body[1], &BYTES[2..]);
        assert_eq!(body[2], b"hij");
        assert_eq!(body[3], BYTES);
        assert_eq!(body[5], BYTES);
        assert!(responses[0].0.contains("Content-Range: bytes 0-1/20\r\n"));
        assert!(responses[1].0.contains("Content-Range: bytes 2-19/20\r\n"));
        assert!(responses[4].0.contains("Content-Range: bytes */20\r\n"));
        for (head, _) in &responses {
            assert!(head.contains("Connection: keep-alive\r\n"), "{head}");
        }
        let full = &responses[3].0;
        for header in [
            "Content-Type: video/mp4\r\n",
            "Accept-Ranges: bytes\r\n",
            "ETag: \"m-1\"\r\n",
            "Content-Length: 20\r\n",
            "X-Content-Type-Options: nosniff\r\n",
        ] {
            assert!(full.contains(header), "{header}");
        }
        assert!(responses[6].0.contains("Content-Length: 20\r\n"));
        for (head, _) in &responses {
            assert!(!head.contains("Content-Disposition"), "{head}");
        }

        // Asked to save: the same bytes as an attachment, ranges included.
        let saved = exchange(
            &server,
            &[
                "GET /media/good/v.mp4?download=1 HTTP/1.1\r\n\r\n",
                "GET /media/good/v.mp4?x=1&download HTTP/1.1\r\nRange: bytes=0-1\r\n\r\n",
                "HEAD /media/good/v.mp4?download HTTP/1.1\r\n\r\n",
                "GET /media/good/v.mp4?downloads=1 HTTP/1.1\r\n\r\n",
            ],
        );
        let disposition = "Content-Disposition: attachment; filename=\"clip _.mp4\"; filename*=UTF-8''clip%20%C3%A9.mp4\r\n";
        for (head, _) in &saved[..3] {
            assert!(head.contains(disposition), "{head}");
        }
        assert_eq!(saved[0].1, BYTES);
        assert_eq!(saved[1].1, b"01");
        assert!(!saved[3].0.contains("Content-Disposition"));

        let refusals = exchange(
            &server,
            &[
                "GET /media/expired/v.mp4 HTTP/1.1\r\n\r\n",
                "GET /media/gone/v.mp4 HTTP/1.1\r\n\r\n",
                "POST /media/good/v.mp4 HTTP/1.1\r\nContent-Length: 0\r\n\r\n",
                "GET /media/good/v.mp4 HTTP/1.1\r\nConnection: close\r\n\r\n",
            ],
        );
        let status: Vec<&str> = refusals
            .iter()
            .map(|(head, _)| head.lines().next().unwrap())
            .collect();
        assert_eq!(
            status,
            [
                "HTTP/1.1 404 Not Found",
                "HTTP/1.1 410 Gone",
                "HTTP/1.1 405 Method Not Allowed",
                "HTTP/1.1 200 OK",
            ]
        );
        assert!(refusals[3].0.contains("Connection: close\r\n"));
    }

    /// Sends requests on one connection and reads everything until it closes.
    fn until_closed(server: &Server, requests: &str) -> String {
        let mut stream = TcpStream::connect(server.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(requests.as_bytes()).unwrap();
        let mut all = Vec::new();
        stream.read_to_end(&mut all).unwrap();
        String::from_utf8_lossy(&all).into_owned()
    }

    #[test]
    fn closes_unanswered_on_other_requests_and_bodies() {
        let server = server(BYTES);
        // A pooled connection carrying a web asset after a range: one answer, then closed.
        let answered = until_closed(
            &server,
            "GET /media/good/v.mp4 HTTP/1.1\r\nRange: bytes=0-1\r\n\r\nGET /assets/app.js HTTP/1.1\r\n\r\n",
        );
        assert_eq!(answered.matches("HTTP/1.1 ").count(), 1, "{answered}");
        assert!(
            answered.starts_with("HTTP/1.1 206") && answered.ends_with("01"),
            "{answered}"
        );
        let upgrade = until_closed(
            &server,
            "GET /media/good/v.mp4 HTTP/1.1\r\nRange: bytes=0-1\r\n\r\nGET /v1 HTTP/1.1\r\nUpgrade: websocket\r\n\r\n",
        );
        assert_eq!(upgrade.matches("HTTP/1.1 ").count(), 1, "{upgrade}");
        // A body is never taken for the next request.
        for request in [
            "GET /media/good/v.mp4 HTTP/1.1\r\nContent-Length: 39\r\n\r\nGET /media/good/v.mp4 HTTP/1.1\r\n\r\n",
            "GET /media/good/v.mp4 HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        ] {
            assert_eq!(until_closed(&server, request), "", "{request}");
        }
        assert!(
            until_closed(
                &server,
                "GET /media/good/v.mp4 HTTP/1.1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .starts_with("HTTP/1.1 200")
        );
    }

    #[test]
    fn tells_media_requests_from_the_rest() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        for (request, media) in [
            ("GET /media/abc/v.mp4 HTTP/1.1\r\n\r\n", true),
            ("HEAD /media/ HTTP/1.1\r\n\r\n", true),
            ("GET / HTTP/1.1\r\n\r\n", false),
            ("GET /v1 HTTP/1.1\r\nUpgrade: websocket\r\n\r\n", false),
            ("GET /mediaX HTTP/1.1\r\n\r\n", false),
        ] {
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (server, _) = listener.accept().unwrap();
            client.write_all(request.as_bytes()).unwrap();
            assert_eq!(is_media(&server).unwrap(), media, "{request}");
            // Nothing was consumed.
            let mut first = [0; 3];
            server.peek(&mut first).unwrap();
            assert_eq!(&first, &request.as_bytes()[..3]);
        }
    }
}
