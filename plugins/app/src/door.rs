//! The page at this endpoint's own address, where the web app once was: it sends old links and
//! bookmarks on to the web app's address ([`vendetta_protocol::WebClient`]), or says how to run one. The
//! web app itself is a program of its own (`crates/web`). It asks for the icon to tell a server that
//! refuses its address from one that is off (`answers` in `web/src/model/hosts.ts`). Anything
//! asking to upgrade goes on to the WebSocket handshake.
use anyhow::{Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{
    io::{ErrorKind, Read, Write},
    net::TcpStream,
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::web_base;

/// A request head larger than this is refused.
const MAX_HEAD: usize = 8 * 1024;
/// How long a client may take to send its request head.
const HEAD_DEADLINE: Duration = Duration::from_secs(5);

const PAGE: &str = include_str!("door.html");
const SCRIPT: &str = include_str!("door.js");
const ICON: &[u8] = include_bytes!("../../../web/public/icon-180.png");
/// Without a `web_address`.
const NO_WEB_APP: &str = r#"<p>This is a Vendetta server, and its web app is a program of its own: on the computer that is to serve it, run <code>vendetta plugin install web</code> and <code>vendetta web setup</code>, open <a href="http://127.0.0.1:8742/">http://127.0.0.1:8742</a> there, and pair it with the link <code>vendetta app pair</code> prints.</p>
<p>To open it from your other devices too, <a href="https://docs.vendetta.sh/using/apps/#web-app">give it an address</a>.</p>"#;

pub(crate) struct Door {
    page: String,
    policy: String,
}

impl Door {
    /// The way to the web app at `web_address` from the server at `public_url`.
    pub(crate) fn new(public_url: &str, web_address: Option<&str>) -> Door {
        let app = web_address
            .and_then(web_base)
            .filter(|app| Some(app) != web_base(public_url).as_ref());
        // Links name this server where the web app reaches it by them.
        let at = vendetta_protocol::WebClient::new(public_url, web_address)
            .filter(|web| web.has_app())
            .map(|web| web.home());
        let (data, words) = match &app {
            Some(app) => {
                let app = attribute(app);
                let at = at.map(|at| format!(r#" data-at="{}""#, attribute(&at)));
                let link = format!(r#"<a href="{app}">{}</a>"#, app.trim_end_matches('/'));
                (
                    format!(r#" data-app="{app}"{}"#, at.unwrap_or_default()),
                    format!(
                        "<p id=\"moved\">Vendetta's web app is now at {link}.</p>\n\
                         <p id=\"icon\" hidden>Vendetta's web app is now at {link}: open that address in \
                         your browser, add it to the Home Screen there, and remove this icon.</p>"
                    ),
                )
            }
            None => (String::new(), NO_WEB_APP.to_owned()),
        };
        let script = STANDARD.encode(Sha256::digest(SCRIPT));
        Door {
            page: PAGE
                .replace("{data}", &data)
                .replace("{words}", &words)
                .replace("{script}", SCRIPT),
            policy: format!(
                "default-src 'none'; script-src 'sha256-{script}'; style-src 'unsafe-inline'; \
                 frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
            ),
        }
    }

    /// Answers the one request `stream` brings, then closes.
    pub(crate) fn answer(&self, mut stream: TcpStream, head_length: usize) -> Result<()> {
        let mut head = vec![0; head_length];
        stream.read_exact(&mut head)?;
        let head = String::from_utf8_lossy(&head);
        let mut line = head.lines().next().unwrap_or_default().split(' ');
        let method = line.next().unwrap_or_default();
        let target = line.next().unwrap_or_default();
        let plain = ("Content-Type", "text/plain; charset=utf-8");
        if method != "GET" && method != "HEAD" {
            let headers = [plain, ("Allow", "GET, HEAD")];
            let body = b"Only GET and HEAD";
            return respond(&mut stream, "405 Method Not Allowed", &headers, body, false);
        }
        let (status, headers, body): (_, &[_], _) =
            match target.split(['?', '#']).next().unwrap_or_default() {
                "/" | "/index.html" => (
                    "200 OK",
                    &[
                        ("Content-Type", "text/html; charset=utf-8"),
                        ("Cache-Control", "no-cache"),
                        ("Content-Security-Policy", self.policy.as_str()),
                    ],
                    self.page.as_bytes(),
                ),
                "/icon-180.png" => ("200 OK", &[("Content-Type", "image/png")], ICON),
                _ => ("404 Not Found", &[plain], b"Not found"),
            };
        respond(&mut stream, status, headers, body, method == "HEAD")
    }
}

/// `text` within an attribute's double quotes.
fn attribute(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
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
    stream.write_all(text.as_bytes())?;
    if !head_only {
        stream.write_all(body)?;
    }
    stream.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn exchange(door: &Door, request: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.write_all(request.as_bytes()).unwrap();
        let length = page_request(&server).unwrap().expect("a page request");
        door.answer(server, length).unwrap();
        let mut response = Vec::new();
        client.read_to_end(&mut response).unwrap();
        String::from_utf8_lossy(&response).into_owned()
    }

    #[test]
    fn the_page_leads_to_the_web_app_and_names_this_server_there() {
        let door = Door::new(
            "wss://desk.example.ts.net:8743/v1",
            Some("https://web.example.ts.net"),
        );
        let page = exchange(&door, "GET /?page=plan HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.contains(
            r#"data-app="https://web.example.ts.net/" data-at="https://web.example.ts.net/#/at/desk.example.ts.net:8743/""#
        ), "{page}");
        assert!(page.contains(
            r#"now at <a href="https://web.example.ts.net/">https://web.example.ts.net</a>."#
        ));
        assert!(page.contains("Content-Security-Policy: default-src 'none'; script-src 'sha256-"));
        let head = exchange(&door, "HEAD / HTTP/1.1\r\n\r\n");
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n") && head.ends_with("\r\n\r\n"));
    }

    #[test]
    fn a_server_whose_links_name_none_leads_to_the_web_app_alone() {
        let door = Door::new("ws://127.0.0.1:8743/v1", Some("https://web.example.ts.net"));
        assert!(
            door.page
                .contains(r#" data-app="https://web.example.ts.net/">"#)
        );
        // One on the server's own computer is named there.
        let door = Door::new("ws://127.0.0.1:8743/v1", Some("http://127.0.0.1:8742"));
        assert!(
            door.page
                .contains(r#" data-at="http://127.0.0.1:8742/#/at/127.0.0.1:8743/">"#)
        );
    }

    #[test]
    fn without_a_web_address_it_says_how_to_run_the_web_app() {
        let door = Door::new("wss://desk.example.ts.net/v1", None);
        let page = exchange(&door, "GET / HTTP/1.0\r\n\r\n");
        // `people add` waits on the endpoint answering HTTP.
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.contains("vendetta web setup") && !page.contains("data-app="));
    }

    #[test]
    fn the_icon_is_answered_and_nothing_else() {
        let door = Door::new("wss://desk.example.ts.net/v1", None);
        let icon = exchange(&door, "GET /icon-180.png?17 HTTP/1.1\r\n\r\n");
        assert!(
            icon.starts_with("HTTP/1.1 200 OK\r\n") && icon.contains("Content-Type: image/png\r\n")
        );
        for path in ["/sw.js", "/assets/app-1.js", "/../devices.json", "/v1"] {
            let said = exchange(&door, &format!("GET {path} HTTP/1.1\r\n\r\n"));
            assert!(said.starts_with("HTTP/1.1 404"), "{path}: {said}");
        }
        let said = exchange(&door, "POST / HTTP/1.1\r\nContent-Length: 0\r\n\r\n");
        assert!(said.starts_with("HTTP/1.1 405"), "{said}");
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
