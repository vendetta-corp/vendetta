//! Discord for Vendetta agents: a private category of conversation channels
//! per project and a control channel, routed by `vendetta-chat-router`. The
//! plugin reaches the core only through its control socket.

mod discord;
mod discord_components;
mod presentation;
#[cfg(test)]
mod router_tests;

// The router and everything it shares with its transports.
pub use vendetta_chat_router::run::Runtime;
pub(crate) use vendetta_chat_router::*;

use anyhow::{Result, ensure};
use serde::Deserialize;
use std::sync::Arc;
use vendetta_credentials::TokenSource;

/// This plugin's name, its `[plugins.discord]` table, and its platform.
pub const PLUGIN: &str = "discord";

/// A Discord channel for each conversation, with status cards, through your own bot.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Your Discord user ID, a quoted decimal string: only your messages reach
    /// agents.
    pub owner_id: String,
    /// The ID of the Discord server (guild) the bot works in, a quoted decimal
    /// string.
    pub guild_id: String,
    /// The ID of a private category, open only to you and the bot, whose
    /// permissions each project's category copies, a quoted decimal string.
    pub category_id: String,
    /// The ID of the control text channel in that category, a quoted decimal
    /// string.
    pub channel_id: String,
    /// The bot's token: from an environment variable, a command, or the password
    /// manager.
    pub token: TokenSource,
    /// What agents' progress messages show.
    #[serde(default)]
    #[schemars(extend("x-shared" = true))]
    pub progress: vendetta_protocol::ProgressContent,
    /// Accepted and checked, but Discord-bound agents never stop idle: only
    /// Telegram- and app-bound ones do.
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

/// What the Discord adapter connects with.
#[derive(Clone)]
pub struct DiscordSettings {
    pub owner_id: String,
    pub guild_id: String,
    pub category_id: String,
    pub channel_id: String,
    pub token: TokenSource,
}

impl Settings {
    fn discord(&self) -> DiscordSettings {
        DiscordSettings {
            owner_id: self.owner_id.clone(),
            guild_id: self.guild_id.clone(),
            category_id: self.category_id.clone(),
            channel_id: self.channel_id.clone(),
            token: self.token.clone(),
        }
    }
}

pub fn validate(settings: &Settings, master: &vendetta_protocol::Master) -> Result<()> {
    vendetta_chat_router::plugin::validate_shared(
        PLUGIN,
        master,
        &settings.idle_timeout,
        &settings.voice,
    )?;
    for (field, value) in [
        ("owner_id", &settings.owner_id),
        ("guild_id", &settings.guild_id),
        ("category_id", &settings.category_id),
        ("channel_id", &settings.channel_id),
    ] {
        ensure!(
            value
                .parse::<u64>()
                .is_ok_and(|id| id > 0 && id.to_string() == *value),
            "plugins.discord.{field} must be a canonical positive Discord ID string"
        );
    }
    ensure!(
        settings.category_id != settings.channel_id,
        "plugins.discord.category_id and channel_id must be distinct"
    );
    settings.token.validate()
}

/// Starts the router for Discord.
pub fn start(
    settings: Settings,
    master: vendetta_protocol::Master,
    serving: &vendetta_chat_router::plugin::Serving,
) -> Result<Runtime> {
    validate(&settings, &master)?;
    let connect = settings.discord();
    // References that open nowhere else link to the web app.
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
                Ok(Box::new(discord::Discord::connect(&connect, stop)?) as Box<dyn Transport>)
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

    fn discord_settings() -> (Settings, vendetta_protocol::Master) {
        (
            Settings {
                owner_id: "123456789012345678".into(),
                guild_id: "234567890123456789".into(),
                category_id: "456789012345678901".into(),
                channel_id: "345678901234567890".into(),
                token: TokenSource::Env {
                    env: "VENDETTA_DISCORD_TEST_TOKEN".into(),
                },
                progress: Default::default(),
                idle_timeout: Default::default(),
                voice: Default::default(),
                secret_approvals: true,
                _enabled: Default::default(),
            },
            vendetta_protocol::Master::default(),
        )
    }

    #[test]
    fn discord_configuration_requires_exact_scope_and_valid_token_source() {
        let (mut settings, mut master) = discord_settings();
        validate(&settings, &master).unwrap();
        for id in ["0", "-1", "01", "../123", "18446744073709551616"] {
            settings.channel_id = id.into();
            assert!(validate(&settings, &master).is_err(), "{id}");
        }
        (settings, master) = discord_settings();
        settings.category_id = "0".into();
        assert!(validate(&settings, &master).is_err());
        (settings, master) = discord_settings();
        settings.category_id = settings.channel_id.clone();
        assert!(validate(&settings, &master).is_err());
        (settings, master) = discord_settings();
        settings.token = TokenSource::Env {
            env: "INVALID-NAME".into(),
        };
        assert!(validate(&settings, &master).is_err());
        settings.token = TokenSource::Command {
            command: vec![
                "pass-cli".into(),
                "item".into(),
                "view".into(),
                "pass://share/item/password".into(),
            ],
        };
        validate(&settings, &master).unwrap();
        settings.token = TokenSource::Command {
            command: Vec::new(),
        };
        assert!(validate(&settings, &master).is_err());
    }
}
