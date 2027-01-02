//! What `vendetta mcp add` accepts: an HTTP(S) URL with no credential in it,
//! and headers whose values are secret references, never literals, but for a
//! few plain ones.

use crate::entries::{McpEntry, OauthClient};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

/// Headers that carry no secret and may be given as they are.
pub const PLAIN_HEADERS: &[&str] = &[
    "accept",
    "accept-language",
    "content-type",
    "mcp-protocol-version",
    "user-agent",
];

pub use vendetta_credentials::header::{
    Piece, is_header_reference, is_reference, pieces, references_in,
};

/// A server's URL, split for a request: what `mcp add` accepts and the
/// gateway connects to, parsed by this one function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerUrl {
    pub tls: bool,
    /// An IP address (without brackets) or a DNS name, lowercase.
    pub host: String,
    pub port: u16,
    /// The `Host` header's value, as the URL gives it.
    pub authority: String,
    /// The request target: the path and query, `/` when none.
    pub path: String,
}

/// The host of a URL's authority: a bracketed IPv6 address, an IPv4 address,
/// or a DNS name of letters, digits and hyphens; anything else is refused.
fn parse_host(host: &str) -> Option<String> {
    if let Some(inner) = host.strip_prefix('[') {
        let address = inner.strip_suffix(']')?;
        return address
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(|_| address.to_ascii_lowercase());
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return Some(host.to_owned());
    }
    let name = host.to_ascii_lowercase();
    let labels_ok = !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
    // A name of digits and dots alone would read as an address it is not.
    let numeric = name
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.');
    (labels_ok && !numeric).then_some(name)
}

/// Whether `host` (as [`ServerUrl::host`]) is this machine: `localhost`, 127.0.0.0/8 or ::1.
fn loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// Whether `host` (as [`ServerUrl::host`]) is on the owner's tailnet:
/// 100.64.0.0/10, fd7a:115c:a1e0::/48, or a name under `ts.net`.
fn tailnet(host: &str) -> bool {
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(address)) => {
            let octets = address.octets();
            octets[0] == 100 && (64..128).contains(&octets[1])
        }
        Ok(std::net::IpAddr::V6(address)) => address.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
        Err(_) => host.ends_with(".ts.net"),
    }
}

impl ServerUrl {
    /// Whether the host is this machine.
    pub fn loopback(&self) -> bool {
        loopback(&self.host)
    }

    /// Whether the host is this machine or on the owner's tailnet.
    pub fn private(&self) -> bool {
        loopback(&self.host) || tailnet(&self.host)
    }
}

/// `url` split for a request, or why it is refused: `http` or `https`, no
/// login, printable ASCII alone, a host that is an IP address or a DNS name,
/// and plain `http` only to this machine or the tailnet.
pub fn server_url(url: &str) -> Result<ServerUrl> {
    ensure!(
        url.bytes().all(|byte| byte.is_ascii_graphic()),
        "The URL holds a space, a control or a non-ASCII character"
    );
    let Some((scheme, rest)) = url.split_once("://") else {
        bail!("{url} is not a URL: servers are reached over HTTP(S)");
    };
    let tls = match scheme {
        "https" => true,
        "http" => false,
        _ => bail!("{url}: servers are reached over HTTP(S)"),
    };
    let at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(at);
    ensure!(!authority.is_empty(), "{url} names no host");
    ensure!(
        !authority.contains('@'),
        "The URL carries a login: give it as a header reference"
    );
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => {
            let port: u16 = port
                .parse()
                .ok()
                .filter(|port| *port != 0)
                .with_context(|| format!("{url} has no valid port"))?;
            (host, port)
        }
        _ => (authority, if tls { 443 } else { 80 }),
    };
    let host = parse_host(host).with_context(|| format!("{url} names no valid host"))?;
    let path = tail.split('#').next().unwrap_or_default();
    let path = match path {
        "" => "/".to_owned(),
        query if query.starts_with('?') => format!("/{query}"),
        path => path.to_owned(),
    };
    let parsed = ServerUrl {
        tls,
        host,
        port,
        authority: authority.to_owned(),
        path,
    };
    ensure!(
        tls || parsed.private(),
        "{url} is not encrypted: only a server on this machine or your tailnet may use http"
    );
    Ok(parsed)
}

