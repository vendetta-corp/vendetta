//! HTTP/1.1 as the proxies relay it: request heads read within deadlines,
//! bodies framed one way only and copied raw as they arrive, and the upstream
//! they go to, over TLS or plain HTTP to loopback.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{BufRead, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::Arc,
    time::{Duration, Instant},
};

/// The largest request body.
pub const MAX_BODY: u64 = 64 * 1024 * 1024;
const MAX_HEAD: usize = 64 * 1024;
const MAX_HEADERS: usize = 128;
/// A response idle this long ends.
const IDLE: Duration = Duration::from_secs(600);
/// A client between requests, idle this long, is closed: an idle connection
/// holds a slot of its uid's.
pub const HEAD_IDLE: Duration = Duration::from_secs(30);
/// From its first byte, a request head must be whole within this.
pub const HEAD_DEADLINE: Duration = Duration::from_secs(10);
/// Each wait for a request head's bytes, so its deadlines are checked.
pub const HEAD_READ: Duration = Duration::from_millis(500);
/// Each wait for a request body's bytes.
pub const BODY_READ: Duration = Duration::from_secs(60);
const CONNECT: Duration = Duration::from_secs(30);
/// Where requests go: `https://host[:port]`, or plain `http://` to loopback
/// for tests.
#[derive(Clone)]
pub struct Upstream {
    pub host: String,
    pub port: u16,
    pub tls: Option<Arc<rustls::ClientConfig>>,
}

impl Upstream {
    pub fn parse(url: &str) -> Result<Self> {
        let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            bail!("The upstream must be an https:// URL");
        };
        let authority = rest.trim_end_matches('/');
        ensure!(
            !authority.is_empty() && !authority.contains('/') && !authority.contains('@'),
            "The upstream is a scheme and host, such as https://api.anthropic.com"
        );
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !host.ends_with(']') || authority.starts_with('[') => {
                (host.to_owned(), port.parse().context("upstream port")?)
            }
            _ => (authority.to_owned(), if tls { 443 } else { 80 }),
        };
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        if !tls {
            let loopback = host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback());
            ensure!(
                loopback,
                "The upstream may use http:// only to a loopback address"
            );
        }
        let tls = tls.then(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("ring supports the default versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
            Arc::new(config)
        });
        Ok(Self { host, port, tls })
    }

    /// The `Host` header's value.
    pub fn authority(&self) -> String {
        let default = if self.tls.is_some() { 443 } else { 80 };
        if self.port == default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn connect(&self) -> Result<Box<dyn Stream>> {
        let address = (self.host.as_str(), self.port)
            .to_socket_addrs()?
            .next()
            .context("The upstream has no address")?;
        let tcp = TcpStream::connect_timeout(&address, CONNECT)?;
        tcp.set_read_timeout(Some(IDLE))?;
        tcp.set_write_timeout(Some(Duration::from_secs(60)))?;
        tcp.set_nodelay(true)?;
        match &self.tls {
            None => Ok(Box::new(tcp)),
            Some(config) => {
                let name = rustls::pki_types::ServerName::try_from(self.host.clone())?;
                let connection = rustls::ClientConnection::new(config.clone(), name)?;
                Ok(Box::new(rustls::StreamOwned::new(connection, tcp)))
            }
        }
    }
}

pub trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, Vec<u8>)>,
}

/// Reads one request head; `Ok(None)` at a clean end between requests, or
/// when no request starts within `idle`. Once one starts, its whole head must
/// come within [`HEAD_DEADLINE`]: a connection that trickles a head never
/// holds its slot for long. The stream's read timeout must be at most
/// [`HEAD_READ`], so each wait ends in time to check.
pub fn read_head(
    reader: &mut impl BufRead,
    idle: Duration,
    deadline: Duration,
) -> Result<Option<Request>> {
    let waiting = Instant::now();
    let mut started: Option<Instant> = None;
    let mut head = Vec::new();
    loop {
        match started {
            None if waiting.elapsed() >= idle => return Ok(None),
            Some(at) => ensure!(at.elapsed() < deadline, "The request head came too slowly"),
            None => {}
        }
        let available = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        if available.is_empty() {
            ensure!(head.is_empty(), "The request ended inside its head");
            return Ok(None);
        }
        started.get_or_insert_with(Instant::now);
        let (take, line_end) = match available.iter().position(|&byte| byte == b'\n') {
            Some(at) => (at + 1, true),
            None => (available.len(), false),
        };
        let line_start = head
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |at| at + 1);
        head.extend_from_slice(&available[..take]);
        reader.consume(take);
        ensure!(head.len() <= MAX_HEAD, "The request head is too large");
        if !line_end {
            continue;
        }
        let line = &head[line_start..];
        if line == b"\r\n" || line == b"\n" {
            if line_start == 0 {
                // A stray line between requests.
                head.clear();
                started = None;
                continue;
            }
            break;
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut parsed = httparse::Request::new(&mut headers);
    ensure!(
        parsed.parse(&head)?.is_complete(),
        "Incomplete request head"
    );
    ensure!(parsed.version == Some(1), "Only HTTP/1.1");
    Ok(Some(Request {
        method: parsed.method.unwrap_or_default().to_owned(),
        target: parsed.path.unwrap_or_default().to_owned(),
        headers: parsed
            .headers
            .iter()
            .map(|header| (header.name.to_owned(), header.value.to_vec()))
            .collect(),
    }))
}

pub fn header<'a>(headers: &'a [(String, Vec<u8>)], name: &str) -> Option<&'a [u8]> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_slice())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Framing {
    None,
    Length(u64),
    Chunked,
    Close,
}

