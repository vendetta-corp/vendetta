//! The strict HTTP client for requests that change something elsewhere (a sent
//! message, an upload): one deadline, no redirects, status codes as responses
//! the caller judges, a bounded header, and no pooled connection, so ureq can
//! never replay an uncertain request on a stale one. Callers add what differs,
//! such as `https_only` or `proxy(None)`, before `build` or [`agent`].
//! A request that changes nothing can be left as its caller stops ([`cut`]).

use std::{
    sync::mpsc::{self, RecvTimeoutError},
    time::Duration,
};
use ureq::{config::ConfigBuilder, typestate::AgentScope};

/// Response headers larger than this fail the request.
pub const MAX_RESPONSE_HEADER: usize = 16 * 1024;

/// The strict settings with `timeout` for the whole request.
pub fn strict(timeout: Duration) -> ConfigBuilder<AgentScope> {
    ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .max_response_header_size(MAX_RESPONSE_HEADER)
        .max_idle_connections(0)
        .timeout_global(Some(timeout))
}

/// [`strict`] with proxies disabled (`proxy(None)`).
pub fn strict_direct(timeout: Duration) -> ConfigBuilder<AgentScope> {
    strict(timeout).proxy(None)
}

/// [`strict`] configured for either HTTPS-only production endpoints (keeping any
/// environment proxy) or plain HTTP loopback endpoints (`https_only(false)` and
/// `proxy(None)`).
pub fn strict_for(timeout: Duration, https_only: bool) -> ConfigBuilder<AgentScope> {
    let builder = strict(timeout).https_only(https_only);
    if https_only {
        builder
    } else {
        // Loopback: never through a proxy the environment names.
        builder.proxy(None)
    }
}

/// Builds a [`ureq::Agent`] from a configured builder.
pub fn agent(builder: ConfigBuilder<AgentScope>) -> ureq::Agent {
    ureq::Agent::new_with_config(builder.build())
}

/// How soon [`cut`] notices a stop.
const STOP_CHECK: Duration = Duration::from_millis(100);

/// Runs `request` on a thread of its own and gives its result, or `None` once `stopping`: it is
/// then left to end by itself. Only for a request that changes nothing elsewhere, its answer read
/// whole within it.
pub fn cut<T: Send + 'static>(
    stopping: impl Fn() -> bool,
    request: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    if stopping() {
        return None;
    }
    let (done, result) = mpsc::sync_channel(1);
    let thread = vendetta_instance::spawn(move || {
        let _ = done.send(request());
    });
    loop {
        match result.recv_timeout(STOP_CHECK) {
            Ok(result) => return Some(result),
            Err(RecvTimeoutError::Timeout) if stopping() => return None,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let panic = thread.join().expect_err("it sends before it ends");
                std::panic::resume_unwind(panic);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn a_cut_request_gives_its_result_unless_stopping() {
        assert_eq!(cut(|| false, || 7), Some(7));
        assert_eq!(cut(|| true, || 7), None);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let (_held, release) = mpsc::channel::<()>();
        // The request itself sees the stop come, and never ends.
        let left = cut(
            move || stopped.load(Ordering::Relaxed),
            move || {
                stop.store(true, Ordering::Relaxed);
                let _ = release.recv();
            },
        );
        assert_eq!(left, None);
    }

    #[test]
    fn strict_keeps_no_connection_and_follows_no_redirect() {
        let config = strict(Duration::from_secs(7)).build();
        assert_eq!(config.max_idle_connections(), 0);
        assert_eq!(config.max_redirects(), 0);
        assert!(!config.http_status_as_error());
        assert_eq!(config.max_response_header_size(), MAX_RESPONSE_HEADER);
        assert_eq!(config.timeouts().global, Some(Duration::from_secs(7)));
    }

    #[test]
    fn strict_direct_disables_proxy() {
        let config = strict_direct(Duration::from_secs(5)).build();
        assert!(config.proxy().is_none());
        assert_eq!(config.timeouts().global, Some(Duration::from_secs(5)));
    }

    #[test]
    fn strict_for_sets_https_only_and_disables_proxy_for_http() {
        let https = strict_for(Duration::from_secs(4), true).build();
        assert!(https.https_only());

        let http = strict_for(Duration::from_secs(4), false).build();
        assert!(!http.https_only());
        assert!(http.proxy().is_none());
    }
}
