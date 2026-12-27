//! The link to Vendetta without its socket (docs/app-protocol.md,
//! "Connecting"): pairing links and servers, each connection's first frame,
//! what a frame heard says of the link (refused, busy, welcomed), how long to
//! wait before connecting again, when a quiet link is checked or closed, and
//! the trial connection that looks for the coordinator while a worker serves.
//! The apps own the sockets and timers. Cases: `fixtures/kit/link.json`.

use crate::connect::Backoff;
use serde_json::{Value, json};

/// A link silent this long may be dead without knowing it: a send pings first.
pub const CHECK_AFTER_MS: i64 = 15_000;
/// How long a send waits for the server to answer that ping.
pub const PING_WAIT_MS: i64 = 3_000;
/// How long a send waits for a fresh connection before it fails as not sent.
pub const RECONNECT_WAIT_MS: i64 = 8_000;
/// How long a connection may take from opening to being welcomed before it is tried again.
pub const CONNECT_TIMEOUT_MS: i64 = 15_000;
/// How often an open link pings.
pub const PING_INTERVAL_MS: i64 = 25_000;
/// While a coordinator pairing has workers, the longest wait before connecting again, in seconds.
pub const WORKERS_RETRY_CAP_S: f64 = 2.0;

/// Whether a send must check the link: nothing came for `after_ms`.
pub fn needs_check(last_frame_ms: i64, now_ms: i64, after_ms: i64) -> bool {
    now_ms - last_frame_ms > after_ms
}

/// Whether an open link that pings every `interval_ms` heard nothing for so
/// long that it is closed, to reconnect quickly.
pub fn silent(last_frame_ms: i64, now_ms: i64, interval_ms: i64) -> bool {
    (now_ms - last_frame_ms) * 2 > interval_ms * 5
}

/// What a pairing link or the owner's entry names: a server and a code.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Pairing {
    pub url: String,
    pub code: String,
}

/// The loopback hosts a plain `ws://` server may be on.
fn is_loopback(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "::1" | "[::1]" | "localhost"
    )
}

/// A server the app may connect to: `wss://`, or plain `ws://` to this
/// device's loopback when `loopback_plain` allows it; `/v1` when it names no
/// path. None for anything else.
pub fn server_url(text: &str, loopback_plain: bool) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let text = if text.contains("://") {
        text.to_owned()
    } else {
        format!("wss://{text}")
    };
    let (scheme, rest) = text.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let hostport = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = if hostport.starts_with('[') {
        &hostport[..hostport.find(']')? + 1]
    } else {
        hostport.split(':').next().unwrap_or_default()
    };
    if host.is_empty() || host == "[]" {
        return None;
    }
    if scheme != "wss" && !(scheme == "ws" && loopback_plain && is_loopback(host)) {
        return None;
    }
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    let (path, after) = tail.split_at(path_end);
    let path = if path.is_empty() || path == "/" {
        "/v1"
    } else {
        path
    };
    Some(format!("{scheme}://{authority}{path}{after}"))
}

/// A code as the server takes it: upper case, without spaces or dashes.
pub fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(char::to_uppercase)
        .collect()
}

/// A server and a code, when both are good.
pub fn pairing(server: &str, code: &str, loopback_plain: bool) -> Option<Pairing> {
    let url = server_url(server, loopback_plain)?;
    let code = normalize_code(code);
    (code.chars().count() == 20).then_some(Pairing { url, code })
}

pub(crate) fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(Some(high)), Some(Some(low))) = (
                bytes.get(i + 1).map(|b| hex(*b)),
                bytes.get(i + 2).map(|b| hex(*b)),
            )
        {
            out.push((high * 16 + low) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `vendetta://pair?url=wss://…&code=…`, as `vendetta app pair` prints it, or
/// the web app's `https://WEB/#/at/HOST/pair/CODE`.
pub fn pairing_link(text: &str, loopback_plain: bool) -> Option<Pairing> {
    if let Some((host, route)) = crate::page_links::at_server(text) {
        let code = route.strip_prefix("pair/")?;
        // Links name a server on this device's loopback only where it is a plain one.
        let plain = pairing(&format!("ws://{host}"), code, loopback_plain);
        return plain.or_else(|| pairing(host, code, loopback_plain));
    }
    let query = text.trim().strip_prefix("vendetta://pair?")?;
    let query = query.split('#').next().unwrap_or_default();
    let field = |name: &str| {
        query.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decoded(key) == name).then(|| percent_decoded(value))
        })
    };
    pairing(&field("url")?, &field("code")?, loopback_plain)
}

