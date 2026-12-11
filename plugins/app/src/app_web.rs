//! The web client's built files, served on the app endpoint's own port so the
//! page and its WebSocket share an origin behind the private proxy. Only plain
//! GET and HEAD requests for files inside the web folder are answered; anything
//! asking to upgrade goes on to the WebSocket handshake.
use crate::app_wire as wire;
use anyhow::{Context, Result, bail};
use std::{
    collections::HashMap,
    io::{ErrorKind, Read, Write},
    net::TcpStream,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

/// A request head larger than this is refused.
const MAX_HEAD: usize = 8 * 1024;
/// How long a client may take to send its request head.
const HEAD_DEADLINE: Duration = Duration::from_secs(5);
/// How long sending one file may take in all, however slowly the client reads.
const SEND_DEADLINE: Duration = Duration::from_secs(30);
const MAX_FILE: u64 = 16 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
/// How many files' compressed copies are kept: a build is a page, one script,
/// one stylesheet, and a few small files.
const COMPRESSED: usize = 16;

/// The page's policy; `{workers}` is where the workers it may fall back to go. `connect-src`
/// names ElevenLabs' agent WebSocket, which a voice call streams to.
const PAGE_POLICY: &str = include_str!("../../../web/policy.txt");

/// The page's policy, letting it reach the coordinator's `workers` and their media,
/// and nothing else beyond its own origin.
pub(crate) fn page_policy(workers: &[wire::WorkerAddress]) -> String {
    let mut sources = String::new();
    for worker in workers {
        if let Some((socket, web)) = worker.url.as_deref().and_then(worker_origins)
            && !sources.contains(&format!(" {socket} "))
        {
            sources.push_str(&format!(" {socket} {web} "));
        }
    }
    let sources: Vec<&str> = sources.split_whitespace().collect();
    let sources = if sources.is_empty() {
        String::new()
    } else {
        format!(" {}", sources.join(" "))
    };
    PAGE_POLICY.trim().replace(" {workers}", &sources)
}

/// A worker endpoint's socket and web origins, only for a plain `ws(s)://host[:port]/…`
/// whose host is a DNS name or an address: nothing it holds can widen the policy.
fn worker_origins(url: &str) -> Option<(String, String)> {
    let (scheme, web, rest) = match url.strip_prefix("wss://") {
        Some(rest) => ("wss", "https", rest),
        None => ("ws", "http", url.strip_prefix("ws://")?),
    };
    let authority = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.starts_with('[') || host.ends_with(']') => (host, Some(port)),
        _ => (authority.as_str(), None),
    };
    let address = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .is_some_and(|inner| inner.parse::<std::net::Ipv6Addr>().is_ok());
    let name = host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    if !(address || name) {
        return None;
    }
    let authority = match port {
        Some(port) => {
            let port: u16 = port.parse().ok().filter(|port| *port > 0)?;
            format!("{host}:{port}")
        }
        None => host.to_string(),
    };
    Some((
        format!("{scheme}://{authority}"),
        format!("{web}://{authority}"),
    ))
}

/// The folder to serve: the configured one, or the default install location
/// when it holds a built client. Always canonical, so containment checks hold.
pub(crate) fn root(configured: Option<&Path>) -> Result<Option<PathBuf>> {
    let folder = match configured {
        Some(path) => expand(path),
        None => {
            let Some(default) = default_folder() else {
                return Ok(None);
            };
            if !default.join("index.html").is_file() {
                return Ok(None);
            }
            default
        }
    };
    let canonical = folder
        .canonicalize()
        .with_context(|| format!("plugins.app.web: {} is not readable", folder.display()))?;
    if !canonical.is_dir() {
        bail!("plugins.app.web must be a folder");
    }
    Ok(Some(canonical))
}

fn default_folder() -> Option<PathBuf> {
    if let Some(data) = vendetta_protocol::dirs::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(data).join("vendetta/web"));
    }
    vendetta_protocol::dirs::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".local/share/vendetta/web"))
}

