//! A repository on github.com, as a checkout's `origin` writes it.

use serde::{Deserialize, Serialize};
use std::{fmt, net::IpAddr};

/// `OWNER/NAME`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Repository(String);

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Repository {
    /// The repository of clone URL `url`; none when it is not on github.com.
    pub fn parse(url: &str) -> Option<Self> {
        let (host, path) = match url.split_once("://") {
            Some((_, rest)) => rest.split_once('/')?,
            // `git@github.com:OWNER/NAME`.
            None => url.split_once(':')?,
        };
        // `ssh.github.com:443` is its SSH where port 22 is closed.
        if !matches!(
            bare(host).as_str(),
            "github.com" | "www.github.com" | "ssh.github.com"
        ) {
            return None;
        }
        let path = path.trim_matches('/');
        let (owner, name) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
        let valid = |part: &str| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        (valid(owner) && (valid(name) || name == ".github"))
            .then(|| Self(format!("{owner}/{name}")))
    }

    /// The repository GitHub calls `full_name`, `OWNER/NAME`.
    pub fn named(full_name: &str) -> Option<Self> {
        Self::parse(&format!("https://github.com/{full_name}"))
    }

    pub fn owner_and_name(&self) -> (&str, &str) {
        self.0.split_once('/').unwrap_or_default()
    }

    /// Its path in GitHub's API.
    pub fn api(&self) -> String {
        format!("repos/{self}")
    }
}

/// `USER@HOST:PORT`'s host, in lower case, an IPv6 one without its brackets.
fn bare(authority: &str) -> String {
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(six) => six.split(']').next(),
        None => host.split(':').next(),
    };
    host.unwrap_or_default().to_ascii_lowercase()
}

/// Whether `url` names the machine it is read on.
pub fn is_loopback(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = bare(rest.split('/').next().unwrap_or_default());
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse()
            .is_ok_and(|ip: IpAddr| ip.is_loopback() || ip.is_unspecified())
}
