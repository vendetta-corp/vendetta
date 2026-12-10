//! `[coordinator]`: the coordinator this worker joined, and what its URL must be.

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

/// `[coordinator]` in a worker's config: which coordinator it joined.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    /// The coordinator's address, as `vendetta coordinator join` wrote it.
    pub(crate) url: String,
}

pub(crate) fn validate(settings: &Option<Settings>) -> Result<()> {
    if let Some(settings) = settings {
        endpoint(&settings.url).context("[coordinator] url")?;
    }
    Ok(())
}

/// The `/v1/worker` endpoint of a coordinator `url`: `http`, `https`,
/// `ws`, or `wss`, with no path but `/`.
pub(crate) fn endpoint(url: &str) -> Result<String> {
    let url = url.trim_end_matches('/');
    let (scheme, rest) = url
        .split_once("://")
        .context("A coordinator URL starts with https://, http://, wss://, or ws://")?;
    let scheme = match scheme {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        _ => bail!("A coordinator URL starts with https://, http://, wss://, or ws://"),
    };
    ensure!(
        !rest.is_empty()
            && !rest.contains(['/', '?', '#', '@'])
            && !rest.chars().any(|c| c.is_whitespace() || c.is_control()),
        "A coordinator URL is its scheme and host, with an optional port"
    );
    Ok(format!("{scheme}://{rest}/v1/worker"))
}
