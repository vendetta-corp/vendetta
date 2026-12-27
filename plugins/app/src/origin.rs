//! Which web pages may use this endpoint. A browser names the page's address
//! in `Origin` and no page can change it; any website could otherwise open
//! the socket of a server its visitor reaches. The iPhone app, the chooser and
//! other programs send none.

/// The web app as `vendetta-web` serves it unless told otherwise, on the device the page is open on.
/// No website can take either name.
const WEB_APP_HERE: [&str; 2] = ["http://127.0.0.1:8742", "http://localhost:8742"];

/// The pages allowed beside one at the endpoint's own address, as browsers write their origins.
#[derive(Clone, Debug)]
pub(crate) struct Pages(Vec<String>);

/// What a request says of the page it comes from.
#[derive(Debug, PartialEq)]
pub(crate) enum Asker {
    /// Not a page's, or one a browser never lets the page read.
    NoPage,
    /// An allowed page, with its origin.
    Page(String),
    Refused,
}

/// A request's headers that say which page sent it, each with every value it has.
pub(crate) struct Sent<'a> {
    pub origin: Vec<&'a [u8]>,
    pub host: Vec<&'a [u8]>,
    pub proto: Vec<&'a [u8]>,
}

impl Pages {
    /// The web app's page, at `web_address` and on the visitor's own device.
    pub(crate) fn new(web_address: Option<&str>) -> Pages {
        Pages(
            web_address
                .into_iter()
                .chain(WEB_APP_HERE)
                .filter_map(of_url)
                .collect(),
        )
    }

    /// Whether the page that sent a request may use this endpoint: one of
    /// these, or one at the very address the request came to.
    pub(crate) fn judge(&self, sent: &Sent) -> Asker {
        let origin = match sent.origin[..] {
            [] => return Asker::NoPage,
            [origin] => std::str::from_utf8(origin).ok(),
            _ => None,
        };
        match origin {
            Some(origin) if self.0.iter().any(|page| page == origin) || own(origin, sent) => {
                Asker::Page(origin.to_owned())
            }
            _ => Asker::Refused,
        }
    }
}

/// Whether `origin` is the address the request was sent to. A website can point
/// its own name at this computer once its page is open (DNS rebinding), so a
/// name counts only behind a certificate: over `https`, as the proxy says.
fn own(origin: &str, sent: &Sent) -> bool {
    let (&[host], Some((scheme, authority))) = (&sent.host[..], origin.split_once("://")) else {
        return false;
    };
    if !host.eq_ignore_ascii_case(authority.as_bytes()) {
        return false;
    }
    match scheme {
        "https" => sent.proto == [b"https"],
        "http" => unnamed(authority),
        _ => false,
    }
}

/// Whether `authority` is `localhost` or an IP address, which no website can take.
fn unnamed(authority: &str) -> bool {
    authority.parse::<std::net::SocketAddr>().is_ok()
        || authority.parse::<std::net::IpAddr>().is_ok()
        || authority
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .is_some_and(|inner| inner.parse::<std::net::Ipv6Addr>().is_ok())
        || authority == "localhost"
        || authority
            .strip_prefix("localhost:")
            .is_some_and(|port| port.parse::<u16>().is_ok())
}

/// The origin of the page at `url`, as a browser writes it: no path, and no
/// port that is the scheme's own.
fn of_url(url: &str) -> Option<String> {
    let origin = plain_origin(url)?;
    let port = if origin.starts_with("https:") {
        ":443"
    } else {
        ":80"
    };
    Some(origin.strip_suffix(port).unwrap_or(&origin).to_owned())
}

/// The origin of a plain `http(s)://host[:port]/…` whose host is a DNS name or an address.
fn plain_origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "https" | "http") {
        return None;
    }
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
    Some(format!("{scheme}://{authority}"))
}

