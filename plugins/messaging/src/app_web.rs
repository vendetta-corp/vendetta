//! The web client's built files, served on the app endpoint's own port so the
//! page and its WebSocket share an origin behind the private proxy. Only plain
//! GET and HEAD requests for files inside the web folder are answered; anything
//! asking to upgrade goes on to the WebSocket handshake.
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

const PAGE_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
img-src 'self' blob: data:; media-src 'self' blob: data:; font-src 'self' data:; connect-src 'self' blob:; \
frame-src 'self' blob: data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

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
    let canonical = folder.canonicalize().with_context(|| {
        format!(
            "plugins.messaging.app.web: {} is not readable",
            folder.display()
        )
    })?;
    if !canonical.is_dir() {
        bail!("plugins.messaging.app.web must be a folder");
    }
    Ok(Some(canonical))
}

fn default_folder() -> Option<PathBuf> {
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(data).join("muxscope/web"));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share/muxscope/web"))
}

fn expand(path: &Path) -> PathBuf {
    match (path.strip_prefix("~"), std::env::var_os("HOME")) {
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
pub(crate) fn serve(mut stream: TcpStream, root: &Path, head_length: usize) -> Result<()> {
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
        headers.push(("Content-Security-Policy", PAGE_POLICY));
    }
    if compressible(extension) {
        headers.push(("Vary", "Accept-Encoding"));
    }
    if gzip {
        headers.push(("Content-Encoding", "gzip"));
    }
    respond(&mut stream, "200 OK", &headers, &body, method == "HEAD")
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
    let decoded = percent_decode(path)?;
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

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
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
            "<!doctype html><title>Muxscope</title>",
        )
        .unwrap();
        std::fs::write(root.join("assets/app-1.js"), "console.log(1)").unwrap();
        std::fs::write(dir.path().join("secret.json"), "{}").unwrap();
        let root = root.canonicalize().unwrap();
        (dir, root)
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
        serve(server, root, length).unwrap();
        let mut response = Vec::new();
        client.read_to_end(&mut response).unwrap();
        response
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
        let script = "console.log('muxscope');\n".repeat(200);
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
        assert!(page.ends_with("<title>Muxscope</title>"));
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
