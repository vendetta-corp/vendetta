//! Just enough HTTP/1.1 for webhooks: one bounded request per connection, and
//! a JSON answer that closes it.
use std::io::{Read, Write};
use std::time::Instant;

/// The most a request's line and headers may take.
const MAX_HEAD: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;

pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, Vec<u8>)>,
    pub body: Vec<u8>,
}

/// What ends a request before it is read whole.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Malformed, or not HTTP/1.x.
    Bad,
    /// No `Content-Length`, or a body sent in chunks.
    LengthRequired,
    /// A body over the limit, refused before it is read.
    TooLarge,
    /// The head over its limit.
    HeadTooLarge,
    /// The sender stopped, or took too long.
    Incomplete,
}

impl Refusal {
    pub fn status(&self) -> (u16, &'static str) {
        match self {
            Self::Bad | Self::Incomplete => (400, "Bad Request"),
            Self::LengthRequired => (411, "Length Required"),
            Self::TooLarge => (413, "Content Too Large"),
            Self::HeadTooLarge => (431, "Request Header Fields Too Large"),
        }
    }
}

/// Reads one request whose body is at most `max_body` bytes, by `deadline`.
/// The stream's own read timeout bounds each read.
pub fn read(
    stream: &mut impl Read,
    max_body: usize,
    deadline: Instant,
) -> Result<Request, Refusal> {
    let mut buffer = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let head = loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        if buffer.len() > MAX_HEAD {
            return Err(Refusal::HeadTooLarge);
        }
        if Instant::now() >= deadline {
            return Err(Refusal::Incomplete);
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Err(Refusal::Incomplete),
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
        }
    };
    if head > MAX_HEAD {
        return Err(Refusal::HeadTooLarge);
    }
    let mut parsed = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut request = httparse::Request::new(&mut parsed);
    match request.parse(&buffer[..head]) {
        Ok(httparse::Status::Complete(_)) => {}
        Err(httparse::Error::TooManyHeaders) => return Err(Refusal::HeadTooLarge),
        _ => return Err(Refusal::Bad),
    }
    let (Some(method), Some(path)) = (request.method, request.path) else {
        return Err(Refusal::Bad);
    };
    let headers: Vec<(String, Vec<u8>)> = request
        .headers
        .iter()
        .map(|header| (header.name.to_owned(), header.value.to_vec()))
        .collect();
    if named(&headers, "Transfer-Encoding").next().is_some() {
        return Err(Refusal::LengthRequired);
    }
    let length = {
        let mut lengths = named(&headers, "Content-Length");
        (lengths.next(), lengths.next())
    };
    let length = match length {
        (None, _) if method != "POST" => 0,
        (Some((_, value)), None) => std::str::from_utf8(value)
            .ok()
            .filter(|text| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|text| text.parse::<usize>().ok())
            .ok_or(Refusal::Bad)?,
        (None, _) => return Err(Refusal::LengthRequired),
        // Two lengths can smuggle a second request.
        (Some(_), Some(_)) => return Err(Refusal::Bad),
    };
    if length > max_body {
        return Err(Refusal::TooLarge);
    }
    let mut body = buffer[head..].to_vec();
    if body.len() > length {
        return Err(Refusal::Bad);
    }
    while body.len() < length {
        if Instant::now() >= deadline {
            return Err(Refusal::Incomplete);
        }
        let want = (length - body.len()).min(chunk.len());
        match stream.read(&mut chunk[..want]) {
            Ok(0) | Err(_) => return Err(Refusal::Incomplete),
            Ok(count) => body.extend_from_slice(&chunk[..count]),
        }
    }
    Ok(Request {
        method: method.to_owned(),
        path: path.to_owned(),
        headers,
        body,
    })
}

/// The first header called `name`, in any case, as text.
pub fn header<'a>(headers: &'a [(String, Vec<u8>)], name: &'a str) -> Option<&'a str> {
    named(headers, name)
        .next()
        .and_then(|(_, value)| std::str::from_utf8(value).ok())
        .map(str::trim)
}

/// The headers called `name`, in any case.
fn named<'a>(
    headers: &'a [(String, Vec<u8>)],
    name: &'a str,
) -> impl Iterator<Item = &'a (String, Vec<u8>)> {
    headers
        .iter()
        .filter(move |(header, _)| header.eq_ignore_ascii_case(name))
}

/// An answer: a status and a JSON body, with `Retry-After` when given.
pub struct Response {
    pub status: u16,
    pub reason: &'static str,
    pub body: serde_json::Value,
    pub retry_after: Option<u64>,
}

impl Response {
    pub fn new(status: u16, reason: &'static str, body: serde_json::Value) -> Self {
        Self {
            status,
            reason,
            body,
            retry_after: None,
        }
    }

    pub fn error(status: u16, reason: &'static str) -> Self {
        Self::new(status, reason, serde_json::json!({"error": reason}))
    }

    pub fn write(&self, stream: &mut impl Write) -> std::io::Result<()> {
        let body = self.body.to_string();
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n",
            self.status,
            self.reason,
            body.len()
        );
        if let Some(seconds) = self.retry_after {
            head.push_str(&format!("Retry-After: {seconds}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(body.as_bytes())?;
        stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn parse(raw: &[u8], max: usize) -> Result<Request, Refusal> {
        read(&mut &raw[..], max, Instant::now() + Duration::from_secs(5))
    }

    #[test]
    fn reads_a_post_with_its_exact_body() {
        let request = parse(
            b"POST /hooks/deploy HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nX-Hub-Signature-256: sha256=00\r\n\r\nhello",
            64,
        )
        .unwrap();
        assert_eq!(
            (request.method.as_str(), request.path.as_str()),
            ("POST", "/hooks/deploy")
        );
        assert_eq!(request.body, b"hello");
        assert!(
            request
                .headers
                .iter()
                .any(|(name, value)| name == "X-Hub-Signature-256" && value == b"sha256=00")
        );
    }

    #[test]
    fn refuses_what_it_cannot_bound() {
        assert_eq!(
            parse(b"POST / HTTP/1.1\r\nContent-Length: 65\r\n\r\n", 64).err(),
            Some(Refusal::TooLarge)
        );
        assert_eq!(
            parse(b"POST / HTTP/1.1\r\n\r\n", 64).err(),
            Some(Refusal::LengthRequired)
        );
        assert_eq!(
            parse(
                b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
                64
            )
            .err(),
            Some(Refusal::LengthRequired)
        );
        assert_eq!(
            parse(
                b"POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx",
                64
            )
            .err(),
            Some(Refusal::Bad)
        );
        assert_eq!(
            parse(b"POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n", 64).err(),
            Some(Refusal::Bad)
        );
        assert_eq!(
            parse(b"POST / HTTP/1.1\r\nContent-Length: 2\r\n\r\nabc", 64).err(),
            Some(Refusal::Bad)
        );
        assert_eq!(
            parse(b"POST / HTTP/1.1\r\nContent-Length: 9\r\n\r\nshort", 64).err(),
            Some(Refusal::Incomplete)
        );
        let mut long = b"POST / HTTP/1.1\r\n".to_vec();
        long.extend(std::iter::repeat_n(b'a', MAX_HEAD + 1));
        assert_eq!(parse(&long, 64).err(), Some(Refusal::HeadTooLarge));
        assert_eq!(parse(b"garbage\r\n\r\n", 64).err(), Some(Refusal::Bad));
        assert!(parse(b"GET /health HTTP/1.1\r\n\r\n", 64).is_ok());
    }
}
