//! Web links to pages agents write: `<web base>/?page=<name>`, where the web
//! base is the app's `public_url` as an HTTP origin and the name is the
//! page's file name without `.html`. The coordinator's app has the pages of
//! every worker, each named with its worker ([`fleet_page`]).

/// What a page of `worker` is called away from it: on the coordinator's app,
/// and on another worker's.
pub fn fleet_page(worker: &str, page: &str) -> String {
    format!("{worker}~{page}")
}

/// The page of `worker` that `name` is, as [`fleet_page`] names it.
pub fn page_of<'a>(worker: &str, name: &'a str) -> Option<&'a str> {
    name.strip_prefix(worker)?
        .strip_prefix('~')
        .filter(|page| !page.is_empty())
}

/// The web client's address for the app endpoint's `public_url`:
/// `wss://host:port/v1` serves it at `https://host:port/`.
pub fn web_base(public_url: &str) -> Option<String> {
    let (scheme, rest) = public_url.trim().split_once("://")?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "wss" | "https" => "https",
        "ws" | "http" => "http",
        _ => return None,
    };
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty() && !host.contains(['@', ' ']) && !host.chars().any(char::is_control))
        .then(|| format!("{scheme}://{host}/"))
}

/// A page's web link: it opens in the web client, and in a reply it attaches
/// the page as a `file://` link does.
pub fn page_link(public_url: &str, page: &str) -> Option<String> {
    Some(format!("{}?page={}", web_base(public_url)?, encode(page)))
}

/// The page a web link names, when it is exactly `<web base>?page=<name>` for
/// this `public_url` and the name is one file name.
pub fn linked_page(link: &str, public_url: &str) -> Option<String> {
    let encoded = link
        .strip_prefix(&web_base(public_url)?)?
        .strip_prefix("?page=")?;
    if encoded.contains(['&', '#', '?', '/']) {
        return None;
    }
    percent_decode(encoded).filter(|page| {
        !page.is_empty()
            && !page.starts_with('.')
            && !page.chars().any(|ch| ch == '/' || ch.is_control())
    })
}

/// Percent-encodes everything but RFC 3986's unreserved characters.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Percent-decodes to UTF-8; `+` stays a plus.
pub fn percent_decode(text: &str) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_links_use_the_public_url_as_an_https_origin() {
        let url = "wss://arch.example.ts.net:8743/v1";
        assert_eq!(
            web_base(url).as_deref(),
            Some("https://arch.example.ts.net:8743/")
        );
        assert_eq!(
            page_link(url, "2026-10-29-arms-delts-core").as_deref(),
            Some("https://arch.example.ts.net:8743/?page=2026-10-29-arms-delts-core")
        );
        assert_eq!(
            page_link("ws://127.0.0.1:8743/v1?x#y", "tcp handshake+ä").as_deref(),
            Some("http://127.0.0.1:8743/?page=tcp%20handshake%2B%C3%A4")
        );
        assert_eq!(web_base("wss://host").as_deref(), Some("https://host/"));
        for bad in [
            "",
            "host:8743/v1",
            "ftp://host/",
            "wss:///v1",
            "wss://user@host/v1",
        ] {
            assert_eq!(web_base(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_page_away_from_its_worker_is_named_with_it() {
        let name = fleet_page("build box", "2026-10-29-arms");
        assert_eq!(name, "build box~2026-10-29-arms");
        assert_eq!(
            page_link("wss://hub.ts.net/v1", &name).as_deref(),
            Some("https://hub.ts.net/?page=build%20box~2026-10-29-arms")
        );
        assert_eq!(page_of("build box", &name), Some("2026-10-29-arms"));
        for other in ["build", "build box~2026", "mini"] {
            assert_eq!(page_of(other, &name), None, "{other}");
        }
        assert_eq!(page_of("build box", "build box~"), None);
    }

    #[test]
    fn a_link_names_a_page_only_with_exactly_this_base() {
        let url = "wss://host.ts.net:8743/v1";
        for page in ["2026-10-29-arms", "tcp handshake+ä", "a.b"] {
            let link = page_link(url, page).unwrap();
            assert_eq!(linked_page(&link, url).as_deref(), Some(page), "{link}");
        }
        for other in [
            "https://other.ts.net:8743/?page=x",
            "https://host.ts.net/?page=x",
            "http://host.ts.net:8743/?page=x",
            "https://host.ts.net:8743?page=x",
            "https://host.ts.net:8743/app?page=x",
            "https://host.ts.net:8743/?page=x&y=1",
            "https://host.ts.net:8743/?page=a%2Fb",
            "https://host.ts.net:8743/?page=%ZZ",
            "https://host.ts.net:8743/?page=%2E%2E",
            "https://host.ts.net:8743/?page=",
            "https://host.ts.net:8743/?other=x",
        ] {
            assert_eq!(linked_page(other, url), None, "{other}");
        }
        assert_eq!(
            linked_page("https://host.ts.net:8743/?page=x", "not a url"),
            None
        );
    }
}
