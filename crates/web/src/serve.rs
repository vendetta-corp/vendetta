//! One request for one of the packed files: its head read within limits, the file found by its
//! exact name, compressed for a browser that takes it, and sent with the page's policy.

use anyhow::{Result, bail};
use flate2::{Compression, write::GzEncoder};
use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::OnceLock,
    time::{Duration, Instant},
};

/// A request head larger than this is refused.
const MAX_HEAD: usize = 8 * 1024;
/// How long a client may take to send its request head.
const HEAD_DEADLINE: Duration = Duration::from_secs(5);
/// How long a client may take nothing of what is sent, and to take all of it.
const STALLED: Duration = Duration::from_secs(20);
const SEND_DEADLINE: Duration = Duration::from_secs(300);
const CHUNK: usize = 64 * 1024;

/// The page's policy, as the app plugin serves it, `{workers}` being where its hosts are.
const POLICY: &str = include_str!("../../../web/policy.txt");
/// Any host over TLS, and this device's own ports. The page narrows it to the hosts it is
/// paired with (web/src/model/apart.ts).
const HOSTS: &str =
    " https: wss: http://localhost:* ws://localhost:* http://127.0.0.1:* ws://127.0.0.1:*";
/// The service worker's own: it reads this address's files, and nothing else.
const WORKER_POLICY: &str = "default-src 'none'; connect-src 'self'";

struct File {
    path: &'static str,
    body: &'static [u8],
    /// Its gzip copy, made when first asked for.
    gzip: OnceLock<Vec<u8>>,
}

pub(crate) struct Site {
    files: Vec<File>,
    policy: String,
}

impl Site {
    pub(crate) fn new(files: &[(&'static str, &'static [u8])]) -> Site {
        Site {
            files: files
                .iter()
                .map(|&(path, body)| File {
                    path,
                    body,
                    gzip: OnceLock::new(),
                })
                .collect(),
            policy: POLICY.trim().replace(" {workers}", HOSTS),
        }
    }

    /// Answers the one request `stream` brings, then closes.
    pub(crate) fn answer(&self, mut stream: TcpStream) -> Result<()> {
        let head = read_head(&mut stream)?;
        stream.set_write_timeout(Some(STALLED))?;
        let mut line = head.lines().next().unwrap_or_default().split(' ');
        let (method, target) = (
            line.next().unwrap_or_default(),
            line.next().unwrap_or_default(),
        );
        let plain = ("Content-Type", "text/plain; charset=utf-8");
        if method != "GET" && method != "HEAD" {
            let headers = [plain, ("Allow", "GET, HEAD")];
            let body = b"Only GET and HEAD";
            return respond(&mut stream, "405 Method Not Allowed", &headers, body, false);
        }
        let head_only = method == "HEAD";
        let path = target.split(['?', '#']).next().unwrap_or_default();
        let path = if path == "/" { "/index.html" } else { path };
        let Some(file) = self.files.iter().find(|file| file.path == path) else {
            return respond(
                &mut stream,
                "404 Not Found",
                &[plain],
                b"Not found",
                head_only,
            );
        };
        let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
        // The built files' names change with their content.
        let cache = if path.starts_with("/assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        let mut headers = vec![
            ("Content-Type", content_type(extension)),
            ("Cache-Control", cache),
        ];
        match path {
            "/sw.js" => headers.push(("Content-Security-Policy", WORKER_POLICY)),
            _ if extension == "html" => headers.push(("Content-Security-Policy", &self.policy)),
            _ => {}
        }
        let mut body = file.body;
        if compressible(extension) {
            headers.push(("Vary", "Accept-Encoding"));
            if accepts_gzip(&head) {
                headers.push(("Content-Encoding", "gzip"));
                body = file.gzip.get_or_init(|| gzip(file.body));
            }
        }
        respond(&mut stream, "200 OK", &headers, body, head_only)
    }
}

fn read_head(stream: &mut TcpStream) -> Result<String> {
    let deadline = Instant::now() + HEAD_DEADLINE;
    let mut head = Vec::new();
    let mut buffer = [0; 1024];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            bail!("Request head timed out");
        }
        stream.set_read_timeout(Some(left))?;
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            bail!("closed");
        }
        head.extend_from_slice(&buffer[..read]);
        if let Some(end) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&head[..end]).into_owned());
        }
        if head.len() >= MAX_HEAD {
            bail!("Request head too large");
        }
    }
}

fn gzip(body: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(body)
        .and_then(|()| encoder.finish())
        .expect("writing to memory does not fail")
}

fn compressible(extension: &str) -> bool {
    matches!(
        extension,
        "html" | "js" | "mjs" | "css" | "json" | "webmanifest" | "svg" | "txt" | "wasm"
    )
}

/// Whether the request's `Accept-Encoding` takes gzip, not refused with `q=0`.
fn accepts_gzip(head: &str) -> bool {
    head.lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.trim().eq_ignore_ascii_case("accept-encoding"))
        .flat_map(|(_, value)| value.split(','))
        .any(|coding| {
            let mut parts = coding.split(';').map(str::trim);
            parts
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("gzip"))
                && parts.all(|parameter| {
                    parameter
                        .strip_prefix("q=")
                        .is_none_or(|q| q.parse::<f32>().is_ok_and(|q| q > 0.0))
                })
        })
}