fn expand(path: &Path) -> PathBuf {
    match (
        path.strip_prefix("~"),
        vendetta_protocol::dirs::var_os("HOME"),
    ) {
        (Ok(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => path.to_path_buf(),
    }
}

/// Reads the request head without consuming it. A request that asks to upgrade
/// to a WebSocket returns `None` and is left for the handshake.
pub(crate) fn page_request(stream: &TcpStream) -> Result<Option<usize>> {
    let deadline = Instant::now() + HEAD_DEADLINE;
    let mut buffer = vec![0; MAX_HEAD];
    loop {
        let read = match stream.peek(&mut buffer) {
            Ok(0) => bail!("closed"),
            Ok(read) => read,
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => 0,
            Err(error) => return Err(error.into()),
        };
        if let Some(end) = buffer[..read].windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..end]).to_ascii_lowercase();
            let upgrade = head
                .lines()
                .skip(1)
                .filter_map(|line| line.split_once(':'))
                .any(|(name, value)| name.trim() == "upgrade" && value.trim() == "websocket");
            return Ok((!upgrade).then_some(end + 4));
        }
        if read == MAX_HEAD {
            bail!("Request head too large");
        }
        if Instant::now() >= deadline {
            bail!("Request head timed out");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Answers one plain request for a file in `root`, then closes.
/// A page request where no web client is installed: said, not dropped, so
/// what checks the endpoint (`people add`'s wait) sees it answer.
pub(crate) fn none_installed(mut stream: TcpStream, head_length: usize) -> Result<()> {
    let mut head = vec![0; head_length];
    stream.read_exact(&mut head)?;
    let head = String::from_utf8_lossy(&head);
    let method = head.split(' ').next().unwrap_or_default();
    respond(
        &mut stream,
        "404 Not Found",
        &[("Content-Type", "text/plain; charset=utf-8")],
        b"No web client is installed here",
        method == "HEAD",
    )
}

pub(crate) fn serve(
    mut stream: TcpStream,
    root: &Path,
    head_length: usize,
    policy: &str,
) -> Result<()> {
    let mut head = vec![0; head_length];
    stream.read_exact(&mut head)?;
    let head = String::from_utf8_lossy(&head);
    let mut parts = head.lines().next().unwrap_or_default().split(' ');
    let (method, target) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    if method != "GET" && method != "HEAD" {
        return respond(
            &mut stream,
            "405 Method Not Allowed",
            &[("Allow", "GET, HEAD")],
            b"",
            false,
        );
    }
    if let Some((kind, body)) = pin_file(target) {
        return respond(
            &mut stream,
            "200 OK",
            &[("Content-Type", kind), ("Cache-Control", "no-cache")],
            &body,
            method == "HEAD",
        );
    }
    let Some(file) = resolve(root, target) else {
        return respond(
            &mut stream,
            "404 Not Found",
            &[("Content-Type", "text/plain; charset=utf-8")],
            b"Not found",
            method == "HEAD",
        );
    };
    let extension = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    // Text goes compressed to a browser that takes it: the client's script and
    // stylesheet are a third of their size, the most of a first load.
    let gzip = compressible(extension) && accepts_gzip(&head);
    let body = if gzip {
        compressed(&file)?
    } else {
        Arc::new(std::fs::read(&file)?)
    };
    let immutable = file
        .parent()
        .is_some_and(|parent| parent.file_name().is_some_and(|name| name == "assets"));
    let mut headers = vec![
        ("Content-Type", content_type(extension)),
        (
            "Cache-Control",
            if immutable {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            },
        ),
    ];
    if extension == "html" {
        headers.push(("Content-Security-Policy", policy));
    }
    if compressible(extension) {
        headers.push(("Vary", "Accept-Encoding"));
    }
    if gzip {
        headers.push(("Content-Encoding", "gzip"));
    }
    respond(&mut stream, "200 OK", &headers, &body, method == "HEAD")
}

/// The longest title a pin's manifest names.
const MAX_PIN_TITLE: usize = 120;

/// A Home Screen pin's web app, made from its link alone, so nothing of the
/// owner's is read for a request that needs no pairing: `/pin.webmanifest?page=
/// PAGE&title=TITLE` names the app and opens `/?pin=PAGE` standalone, and
/// `/pin-icon.svg?title=TITLE` draws its icon, the title's first letter on
/// Vendetta's tile.
pub(crate) fn pin_file(target: &str) -> Option<(&'static str, Vec<u8>)> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let query = query.split('#').next().unwrap_or_default();
    let param = |key: &str| {
        query.split('&').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == key)
                .then(|| vendetta_protocol::percent_decode(&value.replace('+', " ")))
                .flatten()
        })
    };
    let title: String = param("title")
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_PIN_TITLE)
        .collect();
    let title = if title.is_empty() {
        "Vendetta".to_owned()
    } else {
        title
    };
    let encode = |text: &str| {
        text.bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (byte as char).to_string()
                }
                _ => format!("%{byte:02X}"),
            })
            .collect::<String>()
    };
    match path {
        "/pin.webmanifest" => {
            let page = param("page").filter(|page| {
                !page.is_empty()
                    && page.len() <= 200
                    && !page.starts_with('.')
                    && !page.chars().any(|ch| ch == '/' || ch.is_control())
            })?;
            let start = format!("/?pin={}", encode(&page));
            let icon = format!("/pin-icon.svg?title={}", encode(&title));
            let short: String = title.chars().take(12).collect();
            let manifest = serde_json::json!({
                "id": start,
                "name": title,
                "short_name": short,
                "start_url": start,
                "scope": "/",
                "display": "standalone",
                "background_color": "#141518",
                "theme_color": "#141518",
                "icons": [{"src": icon, "sizes": "any", "type": "image/svg+xml", "purpose": "any"}],
            });
            Some((
                "application/manifest+json",
                manifest.to_string().into_bytes(),
            ))
        }
        "/pin-icon.svg" => {
            let letter: String = title
                .chars()
                .find(|ch| ch.is_alphanumeric())
                .map_or("V".into(), |ch| ch.to_uppercase().collect());
            let letter = match letter.as_str() {
                "&" => "&amp;".to_owned(),
                "<" => "&lt;".to_owned(),
                _ => letter,
            };
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 512 512\">\
                 <rect width=\"512\" height=\"512\" fill=\"#141518\"/>\
                 <rect x=\"176\" y=\"392\" width=\"160\" height=\"16\" fill=\"#ff4d5e\"/>\
                 <text x=\"256\" y=\"330\" text-anchor=\"middle\" fill=\"#edeef0\" \
                 font-family=\"-apple-system, system-ui, sans-serif\" font-size=\"260\" \
                 font-weight=\"600\">{letter}</text></svg>"
            );
            Some(("image/svg+xml", svg.into_bytes()))
        }
        _ => None,
    }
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

