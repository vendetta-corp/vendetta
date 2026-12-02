//! A fill's origin check: the page's origin must be on a site the item lists,
//! as a password manager's autofill matches, so a look-alike page gets
//! nothing.

/// `SCHEME://HOST[:PORT]` of a URL, lowercased; a bare host reads as https.
/// `None` for anything without a host, or with user info.
pub(crate) fn origin(url: &str) -> Option<(String, String, Option<u16>)> {
    let url = url.trim();
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("https".to_owned(), url),
    };
    if !matches!(scheme.as_str(), "https" | "http") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') || authority.is_empty() {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(']') || host.ends_with(']') => {
            (host, Some(port.parse::<u16>().ok()?))
        }
        _ => (authority, None),
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':'))
    {
        return None;
    }
    Some((scheme, host, port))
}

/// The page's origin as kept in the audit.
pub(crate) fn shown(url: &str) -> Option<String> {
    origin(url).map(|(scheme, host, port)| match port {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

/// The registrable domain of `host` (`accounts.google.com` → `google.com`),
/// or `None` for an IP address or a public suffix itself.
fn site(host: &str) -> Option<String> {
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
        return None;
    }
    let domain = psl::domain(host.as_bytes())?;
    if !domain.suffix().is_known() {
        return None;
    }
    std::str::from_utf8(domain.as_bytes())
        .ok()
        .map(str::to_owned)
}

/// Whether a page at `page` may get a value of an item listing `urls`: the
/// same host (and the item's scheme, or https), or an https page on the same
/// registrable domain as an item URL.
pub(crate) fn matches(page: &str, urls: &[String]) -> bool {
    let Some((scheme, host, port)) = origin(page) else {
        return false;
    };
    urls.iter().filter_map(|url| origin(url)).any(|(s, h, p)| {
        if h == host {
            return port == p && (scheme == s || scheme == "https");
        }
        scheme == "https" && site(&host).is_some_and(|site| Some(site) == self::site(&h))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(list: &[&str]) -> Vec<String> {
        list.iter().map(|url| (*url).to_owned()).collect()
    }

    #[test]
    fn a_page_on_the_items_site_matches_and_a_look_alike_does_not() {
        let google = urls(&["https://workspace.google.com/"]);
        assert!(matches(
            "https://accounts.google.com/v3/signin?x=1",
            &google
        ));
        assert!(matches("https://workspace.google.com", &google));
        assert!(!matches("http://accounts.google.com/", &google));
        assert!(!matches(
            "https://accounts.google.com.evil.example/",
            &google
        ));
        assert!(!matches("https://google.com-login.example/", &google));
        assert!(!matches("https://user@accounts.google.com/", &google));
        // A bare host in the item reads as https.
        assert!(matches(
            "https://admin.google.com/",
            &urls(&["admin.google.com"])
        ));
        // Public suffixes are never a site: one github.io page is not another.
        let pages = urls(&["https://alice.github.io/"]);
        assert!(!matches("https://mallory.github.io/", &pages));
        assert!(matches("https://alice.github.io/login", &pages));
        assert!(!matches(
            "https://bank.co.uk/",
            &urls(&["https://shop.co.uk"])
        ));
        // A local test page matches only its own host and port.
        let local = urls(&["http://127.0.0.1:8123/"]);
        assert!(matches("http://127.0.0.1:8123/form.html", &local));
        assert!(!matches("http://127.0.0.1:9999/form.html", &local));
        assert!(!matches("about:blank", &local));
        assert!(!matches("https://anything.example/", &[]));
        assert_eq!(
            shown("HTTPS://Accounts.Google.com/x?y").as_deref(),
            Some("https://accounts.google.com")
        );
    }
}