fn content_type(extension: &str) -> &'static str {
    match extension {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn respond(
    stream: &mut TcpStream,
    status: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    head_only: bool,
) -> Result<()> {
    let mut text = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
        body.len()
    );
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str("\r\n");
    let deadline = Instant::now() + SEND_DEADLINE;
    stream.write_all(text.as_bytes())?;
    if !head_only {
        for chunk in body.chunks(CHUNK) {
            if Instant::now() >= deadline {
                bail!("Client too slow");
            }
            stream.write_all(chunk)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const SCRIPT: &[u8] = &[b'a'; 5000];

    fn site() -> Site {
        Site::new(&[
            (
                "/index.html",
                b"<!doctype html><html data-apart lang=\"en\">",
            ),
            ("/sw.js", b"self"),
            ("/manifest.webmanifest", b"{}"),
            ("/icon-192.png", b"png"),
            ("/assets/app-1.js", SCRIPT),
        ])
    }

    /// The answer's head as text and its body as sent.
    fn exchange(site: &Site, request: &[u8]) -> (String, Vec<u8>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.write_all(request).unwrap();
        let _ = site.answer(server);
        let mut answer = Vec::new();
        client.read_to_end(&mut answer).unwrap();
        let Some(end) = answer.windows(4).position(|w| w == b"\r\n\r\n") else {
            return (String::new(), answer);
        };
        let body = answer.split_off(end + 4);
        (String::from_utf8(answer).unwrap(), body)
    }

    fn get(site: &Site, target: &str, headers: &str) -> (String, Vec<u8>) {
        exchange(
            site,
            format!("GET {target} HTTP/1.1\r\nHost: x\r\n{headers}\r\n").as_bytes(),
        )
    }

    #[test]
    fn the_page_goes_with_a_policy_that_names_no_host() {
        let site = site();
        for target in ["/", "/?pair=x", "/index.html"] {
            let (head, body) = get(&site, target, "");
            assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
            assert!(head.contains("Content-Type: text/html; charset=utf-8\r\n"));
            assert!(head.contains("Cache-Control: no-cache\r\n"));
            assert!(head.contains("X-Content-Type-Options: nosniff\r\n"));
            assert!(head.contains("Content-Security-Policy: default-src 'self'; "));
            assert!(
                head.contains("connect-src 'self' blob: wss://api.elevenlabs.io https: wss: http://localhost:* ws://localhost:* http://127.0.0.1:* ws://127.0.0.1:*; "),
                "{head}"
            );
            assert!(head.contains("frame-ancestors 'none'"));
            assert!(!head.contains("{workers}"));
            assert!(body.starts_with(b"<!doctype html>"));
        }
        let (head, _) = get(&site, "/sw.js", "");
        assert!(
            head.contains("Content-Security-Policy: default-src 'none'; connect-src 'self'\r\n"),
            "{head}"
        );
        assert!(head.contains("Cache-Control: no-cache\r\n"));
    }

    #[test]
    fn files_go_by_their_exact_name() {
        let site = site();
        let (head, body) = get(&site, "/assets/app-1.js?v=1", "");
        assert!(head.contains("Cache-Control: public, max-age=31536000, immutable\r\n"));
        assert!(!head.contains("Content-Security-Policy"));
        assert_eq!(body, SCRIPT);
        let (head, _) = get(&site, "/manifest.webmanifest", "");
        assert!(head.contains("Content-Type: application/manifest+json\r\n"));
        for target in ["/assets", "/../sw.js", "//sw.js", "sw.js", "", "/v1"] {
            let (head, _) = get(&site, target, "");
            assert!(
                head.starts_with("HTTP/1.1 404 Not Found\r\n"),
                "{target}: {head}"
            );
        }
    }

    #[test]
    fn only_get_and_head_are_answered() {
        let site = site();
        let (head, body) = exchange(&site, b"HEAD /assets/app-1.js HTTP/1.1\r\n\r\n");
        assert!(head.contains("Content-Length: 5000\r\n") && body.is_empty());
        let (head, _) = exchange(&site, b"POST / HTTP/1.1\r\n\r\n");
        assert!(head.starts_with("HTTP/1.1 405"), "{head}");
        assert!(head.contains("Allow: GET, HEAD\r\n"));
    }

    #[test]
    fn text_goes_gzipped_to_browsers_that_take_it() {
        let site = site();
        let (head, body) = get(
            &site,
            "/assets/app-1.js",
            "Accept-Encoding: gzip, deflate, br\r\n",
        );
        assert!(head.contains("Content-Encoding: gzip\r\n"), "{head}");
        assert!(head.contains(&format!("Content-Length: {}\r\n", body.len())));
        let mut unpacked = Vec::new();
        flate2::read::GzDecoder::new(&body[..])
            .read_to_end(&mut unpacked)
            .unwrap();
        assert_eq!(unpacked, SCRIPT);
        for refused in [
            "",
            "Accept-Encoding: gzip;q=0, br\r\n",
            "Accept-Encoding: gzipped\r\n",
        ] {
            let (head, body) = get(&site, "/assets/app-1.js", refused);
            assert!(!head.contains("Content-Encoding"), "{refused}: {head}");
            assert!(head.contains("Vary: Accept-Encoding\r\n"));
            assert_eq!(body, SCRIPT);
        }
        let (head, _) = get(&site, "/icon-192.png", "Accept-Encoding: gzip\r\n");
        assert!(!head.contains("Content-Encoding") && !head.contains("Vary"));
    }

    #[test]
    fn an_endless_head_is_dropped_unanswered() {
        let (head, body) = exchange(&site(), &[b'a'; MAX_HEAD]);
        assert!(head.is_empty() && body.is_empty());
    }
}
