//! The login bridge a worker serves its agents for the Codex and Antigravity
//! logins it takes from elsewhere (`src/worker/login_bridge.rs`): its port and
//! keys, and the variables and arguments that send each CLI to it.

use serde::{Deserialize, Serialize};

/// The port and the keys, kept so agents started before a restart keep them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bridge {
    pub port: u16,
    pub codex_key: String,
    pub agy_key: String,
}

impl Bridge {
    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

/// Where Codex's base URLs point under the bridge's origin, as the Claude
/// proxy's Codex side serves them (`plugins/claude-proxy/src/codex`).
const CODEX_AUTHAPI_PATH: &str = "/authapi";
const CODEX_OPENAI_PATH: &str = "/backend-api/codex";
const CODEX_CHATGPT_PATH: &str = "/backend-api/";

/// The variables that give Codex the login behind `bridge`: its key as a
/// personal access token, which only the bridge takes, and where Codex
/// checks it. Neither is a credential of the owner's.
pub fn codex_login_environment(bridge: &Bridge) -> Vec<String> {
    vec![
        format!("CODEX_ACCESS_TOKEN={}", bridge.codex_key),
        format!(
            "CODEX_AUTHAPI_BASE_URL={}{}",
            bridge.origin(),
            CODEX_AUTHAPI_PATH
        ),
    ]
}

/// Codex's base URLs on `bridge`, which it reads only from its config:
/// `-c` overrides at launch, never kept in its own config.
pub fn codex_login_arguments(bridge: &Bridge) -> Vec<String> {
    let origin = bridge.origin();
    vec![
        "-c".into(),
        format!("openai_base_url=\"{origin}{}\"", CODEX_OPENAI_PATH),
        "-c".into(),
        format!("chatgpt_base_url=\"{origin}{}\"", CODEX_CHATGPT_PATH),
    ]
}

/// Where agy's user info goes under the bridge's origin, as the Claude
/// proxy's Antigravity side serves it (`plugins/claude-proxy/src/agy`).
const AGY_USERINFO_PATH: &str = "/userinfo";

/// The variables that send agy to the login behind `bridge`: Cloud Code and
/// its user info there, and its login read from its token file, which holds
/// the bridge's key (`login_bridge::place_agy`), not the keyring.
pub fn agy_login_environment(bridge: &Bridge) -> Vec<String> {
    let origin = bridge.origin();
    vec![
        format!("CLOUD_CODE_URL={origin}"),
        format!("USER_INFO_OVERRIDE_URL={origin}{AGY_USERINFO_PATH}"),
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1".into(),
    ]
}
