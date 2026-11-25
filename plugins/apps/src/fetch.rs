//! Reading an added source over https (http only to loopback, for tests):
//! its index and an app's files, each bounded, redirects followed only on
//! the index's host.

use anyhow::{Context, Result, bail, ensure};
use std::time::{Duration, Instant};

/// Everything one fetch (an index, or all of an app's files) may take.
pub const DEADLINE: Duration = Duration::from_secs(8);
const HOPS: usize = 3;

/// Gets what the source's reader asks for.
pub trait Fetch {
    fn get(&self, url: &str, host: &str, limit: u64, deadline: Instant) -> Result<Vec<u8>>;
}

/// Over https.
pub struct Https;

/// The origin of a URL a source may name, lowercased: `https://HOST`, or
/// `http://HOST` only for a loopback host, for tests.
pub fn host(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let host = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    if host.is_empty() || host.contains(['@', ' ']) || host.chars().any(char::is_control) {
        return None;
    }
    match scheme.as_str() {
        "https" => Some(format!("https://{host}")),
        "http" if loopback(&host) => Some(format!("http://{host}")),
        _ => None,
    }
}

/// Whether `host` (with any port) is this machine's loopback.
fn loopback(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };
    name == "localhost"
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// A URL sources may name: https with a host (http to loopback, for tests).
pub fn check_url(url: &str) -> Result<()> {
    ensure!(
        url.len() <= 2000 && host(url).is_some(),
        "A source is an https URL"
    );
    Ok(())
}

/// Where `ID/PATH` beside the index is.
pub fn beside(index_url: &str, path: &str) -> String {
    let base = index_url.split(['?', '#']).next().unwrap_or(index_url);
    let base = base.rsplit_once('/').map_or(base, |(dir, _)| dir);
    format!("{base}/{path}")
}

impl Fetch for Https {
    fn get(
        &self,
        url: &str,
        host_of_index: &str,
        limit: u64,
        deadline: Instant,
    ) -> Result<Vec<u8>> {
        let mut url = url.to_owned();
        for _ in 0..=HOPS {
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
                .context("Took too long")?;
            let https = host_of_index.starts_with("https://");
            let mut config = vendetta_http::strict(left).https_only(https);
            if !https {
                // Loopback: never through a proxy the environment names.
                config = config.proxy(None);
            }
            let agent = ureq::Agent::new_with_config(config.build());
            let mut response = agent
                .get(&url)
                .call()
                .map_err(|error| anyhow::anyhow!("{url}: {error}"))?;
            let status = response.status().as_u16();
            if (300..400).contains(&status) {
                let next = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .context("A redirect without a location")?;
                let next = if next.starts_with('/') {
                    format!("{host_of_index}{next}")
                } else {
                    next.to_owned()
                };
                ensure!(
                    host(&next).as_deref() == Some(host_of_index),
                    "{url} redirects off {host_of_index}"
                );
                url = next;
                continue;
            }
            ensure!((200..300).contains(&status), "{url}: HTTP {status}");
            // ureq refuses a body of exactly its limit: one byte of room,
            // and the length judged here.
            let body = response
                .body_mut()
                .with_config()
                .limit(limit.saturating_add(1))
                .read_to_vec()
                .with_context(|| format!("{url}: over {limit} bytes, or cut short"))?;
            ensure!(body.len() as u64 <= limit, "{url}: over {limit} bytes");
            return Ok(body);
        }
        bail!("{url}: too many redirects")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serves one response on loopback, then ends.
    fn serve_once(body: &'static [u8]) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
        });
        format!("http://{address}/index.json")
    }

    #[test]
    fn a_body_of_exactly_its_limit_reads_and_one_byte_more_does_not() {
        let deadline = || Instant::now() + DEADLINE;
        let url = serve_once(b"0123456789");
        let origin = host(&url).unwrap();
        assert_eq!(
            Https.get(&url, &origin, 10, deadline()).unwrap(),
            b"0123456789"
        );
        let url = serve_once(b"0123456789");
        let origin = host(&url).unwrap();
        assert!(Https.get(&url, &origin, 9, deadline()).is_err());
    }

    #[test]
    fn urls_are_https_and_files_sit_beside_the_index() {
        assert_eq!(
            host("https://Ana.example/apps/index.json").as_deref(),
            Some("https://ana.example")
        );
        for bad in [
            "http://a/x",
            "http://example.com:80/x",
            "http://127.0.0.1.example/x",
            "https:///x",
            "https://u@a/x",
            "file:///x",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        for loopback in [
            "http://127.0.0.1:8080/i.json",
            "http://localhost/i.json",
            "http://[::1]:9/i.json",
        ] {
            assert!(check_url(loopback).is_ok(), "{loopback}");
        }
        // Another scheme on the same host is another origin.
        assert_ne!(host("http://127.0.0.1:1/"), host("https://127.0.0.1:1/"));
        assert_eq!(
            beside("https://a.example/apps/index.json?v=1", "gym/index.html"),
            "https://a.example/apps/gym/index.html"
        );
    }
}
