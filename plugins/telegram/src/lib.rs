//! Telegram for Vendetta agents: a private chat with a topic per
//! conversation, routed by `vendetta-chat-router`. The plugin reaches the
//! core only through its control socket.

#[cfg(test)]
mod lifecycle_smoke;
#[cfg(test)]
mod router_tests;
mod telegram;

// The router and everything it shares with its transports.
pub use vendetta_chat_router::run::Runtime;
#[cfg(test)]
use vendetta_chat_router::testing::{diagnostic, oversized_voice};
pub(crate) use vendetta_chat_router::*;

use anyhow::{Result, ensure};
use serde::Deserialize;
use std::sync::Arc;
use vendetta_credentials::TokenSource;

/// This plugin's name, its `[plugins.telegram]` table, and its platform.
pub const PLUGIN: &str = "telegram";

/// A Telegram topic for each conversation, through your own bot.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Your Telegram user ID: only your messages reach agents.
    pub owner_id: i64,
    /// The bot's token: from an environment variable, a command, or the password
    /// manager.
    pub token: TokenSource,
    /// What agents' progress messages show.
    #[serde(default)]
    #[schemars(extend("x-shared" = true))]
    pub progress: vendetta_protocol::ProgressContent,
    /// Stopping managed agents bound to Telegram after they sit idle.
    #[serde(default)]
    #[schemars(extend("x-shared" = true))]
    pub idle_timeout: IdleTimeoutSettings,
    /// Your voice notes.
    #[serde(default)]
    #[schemars(extend("x-shared" = true))]
    pub voice: VoiceSettings,
    /// Secret requests' approval cards show here; the apps' policy can turn
    /// them off too.
    #[serde(default = "on")]
    pub secret_approvals: bool,
    /// Read by the core's supervisor.
    #[serde(default, rename = "enabled")]
    #[schemars(skip)]
    _enabled: serde::de::IgnoredAny,
}

fn on() -> bool {
    true
}

/// What the Telegram adapter connects with.
#[derive(Clone)]
pub struct TelegramSettings {
    pub owner_id: i64,
    pub token: TokenSource,
}

pub fn validate(settings: &Settings, master: &vendetta_protocol::Master) -> Result<()> {
    vendetta_chat_router::plugin::validate_shared(
        PLUGIN,
        master,
        &settings.idle_timeout,
        &settings.voice,
    )?;
    ensure!(
        settings.owner_id > 0,
        "plugins.telegram.owner_id must be positive"
    );
    settings.token.validate()
}