/// A file's gzip copy, compressed once per version of the file: the folder is
/// read on every request, so a reinstalled client is served as soon as it lands.
fn compressed(file: &Path) -> Result<Arc<Vec<u8>>> {
    type Copies = Mutex<HashMap<PathBuf, ((u64, u64, i64, i64), Arc<Vec<u8>>)>>;
    static COPIES: OnceLock<Copies> = OnceLock::new();
    let metadata = std::fs::metadata(file)?;
    let version = (
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
    );
    let copies = COPIES.get_or_init(Default::default);
    if let Some((held, copy)) = copies.lock().unwrap().get(file)
        && *held == version
    {
        return Ok(copy.clone());
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(&std::fs::read(file)?)?;
    let copy = Arc::new(encoder.finish()?);
    let mut copies = copies.lock().unwrap();
    if copies.len() >= COMPRESSED && !copies.contains_key(file) {
        copies.clear();
    }
    copies.insert(file.to_path_buf(), (version, copy.clone()));
    Ok(copy)
}

/// The file a request path names, only when it is a regular file inside `root`
/// after every symlink is resolved.
pub(crate) fn resolve(root: &Path, target: &str) -> Option<PathBuf> {
    let path = target.split(['?', '#']).next()?;
    let decoded = vendetta_protocol::percent_decode(path)?;
    if !decoded.starts_with('/') {
        return None;
    }
    let relative = decoded.trim_start_matches('/');
    let relative = if relative.is_empty() {
        "index.html"
    } else {
        relative
    };
    for segment in relative.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains(['\\', '\0'])
            || segment.starts_with('.')
        {
            return None;
        }
    }
    let candidate = root.join(relative).canonicalize().ok()?;
    let metadata = candidate.metadata().ok()?;
    (candidate.starts_with(root) && metadata.is_file() && metadata.len() <= MAX_FILE)
        .then_some(candidate)
}

