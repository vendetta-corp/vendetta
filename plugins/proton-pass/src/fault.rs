//! What a failed call answers: a code and fixed words. pass-cli's own output
//! is only matched against allowlisted markers here, never passed on, and no
//! name an agent chose (a vault, an item, a field) is ever part of the words.

use std::fmt;
use vendetta_protocol::secrets::ErrorCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub code: ErrorCode,
    pub words: &'static str,
}

impl Fault {
    pub const fn new(code: ErrorCode, words: &'static str) -> Self {
        Self { code, words }
    }

    pub const fn failed(words: &'static str) -> Self {
        Self::new(ErrorCode::Failed, words)
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.words.is_empty() {
            out.write_str(self.code.as_str())
        } else {
            write!(out, "{}: {}", self.code.as_str(), self.words)
        }
    }
}

pub const NOT_FOUND: Fault = Fault::new(ErrorCode::NotFound, "");
pub const AMBIGUOUS: Fault = Fault::new(
    ErrorCode::Ambiguous,
    "more than one matches that name; use the id",
);
pub const NO_FIELD: Fault = Fault::new(ErrorCode::NoField, "");
pub const TOO_LARGE: Fault = Fault::new(ErrorCode::TooLarge, "");
pub const READ_ONLY: Fault = Fault::new(ErrorCode::ReadOnly, "");
pub const UNREACHABLE: Fault = Fault::failed("Proton Pass is unreachable");
pub const TIMED_OUT: Fault = Fault::failed("pass-cli did not answer in time");
pub const STOPPED: Fault = Fault::failed("the call was cancelled");
pub const NOT_INSTALLED: Fault = Fault::failed("pass-cli could not be started");

/// The session is gone or expired: a login with the token renews it.
pub fn signed_out_marker(diagnostic: &str) -> bool {
    let combined = [
        "error getting personal access token name",
        "request",
        "failed to authenticate",
        "session",
    ];
    combined.iter().all(|marker| diagnostic.contains(marker))
        || [
            "requires an authenticated client",
            "session expired",
            "session has expired",
            "session has been invalidated",
            "invalid session",
            "invalid access token",
            "unauthorized",
            "status: 401",
        ]
        .iter()
        .any(|marker| diagnostic.contains(marker))
}

fn network(diagnostic: &str) -> bool {
    [
        "error sending request",
        "dns error",
        "failed to lookup address",
        "connection refused",
        "connection reset",
        "tcp connect error",
        "operation timed out",
        "network is unreachable",
        "network error",
    ]
    .iter()
    .any(|marker| diagnostic.contains(marker))
}

fn keyring(diagnostic: &str) -> bool {
    [
        "nostorageaccess",
        "error accessing credential",
        "encryption key",
        "secret service",
    ]
    .iter()
    .any(|marker| diagnostic.contains(marker))
}

fn forbidden(diagnostic: &str) -> bool {
    [
        "status: 403",
        "forbidden",
        "permission",
        "not allowed",
        "insufficient",
    ]
    .iter()
    .any(|marker| diagnostic.contains(marker))
}

/// What a failed pass-cli command means, by what it printed.
pub fn classify(diagnostic: &str, writing: bool) -> Fault {
    if signed_out_marker(diagnostic) {
        Fault::new(
            ErrorCode::SignedOut,
            "the Proton Pass session ended; sign in again",
        )
    } else if keyring(diagnostic) {
        Fault::failed("pass-cli could not read its key from the keyring")
    } else if network(diagnostic) {
        UNREACHABLE
    } else if diagnostic.contains("field does not exist") {
        NO_FIELD
    } else if writing && forbidden(diagnostic) {
        READ_ONLY
    } else if forbidden(diagnostic) {
        Fault::failed("Proton Pass refused this session access")
    } else if diagnostic.contains("not found") || diagnostic.contains("no item found") {
        NOT_FOUND
    } else if diagnostic.contains("proton_pass_agent_reason") {
        Fault::failed("pass-cli refused the reason")
    } else {
        Fault::failed("pass-cli failed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_lead_and_words_are_fixed() {
        assert_eq!(NOT_FOUND.to_string(), "secrets_not_found");
        assert_eq!(
            ErrorCode::of(&AMBIGUOUS.to_string()),
            Some(ErrorCode::Ambiguous)
        );
        let cases = [
            (
                "error: this operation requires an authenticated client",
                ErrorCode::SignedOut,
            ),
            (
                "error getting personal access token name\nrequest failed to authenticate session",
                ErrorCode::SignedOut,
            ),
            ("error: field does not exist: Token", ErrorCode::NoField),
            (
                "error retrieving item\ncaused by: item not found",
                ErrorCode::NotFound,
            ),
            ("error: no item found with title: x", ErrorCode::NotFound),
            ("error sending request for url", ErrorCode::Failed),
            ("error creating login item: status: 403", ErrorCode::Failed),
            ("something new", ErrorCode::Failed),
        ];
        for (text, code) in cases {
            assert_eq!(classify(text, false).code, code, "{text}");
        }
        assert_eq!(classify("status: 403 forbidden", true), READ_ONLY);
        assert_eq!(
            classify("status: 403 forbidden", false).code,
            ErrorCode::Failed
        );
    }
}