/// What the owner entered by hand: a whole pairing link in the code field (it
/// carries its server), else the code with the server typed under "Another
/// server", else with the server this device last used.
pub fn entered_pairing(
    code: &str,
    server: &str,
    last: Option<&str>,
    loopback_plain: bool,
) -> Option<Pairing> {
    if let Some(link) = pairing_link(code, loopback_plain) {
        return Some(link);
    }
    if !server.trim().is_empty() {
        return pairing(server, code, loopback_plain);
    }
    pairing(last?, code, loopback_plain)
}

/// What the app does when the server refused this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum Refusal {
    /// A code refused on the server this device is paired with: say why, and
    /// connect again with the token it holds.
    SavedToken,
    /// Show the pairing screen, saying why.
    Pair,
    /// Say why; the pairing stays.
    Say,
}

/// `code` refused on the server `tried`; `saved` the server this device holds a token for.
pub fn refusal(code: &str, saved: Option<&str>, tried: &str) -> Refusal {
    let paired = saved == Some(tried);
    match (code, paired) {
        ("pairing", true) => Refusal::SavedToken,
        ("pairing", false) | (_, false) => Refusal::Pair,
        _ => Refusal::Say,
    }
}

/// What one frame heard says of the link.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Heard {
    /// The device was refused: reconnecting will not help. With its code and words.
    pub refused: Option<String>,
    pub message: String,
    /// The server is too busy for this connection (a busy refusal of no
    /// request): close and try again after the backoff. One of a request
    /// passes to the app, which asks a read again.
    pub busy: bool,
    /// The connection's first welcome or snapshot: the link is online.
    pub welcomed: bool,
    /// Every later binary frame continues one deflate stream.
    pub stream: bool,
    /// It names the coordinator's workers (a welcome or snapshot).
    pub names_workers: bool,
}

/// What a frame's fields say of the link, as [`Link::heard`] reads them.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(default)]
pub struct HeardFrame {
    #[serde(rename = "type")]
    pub kind: String,
    pub code: Option<String>,
    /// The request a refusal answers; none for the connection's own.
    pub id: Option<String>,
    pub message: Option<String>,
    /// A `paired` frame's token.
    pub token: Option<String>,
    /// `features.deflate_stream`.
    pub deflate_stream: bool,
}

/// What an `error` frame says of the link: the device refused, the server too
/// busy for the connection, or, for a request's own refusal, nothing.
pub fn refused(frame: &HeardFrame) -> Heard {
    let mut heard = Heard::default();
    if frame.kind != "error" {
        return heard;
    }
    match frame.code.as_deref() {
        // A busy server is temporary; a refused device is not.
        Some("busy") => heard.busy = frame.id.is_none(),
        Some(code @ ("unauthorized" | "pairing")) => {
            heard.refused = Some(code.to_owned());
            heard.message = frame.message.clone().unwrap_or_else(|| "Refused".into());
        }
        _ => {}
    }
    heard
}

/// One device's link: the credentials it connects with, whether the next
/// hello asks for the full state, the reconnect backoff, and whether this
/// connection was welcomed.
#[derive(Clone, Debug)]
pub struct Link {
    token: Option<String>,
    code: String,
    device: String,
    fresh: bool,
    welcomed: bool,
    /// Live edits on (the default) or off: what every hello says.
    live_diffs: bool,
    backoff: Backoff,
}

impl Link {
    /// A device that holds a token.
    pub fn with_token(token: &str) -> Self {
        Self {
            token: Some(token.to_owned()),
            code: String::new(),
            device: String::new(),
            fresh: false,
            welcomed: false,
            live_diffs: true,
            backoff: Backoff::default(),
        }
    }

    /// A device pairing with `code` under `device`'s name.
    pub fn pairing(code: &str, device: &str) -> Self {
        Self {
            token: None,
            code: code.to_owned(),
            device: device.to_owned(),
            fresh: false,
            welcomed: false,
            live_diffs: true,
            backoff: Backoff::default(),
        }
    }

    /// The token this device connects with, once it has one.
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// The next hello asks for the full state: the app may have missed something,
    /// or another endpoint holds other state.
    pub fn resync(&mut self) {
        self.fresh = true;
    }

    /// A connection starts: it is not welcomed until it says so.
    pub fn connecting(&mut self) {
        self.welcomed = false;
    }

    /// A connection opened: its first frame, as JSON. A hello resumes from
    /// `epoch` and `seq` and names the messages held (`known`); `stream` asks
    /// for the deflate stream.
    pub fn opened(&mut self, epoch: &str, seq: u64, known: &[String], stream: bool) -> String {
        self.welcomed = false;
        let Some(token) = &self.token else {
            return json!({"type": "pair", "code": self.code, "device_name": self.device})
                .to_string();
        };
        let (epoch, seq) = if std::mem::take(&mut self.fresh) {
            ("", 0)
        } else {
            (epoch, seq)
        };
        let mut hello =
            json!({"type": "hello", "token": token, "epoch": epoch, "cursor": seq.to_string()});
        if !known.is_empty() {
            hello["known"] = json!(known);
        }
        if stream {
            hello["deflate"] = json!("stream");
        }
        if !self.live_diffs {
            hello["live_diffs"] = json!(false);
        }
        hello.to_string()
    }