fn content_type(extension: &str) -> &'static str {
    match extension {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "webmanifest" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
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
    stream.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn site() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("web");
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(
            root.join("index.html"),
            "<!doctype html><title>Vendetta</title>",
        )
        .unwrap();
        std::fs::write(root.join("assets/app-1.js"), "console.log(1)").unwrap();
        std::fs::write(dir.path().join("secret.json"), "{}").unwrap();
        let root = root.canonicalize().unwrap();
        (dir, root)
    }

    fn worker(url: &str) -> wire::WorkerAddress {
        wire::WorkerAddress {
            id: "1".into(),
            name: "desk".into(),
            os: "linux".into(),
            icon: None,
            url: Some(url.into()),
            state: wire::WorkerState::Linked,
        }
    }

    #[test]
    fn the_policy_lets_the_page_reach_each_worker_and_nothing_else() {
        let alone = page_policy(&[]);
        assert!(
            alone.contains("connect-src 'self' blob: wss://api.elevenlabs.io; "),
            "{alone}"
        );
        assert!(!alone.contains("{workers}"));
        let policy = page_policy(&[
            worker("wss://Desk.tail1.ts.net/v1"),
            worker("wss://desk.tail1.ts.net/v1"),
            worker("ws://127.0.0.1:8754/v1?x=1"),
            worker("wss://[::1]:9/v1"),
        ]);
        let sources = "wss://desk.tail1.ts.net https://desk.tail1.ts.net ws://127.0.0.1:8754 http://127.0.0.1:8754 wss://[::1]:9 https://[::1]:9";
        assert!(
            policy.contains(&format!(
                "connect-src 'self' blob: wss://api.elevenlabs.io {sources}; "
            )),
            "{policy}"
        );
        assert!(policy.contains(&format!("img-src 'self' blob: data: {sources}; ")));
        assert!(policy.contains(&format!("media-src 'self' blob: data: {sources}; ")));
        assert!(policy.contains("frame-src 'self' blob: data:; "));
        for widening in [
            "wss://*/v1",
            "wss://a.b; script-src *",
            "wss://a b/v1",
            "wss://a,b/v1",
            "https://desk/v1",
            "wss://user@desk/v1",
            "wss://desk:0/v1",
            "wss://desk:99999/v1",
            "wss://desk:/v1",
            "wss://[nope]/v1",
            "wss:///v1",
            "wss://desk..x/v1",
        ] {
            assert_eq!(page_policy(&[worker(widening)]), alone, "{widening}");
        }
    }

    #[test]
    fn resolves_files_inside_the_folder_only() {
        let (dir, root) = site();
        assert_eq!(resolve(&root, "/"), Some(root.join("index.html")));
        assert_eq!(
            resolve(&root, "/assets/app-1.js?v=1"),
            Some(root.join("assets/app-1.js"))
        );
        assert_eq!(
            resolve(&root, "/assets/app%2D1.js"),
            Some(root.join("assets/app-1.js"))
        );
        for escape in [
            "/../secret.json",
            "/%2e%2e/secret.json",
            "/assets/../../secret.json",
            "/./index.html",
            "//etc/passwd",
            "/.hidden",
            "/assets",
            "/missing.js",
            "relative",
            "/a%zz",
        ] {
            assert_eq!(resolve(&root, escape), None, "{escape}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("secret.json"), root.join("link.json"))
                .unwrap();
            assert_eq!(
                resolve(&root, "/link.json"),
                None,
                "a symlink must not escape the folder"
            );
            std::os::unix::fs::symlink(root.join("index.html"), root.join("home.html")).unwrap();
            assert_eq!(resolve(&root, "/home.html"), Some(root.join("index.html")));
        }
    }

    fn exchange(root: &Path, request: &str) -> String {
        String::from_utf8(exchange_bytes(root, request)).unwrap()
    }

    fn exchange_bytes(root: &Path, request: &str) -> Vec<u8> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(address).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.write_all(request.as_bytes()).unwrap();
        let length = page_request(&server).unwrap().expect("a page request");
        serve(server, root, length, &page_policy(&[])).unwrap();
        let mut response = Vec::new();
        client.read_to_end(&mut response).unwrap();
        response
    }

    /// With no web client installed, a page request is answered, not dropped:
    /// `people add` waits on the endpoint answering HTTP.
    #[test]
    fn a_page_request_without_a_web_client_is_told_none_is_installed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(address).unwrap();
        let (server, _) = listener.accept().unwrap();
        client
            .write_all(b"GET / HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let length = page_request(&server).unwrap().expect("a page request");
        none_installed(server, length).unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(
            response.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "{response}"
        );
        assert!(
            response.ends_with("No web client is installed here"),
            "{response}"
        );
    }

    /// The head as text and the body as sent.
    fn split(response: &[u8]) -> (String, Vec<u8>) {
        let end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8(response[..end + 4].to_vec()).unwrap(),
            response[end + 4..].to_vec(),
        )
    }

    #[test]
    fn text_goes_gzipped_to_browsers_that_take_it() {
        let (_dir, root) = site();
        let script = "console.log('vendetta');\n".repeat(200);
        std::fs::write(root.join("assets/app-1.js"), &script).unwrap();
        let (head, body) = split(&exchange_bytes(
            &root,
            "GET /assets/app-1.js HTTP/1.1\r\nAccept-Encoding: gzip, deflate, br, zstd\r\n\r\n",
        ));
        assert!(head.contains("Content-Encoding: gzip\r\n"), "{head}");
        assert!(head.contains("Vary: Accept-Encoding\r\n"));
        assert!(head.contains(&format!("Content-Length: {}\r\n", body.len())));
        assert!(body.len() < script.len() / 10);
        let mut unpacked = String::new();
        flate2::read::GzDecoder::new(&body[..])
            .read_to_string(&mut unpacked)
            .unwrap();
        assert_eq!(unpacked, script);
        // A new build of the same file is compressed anew.
        let rebuilt = "console.log('rebuilt');\n".repeat(100);
        std::fs::write(root.join("assets/app-1.js"), &rebuilt).unwrap();
        let (_, body) = split(&exchange_bytes(
            &root,
            "GET /assets/app-1.js HTTP/1.1\r\nAccept-Encoding: gzip\r\n\r\n",
        ));
        let mut unpacked = String::new();
        flate2::read::GzDecoder::new(&body[..])
            .read_to_string(&mut unpacked)
            .unwrap();
        assert_eq!(unpacked, rebuilt);
        // Refused, absent, or unasked for: sent as it is.
        for request in [
            "GET /assets/app-1.js HTTP/1.1\r\nAccept-Encoding: gzip;q=0, br\r\n\r\n",
            "GET /assets/app-1.js HTTP/1.1\r\n\r\n",
            "GET /assets/app-1.js HTTP/1.1\r\nAccept-Encoding: gzipped\r\n\r\n",
        ] {
            let (head, body) = split(&exchange_bytes(&root, request));
            assert!(!head.contains("Content-Encoding"), "{request}: {head}");
            assert!(head.contains("Vary: Accept-Encoding\r\n"));
            assert_eq!(body, rebuilt.as_bytes(), "{request}");
        }
        // Images are not text: never compressed again.
        std::fs::write(root.join("icon.png"), [0u8; 64]).unwrap();
        let (head, _) = split(&exchange_bytes(
            &root,
            "GET /icon.png HTTP/1.1\r\nAccept-Encoding: gzip\r\n\r\n",
        ));
        assert!(
            !head.contains("Content-Encoding") && !head.contains("Vary"),
            "{head}"
        );
    }

    #[test]
    fn serves_the_page_and_assets_with_safe_headers() {
        let (_dir, root) = site();
        let page = exchange(&root, "GET / HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.contains("Content-Type: text/html; charset=utf-8\r\n"));
        assert!(page.contains("Cache-Control: no-cache\r\n"));
        assert!(page.contains("Content-Security-Policy: default-src 'self';"));
        assert!(page.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(page.ends_with("<title>Vendetta</title>"));
        let asset = exchange(&root, "GET /assets/app-1.js HTTP/1.1\r\n\r\n");
        assert!(asset.contains("Cache-Control: public, max-age=31536000, immutable\r\n"));
        let head = exchange(&root, "HEAD / HTTP/1.1\r\n\r\n");
        assert!(
            head.contains("Content-Length: 38\r\n") && head.ends_with("\r\n\r\n"),
            "{head}"
        );
        assert!(
            exchange(&root, "POST / HTTP/1.1\r\nContent-Length: 0\r\n\r\n")
                .starts_with("HTTP/1.1 405")
        );
        assert!(
            exchange(&root, "GET /../secret.json HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404")
        );
    }

    #[test]
    fn a_pin_s_manifest_and_icon_come_from_its_link_alone() {
        let (_dir, root) = site();
        let response = exchange(
            &root,
            "GET /pin.webmanifest?page=gym-log-1a2b3c&title=Gym%20log%20%22A%22 HTTP/1.1\r\n\r\n",
        );
        assert!(
            response.contains("Content-Type: application/manifest+json\r\n"),
            "{response}"
        );
        let body = response.split("\r\n\r\n").nth(1).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(manifest["name"], "Gym log \"A\"");
        assert_eq!(manifest["start_url"], "/?pin=gym-log-1a2b3c");
        assert_eq!(manifest["id"], "/?pin=gym-log-1a2b3c");
        assert_eq!(manifest["display"], "standalone");
        assert_eq!(
            manifest["icons"][0]["src"],
            "/pin-icon.svg?title=Gym%20log%20%22A%22"
        );
        assert!(
            exchange(
                &root,
                "GET /pin.webmanifest?page=..%2Fx&title=x HTTP/1.1\r\n\r\n"
            )
            .starts_with("HTTP/1.1 404")
        );
        assert!(
            exchange(&root, "GET /pin.webmanifest?title=x HTTP/1.1\r\n\r\n")
                .starts_with("HTTP/1.1 404")
        );
        let icon = exchange(&root, "GET /pin-icon.svg?title=%3C%3E%26 HTTP/1.1\r\n\r\n");
        assert!(icon.contains("Content-Type: image/svg+xml\r\n"), "{icon}");
        assert!(icon.contains(">V</text>"), "{icon}");
        let icon = exchange(&root, "GET /pin-icon.svg?title=gym HTTP/1.1\r\n\r\n");
        assert!(icon.contains(">G</text>"), "{icon}");
    }

    #[test]
    fn leaves_websocket_upgrades_for_the_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client
            .write_all(
                b"GET /v1 HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            )
            .unwrap();
        assert_eq!(page_request(&server).unwrap(), None);
        // Nothing was consumed: the handshake still reads the whole request.
        let mut buffer = [0; 3];
        server.peek(&mut buffer).unwrap();
        assert_eq!(&buffer, b"GET");
    }

    #[test]
    fn gives_up_on_a_silent_or_oversized_head() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        client.write_all(&vec![b'a'; MAX_HEAD]).unwrap();
        assert!(page_request(&server).is_err());
    }
}