/// `[plugins.app] web_address`: an `https://` address alone, or `http://` on
/// this computer, whose name no website can take.
pub(crate) fn validate(web_address: &str) -> anyhow::Result<()> {
    let address = web_address.strip_suffix('/').unwrap_or(web_address);
    let bare = address
        .split_once("://")
        .is_some_and(|(scheme, authority)| {
            !authority.contains(['/', '?', '#'])
                && (scheme == "https" || scheme == "http" && unnamed(authority))
        });
    anyhow::ensure!(
        bare && of_url(address).is_some(),
        "plugins.app.web_address must be an https:// address with no path"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judge(pages: &Pages, origin: &[&str], host: &str, proto: &str) -> Asker {
        pages.judge(&Sent {
            origin: origin.iter().map(|value| value.as_bytes()).collect(),
            host: vec![host.as_bytes()],
            proto: if proto.is_empty() {
                Vec::new()
            } else {
                vec![proto.as_bytes()]
            },
        })
    }

    #[test]
    fn a_page_is_taken_at_every_address_it_is_served_on() {
        let none = Pages::new(None);
        for (origin, host, proto) in [
            // Tailscale: the port address, and a Service's name.
            (
                "https://desk.tail1.ts.net:8743",
                "desk.tail1.ts.net:8743",
                "https",
            ),
            (
                "https://vendetta-desk.tail1.ts.net",
                "vendetta-desk.tail1.ts.net",
                "https",
            ),
            ("https://desk.tail1.ts.net", "Desk.tail1.ts.net", "https"),
            // This computer, with no proxy between.
            ("http://127.0.0.1:8743", "127.0.0.1:8743", ""),
            ("http://localhost:8743", "localhost:8743", ""),
            ("http://localhost", "localhost", ""),
            ("http://[::1]:8743", "[::1]:8743", ""),
            ("http://[::1]", "[::1]", ""),
            ("http://192.0.2.7", "192.0.2.7", "http"),
        ] {
            assert_eq!(
                judge(&none, &[origin], host, proto),
                Asker::Page(origin.into()),
                "{origin}"
            );
        }
        // The web app's address, whatever the request came to.
        let web = Pages::new(Some("https://Vendetta.example:443/"));
        assert_eq!(
            judge(&web, &["https://vendetta.example"], "127.0.0.1:8743", ""),
            Asker::Page("https://vendetta.example".into())
        );
        // The web app on the visitor's own device, set nowhere.
        for origin in ["http://127.0.0.1:8742", "http://localhost:8742"] {
            assert_eq!(
                judge(&none, &[origin], "desk.tail1.ts.net", "https"),
                Asker::Page(origin.into())
            );
        }
    }

    #[test]
    fn a_request_no_page_sent_passes() {
        assert_eq!(
            judge(&Pages::new(None), &[], "desk:8743", ""),
            Asker::NoPage
        );
    }

    #[test]
    fn any_other_page_is_refused() {
        let pages = Pages::new(Some("https://web.tail1.ts.net/"));
        let host = "desk.tail1.ts.net:8743";
        for origin in [
            "https://example.com",
            "null",
            "",
            "file://",
            // Look-alikes of the server's own address and the web app's.
            "https://desk.tail1.ts.net",
            "https://desk.tail1.ts.net:8744",
            "https://desk.tail1.ts.net:87430",
            "http://desk.tail1.ts.net:8743",
            "wss://desk.tail1.ts.net:8743",
            "https://desk.tail1.ts.net:8743.example.com",
            "https://desk.tail1.ts.net:8743@example.com",
            "https://example.com/desk.tail1.ts.net:8743",
            "https://xdesk.tail1.ts.net:8743",
            "https://desk.tail1.ts.net.:8743",
            "https://desk.tail1.ts.net:8743/",
            " https://desk.tail1.ts.net:8743",
            "http://web.tail1.ts.net",
            "https://web.tail1.ts.net:443",
            "https://web.tail1.ts.net.example.com",
            "https://my-web.tail1.ts.net",
            "https://tail1.ts.net",
            // Another program's page on this computer.
            "http://localhost:3000",
            "https://127.0.0.1:8742",
            "http://192.0.2.7:8742",
        ] {
            assert_eq!(
                judge(&pages, &[origin], host, "https"),
                Asker::Refused,
                "{origin:?}"
            );
        }
        let two = ["https://web.tail1.ts.net", "https://example.com"];
        assert_eq!(judge(&pages, &two, host, "https"), Asker::Refused);
        assert_eq!(
            judge(
                &Pages::new(None),
                &["http://localhost:3000"],
                "localhost:8743",
                ""
            ),
            Asker::Refused
        );
        let bytes = Sent {
            origin: vec![b"https://web.tail1.ts.net\xff"],
            host: vec![host.as_bytes()],
            proto: vec![b"https"],
        };
        assert_eq!(pages.judge(&bytes), Asker::Refused);
    }

    /// A website whose name now leads here sends an `Origin` equal to `Host`.
    #[test]
    fn a_name_pointed_at_this_computer_is_refused() {
        let none = Pages::new(None);
        for (origin, host, proto) in [
            ("http://evil.example:8743", "evil.example:8743", ""),
            ("http://evil.example:8743", "evil.example:8743", "https"),
            ("https://evil.example:8743", "evil.example:8743", ""),
            ("https://evil.example:8743", "evil.example:8743", "http"),
            (
                "http://localhost.evil.example",
                "localhost.evil.example",
                "",
            ),
            (
                "http://127.0.0.1.evil.example",
                "127.0.0.1.evil.example",
                "",
            ),
            (
                "http://localhost:x.evil.example",
                "localhost:x.evil.example",
                "",
            ),
            ("ftp://127.0.0.1:8743", "127.0.0.1:8743", ""),
        ] {
            assert_eq!(
                judge(&none, &[origin], host, proto),
                Asker::Refused,
                "{origin} {proto}"
            );
        }
        // No `Host`, or two, names no address of its own.
        for host in [vec![], vec![&b"127.0.0.1:1"[..], &b"127.0.0.1:1"[..]]] {
            let sent = Sent {
                origin: vec![b"http://127.0.0.1:1"],
                host,
                proto: Vec::new(),
            };
            assert_eq!(none.judge(&sent), Asker::Refused);
        }
    }

    #[test]
    fn a_web_address_is_an_address_alone() {
        for good in [
            "https://vendetta.example",
            "https://vendetta.example/",
            "https://vendetta.example:8444",
            "http://localhost:5180",
            "http://127.0.0.1:5180",
        ] {
            validate(good).unwrap();
        }
        for bad in [
            "",
            "*",
            "null",
            "vendetta.example",
            "wss://vendetta.example",
            "http://vendetta.example",
            "https://*.example",
            "https://vendetta.example/app",
            "https://vendetta.example?x",
            "https://user@vendetta.example",
            "https://a.example https://b.example",
        ] {
            assert!(validate(bad).is_err(), "{bad:?}");
        }
    }
}