    /// Whether the device shows live edits: every later hello says so when
    /// off. Send [`live_diffs_frame`] too while connected.
    pub fn set_live_diffs(&mut self, on: bool) {
        self.live_diffs = on;
    }

    /// The `live_diffs` request that turns live edits on or off for the open connection.
    pub fn live_diffs_frame(on: bool) -> String {
        json!({"type": "live_diffs", "on": on}).to_string()
    }

    /// Whether the next hello asks for the full state (it resumes from nothing).
    pub fn fresh(&self) -> bool {
        self.fresh
    }

    /// What a frame heard says of the link. A `paired` frame's token serves from then on.
    pub fn heard(&mut self, frame: &HeardFrame) -> Heard {
        let mut heard = refused(frame);
        match frame.kind.as_str() {
            "paired" => {
                if let Some(token) = &frame.token {
                    self.token = Some(token.clone());
                }
            }
            "welcome" | "snapshot" => {
                heard.names_workers = true;
                if !self.welcomed {
                    self.welcomed = true;
                    heard.welcomed = true;
                    heard.stream = frame.deflate_stream;
                    self.backoff.reset();
                }
            }
            _ => {}
        }
        heard
    }

    /// Whether this connection was welcomed.
    pub fn welcomed(&self) -> bool {
        self.welcomed
    }

    /// The connection ended: seconds to wait before the next, `jitter` times
    /// the backoff's step; a coordinator pairing with workers waits at most
    /// [`WORKERS_RETRY_CAP_S`], to move to a worker on time.
    pub fn retry_delay(&mut self, jitter: f64, has_workers: bool) -> f64 {
        let delay = self.backoff.next(jitter);
        if has_workers {
            delay.min(WORKERS_RETRY_CAP_S)
        } else {
            delay
        }
    }

    /// Reconnect now (the network or the app came back): the backoff starts over.
    pub fn nudged(&mut self) {
        self.backoff.reset();
    }

    /// The trial connection's hello, which looks for the coordinator while a
    /// worker serves; none for a device still pairing.
    pub fn trial_hello(&self) -> Option<String> {
        let token = self.token.as_ref()?;
        Some(json!({"type": "hello", "token": token, "epoch": "", "cursor": "0"}).to_string())
    }
}

/// What a frame on the trial connection says: `Some(true)` the coordinator
/// answered, `Some(false)` it refused, none to keep listening.
pub fn trial_answer(kind: &str) -> Option<bool> {
    match kind {
        "welcome" | "snapshot" => Some(true),
        "error" => Some(false),
        _ => None,
    }
}