/// `url` as a listing shows it: `…` for each part that may hold a secret (a
/// login, the query's values, a path segment shaped like a key), no fragment.
pub fn shown_url(url: &str) -> String {
    let url = url.split('#').next().unwrap_or_default();
    let (address, query) = match url.split_once('?') {
        Some((address, query)) => (address, Some(query)),
        None => (url, None),
    };
    let (scheme, rest) = address.split_once("://").unwrap_or(("", address));
    let mut segments = rest.split('/');
    let authority = segments.next().unwrap_or_default();
    let mut shown = match authority.rsplit_once('@') {
        Some((_, host)) => format!("{scheme}://…@{host}"),
        None => format!("{scheme}://{authority}"),
    };
    for segment in segments {
        shown.push('/');
        shown.push_str(if key_shaped(segment) { "…" } else { segment });
    }
    if let Some(query) = query {
        let pairs = query.split('&').map(|pair| match pair.split_once('=') {
            Some((name, _)) if !key_shaped(name) => format!("{name}=…"),
            _ => "…".to_owned(),
        });
        shown.push('?');
        shown.push_str(&pairs.collect::<Vec<_>>().join("&"));
    }
    shown
}

/// Whether `url` carries what may be a secret: a part [`shown_url`] hides.
pub fn url_keyed(url: &str) -> bool {
    shown_url(url).contains('…')
}

/// Whether a URL's part is long, and mixed as names are not. One that is a
/// name after all is only hidden from a listing.
fn key_shaped(part: &str) -> bool {
    let mixed = part.bytes().any(|byte| byte.is_ascii_digit())
        || (part.bytes().any(|byte| byte.is_ascii_uppercase())
            && part.bytes().any(|byte| byte.is_ascii_lowercase()));
    part.len() >= 32 || (part.len() >= 16 && mixed)
}

/// Whether `value` may go in an HTTP header as it is: no CR, LF or other
/// control character but a tab.
pub fn header_safe(value: &str) -> bool {
    !value.chars().any(|c| c.is_control() && c != '\t')
}

/// The header the gateway alone sets, for a server marked `--caller`.
pub const CALLER_HEADER: &str = "X-Vendetta-Caller";

/// The entry for `name` at `url` with `headers`, or why it is refused.
pub fn entry(name: &str, url: &str, headers: BTreeMap<String, String>) -> Result<McpEntry> {
    ensure!(
        crate::discover::valid_name(name),
        "{name} is not a name: lowercase letters, digits and hyphens"
    );
    server_url(url)?;
    for (header, value) in &headers {
        ensure!(
            !header.is_empty()
                && header
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "{header} is not a header name"
        );
        ensure!(
            !header.eq_ignore_ascii_case(CALLER_HEADER),
            "{CALLER_HEADER} is set by Vendetta alone: mark the server with --caller"
        );
        ensure!(
            header_safe(value),
            "{header}'s value holds a line break or a control character"
        );
        ensure!(
            is_header_reference(value)
                || PLAIN_HEADERS.contains(&header.to_ascii_lowercase().as_str()),
            "{header} must be a secret reference (`vendetta secret`), alone or in {{braces}} inside short text such as `Bearer {{pass://Vault/Item}}`, not a value"
        );
    }
    Ok(McpEntry {
        name: name.to_owned(),
        url: url.to_owned(),
        headers,
        oauth: false,
        client: None,
        caller: false,
        installed_ms: 0,
    })
}

/// Whether `url`'s host is this machine or on the tailnet: the only servers that may be
/// sent the caller's token.
pub fn caller_host(url: &str) -> bool {
    server_url(url).is_ok_and(|url| url.private())
}

/// The entry an `mcp_add` asks for.
pub fn from_add(add: &vendetta_protocol::rpc::library::McpAdd) -> Result<McpEntry> {
    let client = add.client_id.as_ref().map(|id| OauthClient {
        id: id.clone(),
        secret: add.client_secret.clone(),
    });
    ensure!(
        add.client_secret.is_none() || client.is_some(),
        "--client-secret needs --client-id"
    );
    let mut made = with_client(entry(&add.name, &add.url, add.headers.clone())?, client)?;
    if add.caller {
        ensure!(
            caller_host(&add.url),
            "--caller sends the caller's token to the server: only a server on this machine or your tailnet may have it"
        );
        made.caller = true;
    }
    Ok(made)
}

