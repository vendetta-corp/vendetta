//! The providers: plugins serving `secrets-SCHEME`, found in the services
//! registry by name alone. The worker calls them as itself; they never hear
//! of agents or grants.

use anyhow::{Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{
    DESCRIBE, DescribeArgs, Described, ErrorCode, ProviderStatus, REVEAL, RevealArgs, Revealed,
    SEARCH, SERVICE_PREFIX, STATUS, SearchArgs, SearchResult, SecretRef, service_for,
};
use vendetta_secrets::coded;

/// How often a call waiting for its provider looks again.
const LOOK: Duration = Duration::from_millis(200);
/// A provider's answer at most, beyond its own `deadline_ms`.
const DEADLINE: Duration = Duration::from_secs(60);

/// Each scheme served now, with its plugin, by scheme.
pub(crate) fn served() -> Vec<(String, String)> {
    let listing = vendetta_plugins::services::list();
    let mut found: Vec<(String, String)> = listing["services"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|service| {
            let scheme = service["name"].as_str()?.strip_prefix(SERVICE_PREFIX)?;
            Some((scheme.to_owned(), service["plugin"].as_str()?.to_owned()))
        })
        .collect();
    found.sort();
    found
}

/// Calls `method` of `scheme`'s provider, waiting up to `wait` for one to
/// declare it.
fn call<A: Serialize, R: DeserializeOwned>(
    scheme: &str,
    method: &str,
    args: &A,
    wait: Duration,
    stop: &AtomicBool,
) -> Result<R> {
    let service = service_for(scheme);
    let until = Instant::now() + wait;
    while !vendetta_plugins::services::declares(&service, method) {
        if stop.load(Ordering::Acquire) {
            bail!("secrets_failed: the caller went");
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(coded(
                ErrorCode::Unavailable,
                &format!("no plugin serves {service}"),
            ));
        }
        std::thread::sleep(left.min(LOOK));
    }
    let answer = vendetta_plugins::services::call_as_worker(
        &service,
        method,
        serde_json::to_value(args)?,
        None,
        Some(DEADLINE),
        stop,
    )
    .map_err(|error| {
        let text = format!("{error:#}");
        match ErrorCode::of(&text) {
            // The provider's own code, and only that: its words stay its own.
            Some(code) => coded(code, ""),
            None if text.starts_with("service_gone") || text.starts_with("service_unknown") => {
                coded(ErrorCode::Unavailable, &format!("{service} stopped"))
            }
            None => coded(ErrorCode::Failed, &format!("{service} {method} failed")),
        }
    })?;
    serde_json::from_value::<R>(answer).map_err(|_| {
        coded(
            ErrorCode::Failed,
            &format!("{service} answered {method} wrongly"),
        )
    })
}

/// The worker's own call to `scheme`'s provider, with routing's waiting and
/// error mapping: for callers outside this module.
pub(crate) fn provider_call(
    scheme: &str,
    method: &str,
    args: Value,
    wait: Duration,
    stop: &AtomicBool,
) -> Result<Value> {
    call(scheme, method, &args, wait, stop)
}

pub(crate) fn status(scheme: &str, stop: &AtomicBool) -> Result<ProviderStatus> {
    call(
        scheme,
        STATUS,
        &Value::Object(Default::default()),
        Duration::ZERO,
        stop,
    )
}

pub(crate) fn search(scheme: &str, args: &SearchArgs, stop: &AtomicBool) -> Result<SearchResult> {
    call(scheme, SEARCH, args, Duration::ZERO, stop)
}

pub(crate) fn describe(
    reference: &SecretRef,
    wait: Duration,
    stop: &AtomicBool,
) -> Result<Described> {
    call(
        reference.scheme(),
        DESCRIBE,
        &DescribeArgs {
            reference: reference.clone(),
        },
        wait,
        stop,
    )
}

pub(crate) fn save(
    scheme: &str,
    args: &vendetta_protocol::secrets::SaveArgs,
    stop: &AtomicBool,
) -> Result<vendetta_protocol::secrets::Saved> {
    call(
        scheme,
        vendetta_protocol::secrets::SAVE,
        args,
        Duration::ZERO,
        stop,
    )
}

pub(crate) fn urls(
    scheme: &str,
    args: &vendetta_protocol::secrets::UrlsArgs,
    stop: &AtomicBool,
) -> Result<Vec<String>> {
    let found: vendetta_protocol::secrets::ItemUrls = call(
        scheme,
        vendetta_protocol::secrets::URLS,
        args,
        Duration::ZERO,
        stop,
    )?;
    Ok(found.urls)
}

pub(crate) fn reveal(scheme: &str, args: &RevealArgs, stop: &AtomicBool) -> Result<Revealed> {
    let revealed: Revealed = call(scheme, REVEAL, args, Duration::ZERO, stop)?;
    if revealed.value.expose().len() > vendetta_protocol::secrets::MAX_VALUE {
        return Err(coded(ErrorCode::TooLarge, ""));
    }
    Ok(revealed)
}