/// A request's body framing, refused when it could be read two ways: both
/// `Transfer-Encoding` and `Content-Length`, either twice, a coding other than
/// `chunked`, or a length that is not plain digits.
pub fn request_framing(headers: &[(String, Vec<u8>)]) -> Result<Framing> {
    let named = |name: &str| {
        headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_slice())
            .collect::<Vec<_>>()
    };
    let (codings, lengths) = (named("transfer-encoding"), named("content-length"));
    ensure!(
        codings.is_empty() || lengths.is_empty(),
        "AMBIGUOUS: both Transfer-Encoding and Content-Length"
    );
    ensure!(codings.len() <= 1, "AMBIGUOUS: Transfer-Encoding twice");
    ensure!(lengths.len() <= 1, "AMBIGUOUS: Content-Length twice");
    if let Some(coding) = codings.first() {
        ensure!(
            coding.trim_ascii().eq_ignore_ascii_case(b"chunked"),
            "AMBIGUOUS: a transfer coding other than chunked"
        );
        return Ok(Framing::Chunked);
    }
    if let Some(length) = lengths.first() {
        let text = std::str::from_utf8(length.trim_ascii()).unwrap_or("");
        ensure!(
            !text.is_empty() && text.len() <= 19 && text.bytes().all(|byte| byte.is_ascii_digit()),
            "AMBIGUOUS: a Content-Length that is not a number"
        );
        return Ok(Framing::Length(text.parse()?));
    }
    Ok(Framing::None)
}

pub fn framing(headers: &[(String, Vec<u8>)], request: bool) -> Result<Framing> {
    if let Some(encoding) = header(headers, "transfer-encoding") {
        ensure!(
            String::from_utf8_lossy(encoding)
                .trim()
                .eq_ignore_ascii_case("chunked"),
            "Only chunked transfer encoding"
        );
        return Ok(Framing::Chunked);
    }
    if let Some(length) = header(headers, "content-length") {
        let length: u64 = std::str::from_utf8(length)?.trim().parse()?;
        return Ok(Framing::Length(length));
    }
    Ok(if request {
        Framing::None
    } else {
        Framing::Close
    })
}

/// Copies one framed body, raw, from `source` to `sink`, flushing after each
/// read so a stream reaches the client as it arrives. Decoded bytes go to
/// `tap`. Returns the decoded size.
pub fn relay(
    framing: Framing,
    source: &mut impl BufRead,
    sink: &mut impl Write,
    limit: Option<u64>,
    tap: &mut dyn FnMut(&[u8]),
) -> Result<u64> {
    let mut buffer = vec![0u8; 16 * 1024];
    match framing {
        Framing::None => Ok(0),
        Framing::Length(length) => {
            if let Some(limit) = limit {
                ensure!(length <= limit, "TOO_LARGE");
            }
            copy(&mut buffer, source, sink, length, tap)
        }
        Framing::Chunked => {
            let mut total = 0u64;
            loop {
                let mut line = Vec::new();
                source.by_ref().take(4096).read_until(b'\n', &mut line)?;
                ensure!(line.ends_with(b"\n"), "Bad chunk size line");
                sink.write_all(&line)?;
                let size_text = std::str::from_utf8(&line)?.trim();
                let size =
                    u64::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)?;
                if size == 0 {
                    // Trailers, then the empty line.
                    loop {
                        let mut trailer = Vec::new();
                        source.by_ref().take(8192).read_until(b'\n', &mut trailer)?;
                        ensure!(trailer.ends_with(b"\n"), "Bad trailer");
                        sink.write_all(&trailer)?;
                        if trailer == b"\r\n" || trailer == b"\n" {
                            break;
                        }
                    }
                    sink.flush()?;
                    return Ok(total);
                }
                total += size;
                if let Some(limit) = limit {
                    ensure!(total <= limit, "TOO_LARGE");
                }
                copy(&mut buffer, source, sink, size, tap)?;
                let mut end = [0u8; 2];
                source.read_exact(&mut end)?;
                ensure!(&end == b"\r\n", "Bad chunk end");
                sink.write_all(&end)?;
                sink.flush()?;
            }
        }
        Framing::Close => {
            let mut total = 0;
            loop {
                let read = source.read(&mut buffer)?;
                if read == 0 {
                    return Ok(total);
                }
                sink.write_all(&buffer[..read])?;
                sink.flush()?;
                tap(&buffer[..read]);
                total += read as u64;
            }
        }
    }
}

