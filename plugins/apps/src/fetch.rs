//! Reading an added source over https: its index and an app's files, each
//! bounded, redirects followed only on the index's host.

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

/// The host of an `https://` URL, lowercased.
pub fn host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty() && !host.contains(['@', ' ']) && !host.chars().any(char::is_control))
        .then(|| host.to_ascii_lowercase())
}

/// A URL sources may name: https with a host.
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
            let agent =
                ureq::Agent::new_with_config(vendetta_http::strict(left).https_only(true).build());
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
                    format!("https://{host_of_index}{next}")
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
            return response
                .body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .with_context(|| format!("{url}: over {} KiB, or cut short", limit / 1024));
        }
        bail!("{url}: too many redirects")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_https_and_files_sit_beside_the_index() {
        assert_eq!(
            host("https://Ana.example/apps/index.json").as_deref(),
            Some("ana.example")
        );
        for bad in ["http://a/x", "https:///x", "https://u@a/x", "file:///x"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        assert_eq!(
            beside("https://a.example/apps/index.json?v=1", "gym/index.html"),
            "https://a.example/apps/gym/index.html"
        );
    }
}
