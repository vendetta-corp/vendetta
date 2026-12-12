//! The admin's Antigravity (Google) login for the targets that take the
//! Claude login (#299): a target's `agy` runs on a placeholder in its token
//! file, with its Cloud Code and user info URLs on this proxy
//! (`CLOUD_CODE_URL`, `USER_INFO_OVERRIDE_URL`; `src/worker/login_bridge.rs`).
//! Requests on the allow list get the admin's Google token and go to Cloud
//! Code or Google's user info; nothing else does. The connection loop is
//! `login_proxy`'s.

pub mod login;

use crate::login_proxy::{Plan, Service};
use login::Login;
use std::sync::Arc;
use vendetta_git_proxy::http::Upstream;

/// Where `USER_INFO_OVERRIDE_URL` points under the target's origin, and
/// where that path goes on the user info upstream.
pub const USERINFO_PATH: &str = "/userinfo";
pub const USERINFO_UPSTREAM_PATH: &str = "/oauth2/v2/userinfo";

/// The Cloud Code methods the proxy forwards, each `POST /v1internal:NAME`:
/// sign-in and onboarding, models and settings an agent reads, its quota,
/// its model calls, and the checks its web tools ask for. Remote control,
/// devices, settings writes, and analytics are not on it.
pub const METHODS: [&str; 17] = [
    "loadCodeAssist",
    "onboardUser",
    "fetchUserInfo",
    "fetchAdminControls",
    "fetchAvailableModels",
    "fetchCodeCustomizationState",
    "listModelConfigs",
    "listExperiments",
    "retrieveUserQuota",
    "retrieveUserQuotaSummary",
    "generateContent",
    "streamGenerateContent",
    "countTokens",
    "writeTrajectoryAcls",
    "checkUrlDenylist",
    "checkUrlAntivirus",
    "fetchFromTrawlerCache",
];

pub enum Route {
    UserInfo,
    CloudCode,
    Refused,
}

pub fn route(method: &str, target: &str, upgrade: bool) -> Route {
    let path = target.split('?').next().unwrap_or_default();
    if upgrade {
        return Route::Refused;
    }
    if method == "GET" && path == USERINFO_PATH {
        return Route::UserInfo;
    }
    match path.strip_prefix("/v1internal:") {
        Some(name) if method == "POST" && METHODS.contains(&name) => Route::CloudCode,
        _ => Route::Refused,
    }
}

/// Why an agent gets no Antigravity login here: none on `host`, where agy
/// signs in, or the agent starts on its own worker's login.
pub fn login_unavailable(host: &str) -> String {
    format!(
        "Vendetta: the owner's Antigravity login is unavailable on {host}, which serves it; run `agy` and sign in there, or start the agent on its own worker's Google login"
    )
}

/// The Antigravity login, Cloud Code, and Google's user info, for
/// `login_proxy::serve`.
pub struct Agy {
    pub cloud_code: Upstream,
    pub userinfo: Upstream,
    pub login: Arc<Login>,
}

impl Service for Agy {
    type Token = login::Token;
    const NAME: &'static str = "Antigravity";
    const BUSY: &'static str = r#"{"error":{"type":"vendetta_proxy","message":"Vendetta's Antigravity proxy has too many connections"}}"#;
    const LOG: &'static str = "agy";

    fn plan(&self, method: &str, target: &str, upgrade: bool) -> Plan<'_> {
        match route(method, target, upgrade) {
            Route::UserInfo => Plan::Forward {
                upstream: &self.userinfo,
                target: target.replacen(USERINFO_PATH, USERINFO_UPSTREAM_PATH, 1),
            },
            Route::CloudCode => Plan::Forward {
                upstream: &self.cloud_code,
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

    fn local(&self, _: &login::Token) -> String {
        String::new()
    }

    fn credentials(&self, token: &login::Token) -> Vec<(String, Vec<u8>)> {
        vec![(
            "Authorization".into(),
            format!("Bearer {}", token.access).into_bytes(),
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_git_proxy::http::Framing;

    #[test]
    fn only_agys_sign_in_models_and_quota_go_out() {
        for target in [
            "/v1internal:loadCodeAssist",
            "/v1internal:streamGenerateContent?alt=sse",
            "/v1internal:retrieveUserQuotaSummary",
        ] {
            assert!(
                matches!(route("POST", target, false), Route::CloudCode),
                "{target}"
            );
        }
        assert!(matches!(route("GET", "/userinfo", false), Route::UserInfo));
        for (method, target) in [
            ("POST", "/v1internal:setUserSettings"),
            ("POST", "/v1internal:recordClientEvent"),
            ("POST", "/v1internal:connectInstanceV2"),
            ("GET", "/v1internal:loadCodeAssist"),
            ("GET", "/v1internal/"),
            ("POST", "/v1/messages"),
            ("GET", "/userinfo/other"),
        ] {
            assert!(
                matches!(route(method, target, false), Route::Refused),
                "{target}"
            );
        }
        assert!(matches!(
            route("POST", "/v1internal:loadCodeAssist", true),
            Route::Refused
        ));
    }

    #[test]
    fn the_placeholder_gives_way_to_the_login() {
        let agy = Agy {
            cloud_code: Upstream::parse("http://127.0.0.1:1").unwrap(),
            userinfo: Upstream::parse("http://127.0.0.1:2").unwrap(),
            login: Arc::new(Login::new(
                login::Source::File("/nonexistent".into()),
                "agy".into(),
            )),
        };
        let token = login::Token {
            access: "ya29.real".into(),
            expires_ms: None,
        };
        let headers = vec![
            (
                "Authorization".to_owned(),
                b"Bearer vendetta-agy-placeholder".to_vec(),
            ),
            ("Content-Encoding".to_owned(), b"gzip".to_vec()),
        ];
        let out = crate::login_proxy::rewrite(
            &headers,
            Framing::Length(3),
            "daily-cloudcode-pa.googleapis.com",
            agy.credentials(&token),
        );
        let get = |name: &str| {
            out.iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| String::from_utf8_lossy(value).into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(get("authorization"), ["Bearer ya29.real"]);
        assert_eq!(get("content-encoding"), ["gzip"]);
        assert_eq!(get("host"), ["daily-cloudcode-pa.googleapis.com"]);
        let Plan::Forward { target, .. } = agy.plan("GET", "/userinfo?alt=json", false) else {
            panic!("userinfo is forwarded");
        };
        assert_eq!(target, "/oauth2/v2/userinfo?alt=json");
    }
}