/// A frame's fields [`Link::heard`] reads, from the frame itself.
pub fn heard_frame(frame: &Value) -> HeardFrame {
    let text = |key: &str| frame.get(key).and_then(Value::as_str).map(str::to_owned);
    HeardFrame {
        kind: text("type").unwrap_or_default(),
        code: text("code"),
        id: text("id"),
        message: text("message"),
        token: text("token"),
        deflate_stream: frame
            .pointer("/features/deflate_stream")
            .and_then(Value::as_bool)
            == Some(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    /// A server and a code.
    type Found = Option<(String, String)>;

    #[derive(Deserialize)]
    struct Fixture {
        servers: Vec<(String, bool, Option<String>)>,
        links: Vec<(String, Found)>,
        entered: Vec<(String, String, Option<String>, Found)>,
        refusals: Vec<(String, Option<String>, String, String)>,
        heard: Vec<(Value, Heard)>,
    }

    fn fixture() -> Fixture {
        serde_json::from_str(include_str!("../../../fixtures/kit/link.json")).unwrap()
    }

    fn pair(found: Option<Pairing>) -> Found {
        found.map(|p| (p.url, p.code))
    }

    #[test]
    fn servers_and_pairing_links_read_as_the_fixture_says() {
        let fixture = fixture();
        for (text, loopback, want) in fixture.servers {
            assert_eq!(server_url(&text, loopback), want, "{text} {loopback}");
        }
        for (text, want) in fixture.links {
            assert_eq!(pair(pairing_link(&text, false)), want, "{text}");
        }
        let local = "http://127.0.0.1:8742/#/at/127.0.0.1:8743/pair/ABCDEFGHJKLMNPQRSTUV";
        let url = pairing_link(local, true).unwrap().url;
        assert_eq!(url, "ws://127.0.0.1:8743/v1");
        for (code, server, last, want) in fixture.entered {
            assert_eq!(
                pair(entered_pairing(&code, &server, last.as_deref(), false)),
                want,
                "{code} {server}"
            );
        }
        for (code, saved, tried, want) in fixture.refusals {
            assert_eq!(
                serde_json::to_value(refusal(&code, saved.as_deref(), &tried)).unwrap(),
                want,
                "{code} {saved:?} {tried}"
            );
        }
        for (frame, want) in fixture.heard {
            let mut link = Link::with_token("t");
            link.connecting();
            assert_eq!(link.heard(&heard_frame(&frame)), want, "{frame}");
        }
    }

    #[test]
    fn a_hello_resumes_unless_a_resync_asked_for_everything() {
        let mut link = Link::with_token("t");
        let hello: Value =
            serde_json::from_str(&link.opened("e1", 7, &["k".into()], true)).unwrap();
        assert_eq!(
            hello,
            json!({"type": "hello", "token": "t", "epoch": "e1", "cursor": "7", "known": ["k"], "deflate": "stream"})
        );
        link.resync();
        let hello: Value = serde_json::from_str(&link.opened("e1", 7, &[], false)).unwrap();
        assert_eq!(
            hello,
            json!({"type": "hello", "token": "t", "epoch": "", "cursor": "0"})
        );
        let mut pairing = Link::pairing("CODE", "Phone");
        let first: Value = serde_json::from_str(&pairing.opened("", 0, &[], true)).unwrap();
        assert_eq!(
            first,
            json!({"type": "pair", "code": "CODE", "device_name": "Phone"})
        );
        assert_eq!(pairing.trial_hello(), None);
        pairing.heard(&heard_frame(&json!({"type": "paired", "token": "new"})));
        assert_eq!(pairing.token(), Some("new"));
        assert!(
            pairing
                .opened("", 0, &[], false)
                .contains(r#""token":"new""#)
        );
        link.set_live_diffs(false);
        let off: Value = serde_json::from_str(&link.opened("e1", 7, &[], false)).unwrap();
        assert_eq!(off["live_diffs"], false);
        assert_eq!(
            serde_json::from_str::<Value>(&Link::live_diffs_frame(true)).unwrap(),
            json!({"type": "live_diffs", "on": true})
        );
        link.set_live_diffs(true);
    }

    #[test]
    fn frames_say_refused_busy_or_welcomed_once() {
        let mut link = Link::with_token("t");
        link.connecting();
        link.opened("", 0, &[], false);
        let refused = link.heard(&heard_frame(
            &json!({"type": "error", "code": "unauthorized", "message": "Gone"}),
        ));
        assert_eq!(
            (refused.refused.as_deref(), refused.message.as_str()),
            (Some("unauthorized"), "Gone")
        );
        assert!(
            link.heard(&heard_frame(&json!({"type": "error", "code": "busy"})))
                .busy
        );
        assert_eq!(
            link.heard(&heard_frame(&json!({"type": "error", "code": "request"}))),
            Heard::default()
        );
        assert_eq!(link.retry_delay(1.0, false), 0.5);
        assert_eq!(link.retry_delay(1.0, false), 1.0);
        let welcome = link.heard(&heard_frame(
            &json!({"type": "welcome", "features": {"deflate_stream": true}}),
        ));
        assert!(welcome.welcomed && welcome.stream && welcome.names_workers);
        let again = link.heard(&heard_frame(&json!({"type": "snapshot"})));
        assert!(!again.welcomed && again.names_workers);
        // The next connection is not welcomed until it says so, opened or not.
        link.connecting();
        assert!(!link.welcomed());
        link.heard(&heard_frame(&json!({"type": "welcome"})));
        // The welcome started the backoff over; with workers it waits at most 2 s.
        assert_eq!(link.retry_delay(1.0, false), 0.5);
        for _ in 0..6 {
            link.retry_delay(1.0, true);
        }
        assert_eq!(link.retry_delay(1.0, true), 2.0);
        link.nudged();
        assert_eq!(link.retry_delay(1.2, false), 0.6);
    }

    #[test]
    fn quiet_links_are_checked_then_closed() {
        assert!(!needs_check(0, 15_000, CHECK_AFTER_MS));
        assert!(needs_check(0, 15_001, CHECK_AFTER_MS));
        assert!(!silent(0, 62_500, PING_INTERVAL_MS));
        assert!(silent(0, 62_501, PING_INTERVAL_MS));
        assert_eq!(trial_answer("welcome"), Some(true));
        assert_eq!(trial_answer("error"), Some(false));
        assert_eq!(trial_answer("pong"), None);
    }
}