fn copy(
    buffer: &mut [u8],
    source: &mut impl BufRead,
    sink: &mut impl Write,
    mut left: u64,
    tap: &mut dyn FnMut(&[u8]),
) -> Result<u64> {
    let mut total = 0;
    while left > 0 {
        let want = buffer.len().min(left as usize);
        let read = source.read(&mut buffer[..want])?;
        ensure!(read > 0, "The body ended early");
        sink.write_all(&buffer[..read])?;
        sink.flush()?;
        tap(&buffer[..read]);
        left -= read as u64;
        total += read as u64;
    }
    Ok(total)
}

pub type Headers = Vec<(String, Vec<u8>)>;

/// The upstream's response head: status, reason, and headers.
pub fn read_response_head(upstream: &mut impl BufRead) -> Result<(u16, String, Headers)> {
    let mut response_head = Vec::new();
    loop {
        let start = response_head.len();
        let read = upstream
            .by_ref()
            .take(MAX_HEAD as u64)
            .read_until(b'\n', &mut response_head)?;
        ensure!(read > 0, "The upstream closed before answering");
        ensure!(
            response_head.len() <= MAX_HEAD,
            "The response head is too large"
        );
        if &response_head[start..] == b"\r\n" {
            break;
        }
    }
    let mut parsed_headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut parsed = httparse::Response::new(&mut parsed_headers);
    ensure!(
        parsed.parse(&response_head)?.is_complete(),
        "Incomplete response head"
    );
    Ok((
        parsed.code.unwrap_or(502),
        parsed.reason.unwrap_or("").to_owned(),
        parsed
            .headers
            .iter()
            .map(|header| (header.name.to_owned(), header.value.to_vec()))
            .collect(),
    ))
}

/// Reads and drops a request body the proxy answers itself.
pub fn discard(framing: Framing, reader: &mut impl BufRead) -> Result<()> {
    relay(
        framing,
        reader,
        &mut std::io::sink(),
        Some(MAX_BODY),
        &mut |_| {},
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

    #[test]
    fn chunked_bodies_relay_raw_and_decode_for_the_tap() {
        let raw = b"5\r\nhello\r\n6;x=y\r\n world\r\n0\r\nT: v\r\n\r\nNEXT";
        let mut source = BufReader::new(&raw[..]);
        let mut sink = Vec::new();
        let mut seen = Vec::new();
        let total = relay(Framing::Chunked, &mut source, &mut sink, None, &mut |b| {
            seen.extend_from_slice(b)
        })
        .unwrap();
        assert_eq!(total, 11);
        assert_eq!(seen, b"hello world");
        assert_eq!(sink, &raw[..raw.len() - 4]);
        let mut rest = Vec::new();
        source.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"NEXT");
        let mut source = BufReader::new(&b"ff\r\n"[..]);
        let error = relay(
            Framing::Chunked,
            &mut source,
            &mut Vec::new(),
            Some(10),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "TOO_LARGE");
        let error = relay(
            Framing::Length(11),
            &mut BufReader::new(&b""[..]),
            &mut Vec::new(),
            Some(10),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "TOO_LARGE");
    }

    #[test]
    fn a_length_body_flushes_each_read() {
        struct Counting(Vec<u8>, usize);
        impl Write for Counting {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.1 += 1;
                Ok(())
            }
        }
        let mut sink = Counting(Vec::new(), 0);
        let body = vec![7u8; 40 * 1024];
        relay(
            Framing::Length(body.len() as u64),
            &mut BufReader::with_capacity(16, &body[..]),
            &mut sink,
            None,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(sink.0, body);
        assert!(sink.1 >= 3, "flushed {} times", sink.1);
    }

    #[test]
    fn upstreams_are_https_or_loopback_http() {
        let upstream = Upstream::parse("https://api.anthropic.com").unwrap();
        assert_eq!(
            (
                upstream.host.as_str(),
                upstream.port,
                upstream.authority().as_str()
            ),
            ("api.anthropic.com", 443, "api.anthropic.com")
        );
        assert!(upstream.tls.is_some());
        let local = Upstream::parse("http://127.0.0.1:8765").unwrap();
        assert_eq!(
            (local.port, local.authority().as_str()),
            (8765, "127.0.0.1:8765")
        );
        assert!(Upstream::parse("http://example.com").is_err());
        assert!(Upstream::parse("ftp://x").is_err());
        assert!(Upstream::parse("https://a/b").is_err());
    }
}