/// `entry` with the OAuth client the owner gave: an id, and a secret that is a reference.
pub fn with_client(mut entry: McpEntry, client: Option<OauthClient>) -> Result<McpEntry> {
    if let Some(client) = &client {
        ensure!(
            !client.id.is_empty() && !client.id.chars().any(char::is_whitespace),
            "The client id is empty or holds a space"
        );
        if let Some(secret) = &client.secret {
            ensure!(
                is_reference(secret),
                "The client secret must be a secret reference (`vendetta secret`), not a value"
            );
        }
    }
    entry.client = client;
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    #[test]
    fn a_header_may_hold_references_in_braces_inside_short_text() {
        let url = "https://mcp.example.com/mcp";
        for value in [
            "local://Library/brave/token",
            "Bearer {pass://Homelab/Brave Browser MCP bearer token}",
            "Bearer {local://Library/a/token}",
            "{local://Library/a/user}:{local://Library/a/pass}",
        ] {
            let made = entry("brave", url, headers(&[("Authorization", value)]));
            assert!(made.is_ok(), "{value}: {made:?}");
        }
        for value in [
            "Bearer abc123",
            "Bearer {not a reference}",
            "Bearer {local://Library/a/token",
            "Bearer local://Library/a/token}",
            "sk-live-0123456789abcdef0123456789 {local://Library/a/token}",
            "{}",
        ] {
            assert!(
                entry("brave", url, headers(&[("Authorization", value)])).is_err(),
                "{value}"
            );
        }
        assert_eq!(
            references_in("{local://Library/a/user}:{local://Library/a/pass}"),
            ["local://Library/a/user", "local://Library/a/pass"]
        );
        assert_eq!(
            pieces("Bearer {local://Library/a/token}").unwrap(),
            [
                Piece::Text("Bearer "),
                Piece::Reference("local://Library/a/token")
            ]
        );
    }

    #[test]
    fn a_shown_url_holds_no_secret_part() {
        for (url, shown) in [
            ("https://mcp.example.com/mcp", "https://mcp.example.com/mcp"),
            ("http://127.0.0.1:8080", "http://127.0.0.1:8080"),
            (
                "https://mcp.example.com/v1/streamable-http/",
                "https://mcp.example.com/v1/streamable-http/",
            ),
            (
                "https://mcp.example.com/mcp?api_key=hunter2&team=a#frag",
                "https://mcp.example.com/mcp?api_key=…&team=…",
            ),
            (
                "https://mcp.example.com?hunter2",
                "https://mcp.example.com?…",
            ),
            (
                "https://mcp.example.com/s/NjY2Zjk0OWEtYjQ3/mcp",
                "https://mcp.example.com/s/…/mcp",
            ),
            (
                "https://mcp.example.com/0b5e1c9a-93c2-4a53-9a51-2f1f6e5a7b11/sse",
                "https://mcp.example.com/…/sse",
            ),
            (
                "https://me:pw@mcp.example.com/",
                "https://…@mcp.example.com/",
            ),
        ] {
            assert_eq!(shown_url(url), shown);
            assert_eq!(url_keyed(url), shown.contains('…'), "{url}");
        }
    }

    #[test]
    fn urls_and_headers_are_checked() {
        let ok = entry(
            "brave",
            "https://mcp.example.com/mcp",
            headers(&[
                ("Authorization", "local://Library/brave/token"),
                ("Accept", "text/event-stream"),
            ]),
        );
        assert!(ok.is_ok());
        assert!(entry("a", "http://localhost:8080/mcp", headers(&[])).is_ok());
        for bad in [
            "http://mcp.example.com/mcp",
            "https://user:pw@mcp.example.com/",
            "ftp://x/y",
            "mcp.example.com",
        ] {
            assert!(entry("a", bad, headers(&[])).is_err(), "{bad}");
        }
        assert!(entry("A b", "https://x.test/", headers(&[])).is_err());
        let literal = entry("a", "https://x.test/", headers(&[("X-Api-Key", "abc123")]));
        assert!(
            literal
                .unwrap_err()
                .to_string()
                .contains("secret reference")
        );
    }

    #[test]
    fn an_oauth_client_secret_is_a_reference() {
        let base = || entry("a", "https://x.test/mcp", headers(&[])).unwrap();
        let client = |secret: Option<&str>| {
            Some(OauthClient {
                id: "id1".into(),
                secret: secret.map(str::to_owned),
            })
        };
        assert!(with_client(base(), client(None)).is_ok());
        assert!(with_client(base(), client(Some("local://Library/a/secret"))).is_ok());
        assert!(with_client(base(), client(Some("hunter2"))).is_err());
        assert!(
            with_client(
                base(),
                Some(OauthClient {
                    id: "a b".into(),
                    secret: None
                })
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod caller_tests {
    use super::*;
    use vendetta_protocol::rpc::library::McpAdd;

    fn add(url: &str, caller: bool) -> McpAdd {
        McpAdd {
            name: "brave".into(),
            url: url.into(),
            headers: BTreeMap::new(),
            client_id: None,
            client_secret: None,
            caller,
        }
    }

    #[test]
    fn caller_is_refused_for_a_public_host_and_off_by_default() {
        for url in [
            "https://mcp.example.com/mcp",
            "https://100.128.0.1/mcp",
            "https://100.63.255.1/mcp",
            "https://notts.net/mcp",
            "https://[fd7b::1]/mcp",
        ] {
            let refused = from_add(&add(url, true)).unwrap_err().to_string();
            assert!(refused.contains("--caller"), "{url}: {refused}");
        }
        assert!(
            !from_add(&add("http://127.0.0.1:1/mcp", false))
                .unwrap()
                .caller
        );
    }

    #[test]
    fn caller_is_accepted_for_loopback_and_the_tailnet() {
        for url in [
            "http://127.0.0.1:47865/mcp",
            "http://localhost/mcp",
            "http://[::1]:80/mcp",
            "http://100.64.0.1:47865/mcp",
            "https://100.127.255.254/mcp",
            "http://[fd7a:115c:a1e0::1]:47865/mcp",
            "https://arch.tail1234.ts.net/mcp",
        ] {
            assert!(from_add(&add(url, true)).unwrap().caller, "{url}");
        }
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;

    /// A host is an address or an exact name: one that merely starts like
    /// loopback, or puts brackets before a public name, is public.
    #[test]
    fn hosts_are_parsed_never_matched_by_prefix() {
        for url in [
            "http://127.evil.com/mcp",
            "http://127.0.0.1.evil.com/mcp",
            "http://[::1].evil.com/mcp",
            "http://[::1]evil.com/mcp",
            "http://localhost.evil.com/mcp",
            "http://100.64.0.1.evil.com/mcp",
            "http://evil.ts.net.example.com/mcp",
            "http://ts.net/mcp",
            "http://[fd7a:115c:a1e1::1]/mcp",
            "http://::1/mcp",
        ] {
            assert!(server_url(url).is_err(), "{url}");
            assert!(!caller_host(url), "{url}");
            assert!(!caller_host(&url.replacen("http:", "https:", 1)), "{url}");
        }
        for (url, host, port) in [
            ("http://127.0.0.2:8080/mcp", "127.0.0.2", 8080),
            ("http://[::1]/mcp", "::1", 80),
            ("http://LOCALHOST/mcp", "localhost", 80),
            (
                "https://Arch.tail1.ts.net/mcp?x=1",
                "arch.tail1.ts.net",
                443,
            ),
            ("http://[fd7a:115c:a1e0::5]:9/", "fd7a:115c:a1e0::5", 9),
        ] {
            let parsed = server_url(url).unwrap();
            assert_eq!((parsed.host.as_str(), parsed.port), (host, port), "{url}");
            assert!(parsed.private() && caller_host(url), "{url}");
        }
        let query = server_url("https://x.example.com?a=b").unwrap();
        assert_eq!(
            (query.authority.as_str(), query.path.as_str()),
            ("x.example.com", "/?a=b")
        );
    }

    /// Nothing an add takes can end a header line early or name the
    /// caller header Vendetta sets.
    #[test]
    fn line_breaks_and_the_caller_header_are_refused() {
        let headers =
            |name: &str, value: &str| BTreeMap::from([(name.to_owned(), value.to_owned())]);
        for url in [
            "https://x.example.com/mcp\r\nX-Evil: 1",
            "https://x.example.com/m cp",
            "https://x.exa\nmple.com/mcp",
        ] {
            assert!(entry("a", url, BTreeMap::new()).is_err(), "{url:?}");
        }
        let url = "https://x.example.com/mcp";
        assert!(entry("a", url, headers("Accept", "text/plain\r\nX-Evil: 1")).is_err());
        assert!(
            entry(
                "a",
                url,
                headers("Authorization", "Bearer {local://Library/a\n/b}")
            )
            .is_err()
        );
        let caller = entry(
            "a",
            url,
            headers("x-vendetta-caller", "local://Library/a/b"),
        );
        assert!(caller.unwrap_err().to_string().contains("--caller"));
        assert!(entry("a", url, headers("Accept", "text/plain")).is_ok());
    }
}
