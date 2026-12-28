//! One multipart upload, streamed, bounded by a deadline and a stop flag,
//! with no redirects, proxies, or pooled connections. A transient failure (the
//! connection, HTTP 408, 429, or 5xx) is tried again up to [`RETRIES`] times.
use anyhow::{Result, anyhow};
use serde::Deserialize;
use std::{
    collections::hash_map::RandomState,
    hash::BuildHasher,
    io::Read,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_RESPONSE_BYTES: u64 = 512 * 1024;
/// Tries after the first, waiting 1, 2, then 4 seconds, all within the deadline.
pub(crate) const RETRIES: u32 = 3;
const FIRST_WAIT: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 1000 });
/// What a try needs before the deadline to be worth starting.
const LEAST_TRY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 3000 });

/// Why one try failed, and whether another may succeed.
enum Failure {
    Transient(anyhow::Error),
    Final(anyhow::Error),
}

pub(crate) fn agent(timeout_seconds: u64, https_only: bool) -> ureq::Agent {
    vendetta_http::agent(
        vendetta_http::strict_direct(Duration::from_secs(timeout_seconds)).https_only(https_only),
    )
}

/// A header value marked sensitive so it never appears in diagnostics.
pub(crate) fn secret(value: &str, what: &str) -> Result<ureq::http::HeaderValue> {
    let mut value =
        ureq::http::HeaderValue::from_str(value).map_err(|_| anyhow!("{what} is invalid"))?;
    value.set_sensitive(true);
    Ok(value)
}

pub(crate) struct Upload<'a> {
    pub endpoint: &'a str,
    pub headers: Vec<(&'static str, ureq::http::HeaderValue)>,
    /// Text fields after the audio part, as name and validated value.
    pub fields: Vec<(&'static str, &'a str)>,
}

/// Post `wav` as the multipart `file` part and read the `text` of a JSON reply.
pub(crate) fn upload(
    agent: &ureq::Agent,
    upload: Upload,
    wav: &[u8],
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<String> {
    let mut wait = FIRST_WAIT;
    for retry in 0..=RETRIES {
        match try_upload(agent, &upload, wav, stop, deadline) {
            Ok(text) => return Ok(text),
            Err(Failure::Final(error)) => return Err(error),
            Err(Failure::Transient(error)) => {
                let resume = Instant::now() + wait;
                if retry == RETRIES || resume + LEAST_TRY >= deadline {
                    return Err(error.context(format!("tried {} times", retry + 1)));
                }
                while Instant::now() < resume {
                    crate::check_running(stop, deadline)?;
                    std::thread::sleep(Duration::from_millis(50));
                }
                wait *= 2;
            }
        }
    }
    unreachable!("the last try returns")
}

fn try_upload(
    agent: &ureq::Agent,
    upload: &Upload,
    wav: &[u8],
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<String, Failure> {
    let fail = Failure::Final;
    crate::check_running(stop, deadline).map_err(fail)?;
    let boundary = format!(
        "vendetta-{:016x}{:016x}",
        RandomState::new().hash_one(wav.len()),
        RandomState::new().hash_one(wav.len())
    );
    let prefix = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dictation.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    );
    let mut suffix = format!("\r\n--{boundary}");
    for (name, value) in &upload.fields {
        if value.contains(&boundary) {
            return Err(fail(anyhow!("Transcription field cannot be encoded")));
        }
        suffix.push_str(&format!(
            "\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n--{boundary}"
        ));
    }
    suffix.push_str("--\r\n");
    let mut request = agent
        .post(upload.endpoint)
        .config()
        .timeout_global(Some(deadline.saturating_duration_since(Instant::now())))
        .build()
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(
            "Content-Length",
            (prefix.len() + wav.len() + suffix.len()).to_string(),
        );
    for (name, value) in &upload.headers {
        request = request.header(*name, value.clone());
    }
    // Stream the already-owned WAV rather than building a second audio buffer.
    let mut body = CancellableReader {
        inner: prefix.as_bytes().chain(wav).chain(suffix.as_bytes()),
        stop,
        deadline,
    };
    let mut response = request
        .send(ureq::SendBody::from_reader(&mut body))
        // Never preserve HTTP error sources: they can contain headers/body fragments.
        .map_err(|_| Failure::Transient(anyhow!("Transcription transport failed")))?;
    crate::check_running(stop, deadline).map_err(fail)?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        let error = anyhow!("Transcription service rejected the request (HTTP {status})");
        return Err(if matches!(status, 408 | 429 | 500..=599) {
            Failure::Transient(error)
        } else if matches!(status, 401 | 403) {
            // Once its login is set right, it goes.
            Failure::Final(error)
        } else {
            Failure::Final(crate::NotHeard::new(error.to_string()).into())
        });
    }
    let reader = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .reader();
    let mut reader = CancellableReader {
        inner: reader,
        stop,
        deadline,
    };
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).map_err(|_| {
        Failure::Final(anyhow!(
            "Transcription response could not be read within limits"
        ))
    })?;
    crate::check_running(stop, deadline).map_err(fail)?;
    parse_response(&bytes).map_err(fail)
}

