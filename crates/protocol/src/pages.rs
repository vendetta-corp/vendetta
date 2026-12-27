//! The names of pages agents write, a page's its file name without `.html`, and
//! the web base their links ([`crate::web`]) start with. The coordinator's app has
//! the pages of every worker, each named with its worker ([`fleet_page`]).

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

/// The address of the page at the app endpoint's `public_url`, which web links start with
/// without a `web_address`: `https://host:port/` for `wss://host:port/v1`.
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

/// Percent-encodes everything but RFC 3986's unreserved characters.
pub(crate) fn encode(text: &str) -> String {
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
        assert_eq!(page_of("build box", &name), Some("2026-10-29-arms"));
        for other in ["build", "build box~2026", "mini"] {
            assert_eq!(page_of(other, &name), None, "{other}");
        }
        assert_eq!(page_of("build box", "build box~"), None);
    }
}
