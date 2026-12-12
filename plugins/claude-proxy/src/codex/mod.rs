//! The admin's Codex login for the targets that take the Claude login
//! (#298): a target's Codex runs on a placeholder personal access token with
//! its base URLs on this proxy (`src/worker/login_bridge.rs`). Codex's one
//! check of that token (`whoami`) is answered here from the login's own
//! claims; requests on the allow list get the admin's ChatGPT token and
//! account and go to ChatGPT; WebSockets are declined, so Codex speaks plain
//! HTTP. The connection loop is `login_proxy`'s.

pub mod login;

use crate::login_proxy::{Plan, Service};
use login::Login;
use serde_json::json;
use std::sync::Arc;
use vendetta_git_proxy::http::{Framing, Upstream};

/// Where Codex's base URLs point on the target's side, under its origin:
/// `CODEX_AUTHAPI_BASE_URL`, `openai_base_url`, `chatgpt_base_url`.
pub const AUTHAPI_PATH: &str = "/authapi";
pub const OPENAI_PATH: &str = "/backend-api/codex";
pub const CHATGPT_PATH: &str = "/backend-api/";
/// Codex's check of its personal access token.
pub const WHOAMI: &str = "/authapi/v1/user-auth-credential/whoami";

/// What the proxy forwards: method and path, the query aside. Codex's
/// model calls, its model list, and the plan's usage, nothing else.
pub const ALLOWED: [(&str, &str); 4] = [
    ("POST", "/backend-api/codex/responses"),
    ("POST", "/backend-api/codex/responses/compact"),
    ("GET", "/backend-api/codex/models"),
    ("GET", "/backend-api/wham/usage"),
];

pub enum Route {
    Whoami,
    Upgrade,
    Forward,
    Refused,
}

pub fn route(method: &str, target: &str, upgrade: bool) -> Route {
    let path = target.split('?').next().unwrap_or_default();
    if upgrade {
        Route::Upgrade
    } else if method == "GET" && path == WHOAMI {
        Route::Whoami
    } else if ALLOWED.contains(&(method, path)) {
        Route::Forward
    } else {
        Route::Refused
    }
}

/// The admin's token and account, in place of the placeholder's.
pub fn credentials(token: &login::Token) -> Vec<(String, Vec<u8>)> {
    vec![
        (
            "Authorization".into(),
            format!("Bearer {}", token.access).into_bytes(),
        ),
        (
            "ChatGPT-Account-ID".into(),
            token.account.as_bytes().to_vec(),
        ),
    ]
}

/// The request's headers as forwarded (`login_proxy::rewrite`).
pub fn rewrite(
    headers: &[(String, Vec<u8>)],
    framing: Framing,
    host: &str,
    token: &login::Token,
) -> Vec<(String, Vec<u8>)> {
    crate::login_proxy::rewrite(headers, framing, host, credentials(token))
}

/// What `whoami` answers: the login's account, never its token or email.
pub fn whoami(token: &login::Token) -> String {
    json!({
        "email": null,
        "chatgpt_user_id": token.user,
        "chatgpt_account_id": token.account,
        "chatgpt_plan_type": token.plan,
        "chatgpt_account_is_fedramp": false,
    })
    .to_string()
}

/// Why an agent gets no Codex login here: none on `host`, where Codex logs
/// in, or the agent starts on its own worker's login.
pub fn login_unavailable(host: &str) -> String {
    format!(
        "Vendetta: the owner's Codex login is unavailable on {host}, which serves it; run `codex login` there, or start the agent on its own worker's ChatGPT login"
    )
}

/// The Codex login and ChatGPT, for `login_proxy::serve`.
pub struct Codex {
    pub upstream: Upstream,
    pub login: Arc<Login>,
}

impl Service for Codex {
    type Token = login::Token;
    const NAME: &'static str = "Codex";
    const BUSY: &'static str = r#"{"error":{"type":"vendetta_proxy","message":"Vendetta's Codex proxy has too many connections"}}"#;
    const LOG: &'static str = "codex";

    fn plan(&self, method: &str, target: &str, upgrade: bool) -> Plan<'_> {
        match route(method, target, upgrade) {
            Route::Upgrade => Plan::Upgrade,
            Route::Whoami => Plan::Local,
            Route::Forward => Plan::Forward {
                upstream: &self.upstream,
                target: target.to_owned(),
            },
            Route::Refused => Plan::Refused,
        }
    }

    fn token(&self) -> Option<login::Token> {
        self.login.for_request()
    }

    fn unavailable(&self) -> String {
        login_unavailable(&vendetta_protocol::programs::host_name())
    }

    fn local(&self, token: &login::Token) -> String {
        whoami(token)
    }

    fn credentials(&self, token: &login::Token) -> Vec<(String, Vec<u8>)> {
        credentials(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> login::Token {
        login::Token {
            access: "real-access".into(),
            expires_ms: None,
            account: "acct-1".into(),
            user: "user-1".into(),
            plan: "pro".into(),
        }
    }

    #[test]
    fn only_codexs_model_calls_and_usage_go_out() {
        assert!(matches!(
            route("POST", "/backend-api/codex/responses", false),
            Route::Forward
        ));
        assert!(matches!(
            route("GET", "/backend-api/codex/models?client_version=1", false),
            Route::Forward
        ));
        assert!(matches!(
            route("GET", "/backend-api/wham/usage", false),
            Route::Forward
        ));
        assert!(matches!(route("GET", WHOAMI, false), Route::Whoami));
        assert!(matches!(
            route("GET", "/backend-api/codex/responses", true),
            Route::Upgrade
        ));
        for (method, path) in [
            ("GET", "/backend-api/ps/plugins/installed"),
            ("POST", "/backend-api/codex/analytics-events/events"),
            ("POST", "/backend-api/files"),
            ("GET", "/backend-api/codex/responses"),
            ("POST", "/v1/messages"),
        ] {
            assert!(
                matches!(route(method, path, false), Route::Refused),
                "{path}"
            );
        }
    }

    #[test]
    fn the_placeholder_and_its_account_give_way_to_the_login() {
        let headers = vec![
            (
                "Authorization".to_owned(),
                b"Bearer at-placeholder".to_vec(),
            ),
            ("ChatGPT-Account-ID".to_owned(), b"acct-x".to_vec()),
            ("Content-Encoding".to_owned(), b"zstd".to_vec()),
            ("session-id".to_owned(), b"s".to_vec()),
            ("X-Forwarded-For".to_owned(), b"1.2.3.4".to_vec()),
        ];
        let out = rewrite(&headers, Framing::Length(3), "chatgpt.com", &token());
        let get = |name: &str| {
            out.iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| String::from_utf8_lossy(value).into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(get("authorization"), ["Bearer real-access"]);
        assert_eq!(get("chatgpt-account-id"), ["acct-1"]);
        assert_eq!(get("content-encoding"), ["zstd"]);
        assert_eq!(get("content-length"), ["3"]);
        assert_eq!(get("host"), ["chatgpt.com"]);
        assert!(get("x-forwarded-for").is_empty());
        let answer: serde_json::Value = serde_json::from_str(&whoami(&token())).unwrap();
        assert_eq!(answer["chatgpt_account_id"], "acct-1");
        assert!(answer["email"].is_null());
        assert!(!whoami(&token()).contains("real-access"));
    }
}