/// Starts the router for Telegram.
pub fn start(
    settings: Settings,
    master: vendetta_protocol::Master,
    serving: &vendetta_chat_router::plugin::Serving,
) -> Result<Runtime> {
    validate(&settings, &master)?;
    let connect = TelegramSettings {
        owner_id: settings.owner_id,
        token: settings.token.clone(),
    };
    // References that open nowhere else link to the web client the worker serves.
    let web = vendetta_chat_router::service::web_client(&serving.control, PLUGIN);
    Runtime::start(
        serving,
        vendetta_chat_router::run::Platform {
            name: PLUGIN,
            secret_approvals: settings.secret_approvals,
            // Live edits are the app's alone.
            progress: vendetta_protocol::ProgressContent {
                edits: false,
                ..settings.progress
            },
            connect: Box::new(move |stop: Arc<_>| {
                Ok(Box::new(telegram::Telegram::connect(&connect, stop)?) as Box<dyn Transport>)
            }),
        },
        master,
        settings.idle_timeout,
        settings.voice,
        web,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vendetta_chat_router::plugin::parse;

    /// The plugin as its binary runs it, for tests/chat_saved.py, which gives the API's address.
    #[test]
    #[ignore = "run by tests/chat_saved.py under its own worker"]
    fn runs_as_the_plugin() {
        assert!(std::env::var("VENDETTA_CHAT_SAVED_API").is_ok());
        vendetta_chat_router::plugin::run(PLUGIN, None, validate, |_| None, start).unwrap();
    }

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(PLUGIN);
    }

    const TABLE: &str = "[plugins.telegram]\nowner_id = 42\ntoken = { env = \"TEST_TOKEN\" }\n";

    #[test]
    fn plugin_and_master_tables_load_while_core_tables_are_ignored() {
        let loaded = parse::<Settings>(
            r#"
view = "agents"
[notifications]
include_title = true
[master.start]
harness = "claude"
[[master.sessions.profiles]]
name = "reader"
provider = "omp"
[plugins.telegram]
command = ["vendetta-telegram"]
enabled = true
source = "shipped"
commit = "0123456789abcdef0123456789abcdef01234567"
lease = "chat"
owner_id = 42
token = { env = "TEST_TOKEN" }
[plugins.hud-kitty]
command = ["hud-kitty"]
[plugins.personal-hub]
vault = "/tmp/vault"
[harnesses]
default = "omp"
"#,
            PLUGIN,
        )
        .unwrap();
        assert!(loaded.master.on());
        assert_eq!(loaded.master.sessions.profiles.len(), 1);
        assert_eq!(loaded.settings.unwrap().owner_id, 42);
    }

    #[test]
    fn voice_limit_defaults_to_fifteen_minutes_within_bounds() {
        let load = |extra: &str| -> Result<Settings> {
            let loaded = parse::<Settings>(&format!("{TABLE}{extra}"), PLUGIN)?;
            let settings = loaded.settings.unwrap();
            validate(&settings, &loaded.master)?;
            Ok(settings)
        };
        assert_eq!(load("").unwrap().voice.max_seconds, 900);
        let voice = |seconds: u32| {
            load(&format!(
                "[plugins.telegram.voice]\nmax_seconds = {seconds}\n"
            ))
        };
        assert_eq!(voice(60).unwrap().voice.max_seconds, 60);
        assert_eq!(voice(1800).unwrap().voice.max_seconds, 1800);
        for seconds in [0, 59, 1801] {
            assert!(voice(seconds).is_err(), "{seconds}");
        }
        assert!(load("[plugins.telegram.voice]\nseconds = 900\n").is_err());
    }

    #[test]
    fn secret_approvals_are_on_unless_the_table_turns_them_off() {
        let load = |extra: &str| {
            parse::<Settings>(&format!("{TABLE}{extra}"), PLUGIN)
                .unwrap()
                .settings
                .unwrap()
                .secret_approvals
        };
        assert!(load(""));
        assert!(!load("secret_approvals = false\n"));
    }

    #[test]
    fn plugin_table_rejects_unknown_keys() {
        let raw = format!("{TABLE}telegramm = {{}}\n");
        assert!(parse::<Settings>(&raw, PLUGIN).is_err(), "{raw}");
        assert!(parse::<Settings>("", PLUGIN).unwrap().settings.is_none());
    }

    /// The config's own line, though it is read as one text with the
    /// coordinator's shared settings.
    #[test]
    fn a_wrong_setting_is_named_by_its_file_and_line() {
        let dir = std::env::temp_dir().join(format!("vendetta-telegram-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let joined = format!("[coordinator]\nurl = 'https://c'\n{TABLE}");
        let read = |own: &str, shared: &str| {
            std::fs::write(&path, own).unwrap();
            std::fs::write(vendetta_protocol::config::shared_path(&path), shared).unwrap();
            let path = Some(path.clone());
            let error = vendetta_chat_router::plugin::load(path, PLUGIN, validate).err();
            format!("{:#}", error.unwrap())
        };
        let own = read(&format!("{joined}voice = 5\n"), "icons = 'text'\n");
        assert!(
            own.contains("config.toml: line 6, plugins.telegram.voice: "),
            "{own}"
        );
        // A line that is no TOML is not quoted.
        let broken = read("[plugins.telegram]\ntoken = \"hunter2\n", "");
        assert!(
            broken.contains("config.toml: line 2") && !broken.contains("hunter2"),
            "{broken}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn idle_timeout_settings_validate_partial_defaults_and_reject_invalid_values() {
        let table = |idle: serde_json::Value| json!({"owner_id": 1, "token": {"env": "TEST_TOKEN"}, "idle_timeout": idle});
        let settings: Settings = serde_json::from_value(table(json!({"enabled":false}))).unwrap();
        assert!(!settings.idle_timeout.enabled);
        assert_eq!(settings.idle_timeout.timeout_secs, 21600);
        for value in [
            json!({"timeout_secs":0}),
            json!({"timeout_secs":-1}),
            json!({"timeout_secs":1.5}),
            json!({"timeout_secs":u64::MAX}),
            json!({"unknown":true}),
        ] {
            let decoded = serde_json::from_value::<Settings>(table(value));
            assert!(decoded.is_err() || validate(&decoded.unwrap(), &Default::default()).is_err());
        }
        let settings: Settings =
            serde_json::from_value(json!({"owner_id": 1, "token": {"env": "TEST_TOKEN"}})).unwrap();
        assert!(settings.idle_timeout.enabled);
        assert_eq!(settings.idle_timeout.timeout_secs, 21600);
    }
}