struct CancellableReader<'a, R> {
    inner: R,
    stop: &'a AtomicBool,
    deadline: Instant,
}

impl<R: Read> Read for CancellableReader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) || Instant::now() >= self.deadline {
            return Err(std::io::Error::other("Transcription stopped"));
        }
        self.inner.read(bytes)
    }
}

#[derive(Deserialize)]
struct Response {
    text: String,
}

pub(crate) fn parse_response(bytes: &[u8]) -> Result<String> {
    let response: Response = serde_json::from_slice(bytes)
        .map_err(|_| anyhow!("Transcription service returned an invalid response"))?;
    crate::bounded_text(response.text)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        io::{ErrorKind, Write},
        net::{SocketAddr, TcpListener, TcpStream},
        thread,
    };

    /// How long the stand-in waits for a request and its bytes.
    const WAIT: Duration = Duration::from_secs(3);

    pub(crate) fn accept(listener: &TcpListener) -> TcpStream {
        accept_within(listener, WAIT)
    }

    fn accept_within(listener: &TcpListener, wait: Duration) -> TcpStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + wait;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_write_timeout(Some(wait)).unwrap();
                    return stream;
                }
                Err(error)
                    if error.kind() == ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("Loopback request was not received: {error}"),
            }
        }
    }

    pub(crate) fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
        read_request_within(stream, WAIT)
    }

    fn read_request_within(stream: &mut TcpStream, wait: Duration) -> (String, Vec<u8>) {
        stream.set_read_timeout(Some(wait)).unwrap();
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            headers.push(byte[0]);
            assert!(headers.len() < 32 * 1024);
        }
        let headers = String::from_utf8(headers).unwrap();
        let length: usize = headers
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().unwrap())
            })
            .unwrap();
        assert!(length < 32 * 1024 * 1024);
        let mut body = vec![0; length];
        stream.read_exact(&mut body).unwrap();
        (headers, body)
    }

    /// A received request's headers and body.
    pub(crate) type Request = (String, Vec<u8>);

    /// A loopback service answering each of `count` requests with `body`,
    /// returning what it received.
    pub(crate) fn serve(
        count: usize,
        status: u16,
        body: String,
    ) -> (SocketAddr, thread::JoinHandle<Vec<Request>>) {
        serve_within(count, status, body, WAIT)
    }

    /// As [`serve`], waiting up to `wait` for each request: for callers that
    /// do much work between requests on a slow host.
    pub(crate) fn serve_within(
        count: usize,
        status: u16,
        body: String,
        wait: Duration,
    ) -> (SocketAddr, thread::JoinHandle<Vec<Request>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = vendetta_instance::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..count {
                let mut stream = accept_within(&listener, wait);
                requests.push(read_request_within(&mut stream, wait));
                write!(
                    stream,
                    "HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                let _ = stream.write_all(body.as_bytes());
            }
            requests
        });
        (address, server)
    }

    /// The multipart text fields after the audio, by name.
    pub(crate) fn fields(headers: &str, body: &[u8], wav: &[u8]) -> Vec<(String, String)> {
        let boundary = headers
            .lines()
            .find_map(|line| line.split_once("boundary=").map(|(_, b)| b))
            .unwrap();
        let prefix = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dictation.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        );
        assert_eq!(&body[..prefix.len()], prefix.as_bytes());
        assert_eq!(&body[prefix.len()..prefix.len() + wav.len()], wav);
        let rest = std::str::from_utf8(&body[prefix.len() + wav.len()..]).unwrap();
        let rest = rest
            .strip_prefix(&format!("\r\n--{boundary}"))
            .unwrap()
            .strip_suffix("--\r\n")
            .unwrap();
        rest.split(&format!("\r\n--{boundary}"))
            .filter(|part| !part.is_empty())
            .map(|part| {
                let part = part
                    .strip_prefix("\r\nContent-Disposition: form-data; name=\"")
                    .unwrap();
                let (name, value) = part.split_once("\"\r\n\r\n").unwrap();
                (name.to_owned(), value.to_owned())
            })
            .collect()
    }

    #[test]
    fn transcript_is_bounded_in_utf8_bytes_and_errors_hide_payloads() {
        let at_limit = "é".repeat(crate::MAX_TEXT_BYTES / 2);
        assert_eq!(
            parse_response(serde_json::json!({"text":at_limit}).to_string().as_bytes()).unwrap(),
            at_limit
        );
        // A silent segment's empty text is the whole recording's to judge.
        assert_eq!(
            parse_response(serde_json::json!({"text":" \n "}).to_string().as_bytes()).unwrap(),
            " \n "
        );
        for value in [
            serde_json::json!({"text":format!("{at_limit}é")}),
            serde_json::json!({"text":null,"error":"private-detail"}),
        ] {
            let error = parse_response(value.to_string().as_bytes()).unwrap_err();
            assert!(!format!("{error:#}").contains("private-detail"));
        }
        assert!(parse_response(b"private-non-json-response").is_err());
    }
}
