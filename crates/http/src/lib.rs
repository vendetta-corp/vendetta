//! The strict HTTP client for requests that change something elsewhere (a sent
//! message, an upload): one deadline, no redirects, status codes as responses
//! the caller judges, a bounded header, and no pooled connection, so ureq can
//! never replay an uncertain request on a stale one. Callers add what differs,
//! such as `https_only` or `proxy(None)`, before `build`.

use std::time::Duration;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_keeps_no_connection_and_follows_no_redirect() {
        let config = strict(Duration::from_secs(7)).build();
        assert_eq!(config.max_idle_connections(), 0);
        assert_eq!(config.max_redirects(), 0);
        assert!(!config.http_status_as_error());
        assert_eq!(config.max_response_header_size(), MAX_RESPONSE_HEADER);
        assert_eq!(config.timeouts().global, Some(Duration::from_secs(7)));
    }
}
