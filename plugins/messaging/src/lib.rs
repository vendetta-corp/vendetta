//! Telegram and Discord messaging for Vendetta agents. The plugin reaches the
//! core only through its control socket.

mod apns;
mod app;
mod app_devices;
mod app_media;
mod app_server;
mod app_upload;
mod app_web;
pub mod config;
mod discord;
mod discord_components;
#[cfg(test)]
mod lifecycle_smoke;
mod live_activity;
mod media_store;
mod narration;
mod page_marks;
mod presentation;
#[cfg(test)]
mod router_tests;
mod telegram;
mod web_push;

// The router and everything it shares with its transports.
pub use vendetta_chat_router::run::Runtime;
#[cfg(test)]
use vendetta_chat_router::testing::{diagnostic, oversized_voice};
pub(crate) use vendetta_chat_router::*;
pub use vendetta_chat_router::{IdleTimeoutSettings, VoiceSettings};

use vendetta_credentials::TokenSource;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

const QUESTION_REPLY_PREFIX: &str = "Vendetta question reply:\n";
const QUESTION_PREFIX: &str = "Vendetta question:\n";

/// The plugin-owned `[plugins.messaging]` table. `command` and `enabled` are
/// recognized by the core's supervisor.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub telegram: Option<TelegramSettings>,
    pub discord: Option<DiscordSettings>,
    pub app: Option<AppSettings>,
    pub(crate) progress: vendetta_protocol::ProgressContent,
    pub(crate) narration: NarrationSettings,
    pub idle_timeout: IdleTimeoutSettings,
    pub voice: VoiceSettings,
    command: serde::de::IgnoredAny,
    enabled: serde::de::IgnoredAny,
}

/// `[plugins.messaging.narration]`: how the app's replies are read aloud with
/// the speech service's voice.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct NarrationSettings {
    /// A small model that first turns each reply into something made for listening.
    pub rewrite: Option<crate::narration::RewriteSettings>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramSettings {
    pub owner_id: i64,
    pub token: TokenSource,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscordSettings {
    pub owner_id: String,
    pub guild_id: String,
    pub category_id: String,
    pub channel_id: String,
    pub token: TokenSource,
}

/// `[plugins.messaging.app]`: the native app endpoint on a loopback address.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSettings {
    #[serde(default = "app_listen")]
    pub listen: std::net::SocketAddr,
    /// The private `wss://` URL devices use, shown when pairing.
    pub public_url: String,
    pub apns: Option<apns::ApnsSettings>,
    /// Web Push for browsers that subscribe; on by default.
    #[serde(default)]
    pub web_push: web_push::WebPushSettings,
    /// The built web client's folder, served on the same port. Without it, the
    /// default install location is served when it holds a built client.
    pub web: Option<std::path::PathBuf>,
}

fn app_listen() -> std::net::SocketAddr {
    ([127, 0, 0, 1], 8743).into()
}

impl Settings {
    pub(crate) fn enabled(&self) -> bool {
        self.telegram.is_some() || self.discord.is_some() || self.app.is_some()
    }
}

pub fn validate(settings: &Settings, master: &vendetta_protocol::Master) -> Result<()> {
    master.validate()?;
    settings.idle_timeout.validate()?;
    settings.voice.validate()?;
    if let Some(rewrite) = &settings.narration.rewrite {
        crate::narration::validate_rewrite(rewrite)
            .context("plugins.messaging.narration.rewrite")?;
    }
    if let Some(telegram) = &settings.telegram {
        ensure!(
            telegram.owner_id > 0,
            "plugins.messaging.telegram.owner_id must be positive"
        );
        telegram.token.validate()?;
    }
    if let Some(discord) = &settings.discord {
        for (field, value) in [
            ("owner_id", &discord.owner_id),
            ("guild_id", &discord.guild_id),
            ("category_id", &discord.category_id),
            ("channel_id", &discord.channel_id),
        ] {
            ensure!(
                value
                    .parse::<u64>()
                    .is_ok_and(|id| id > 0 && id.to_string() == *value),
                "plugins.messaging.discord.{field} must be a canonical positive Discord ID string"
            );
        }
        ensure!(
            discord.category_id != discord.channel_id,
            "plugins.messaging.discord.category_id and channel_id must be distinct"
        );
        discord.token.validate()?;
    }
    if let Some(app) = &settings.app {
        ensure!(
            app.listen.ip().is_loopback(),
            "plugins.messaging.app.listen must be a loopback address; publish it privately with a proxy"
        );
        ensure!(
            app.public_url.starts_with("wss://")
                && app.public_url.len() <= 512
                && !app.public_url.contains(char::is_whitespace),
            "plugins.messaging.app.public_url must be a wss:// URL"
        );
        if let Some(apns) = &app.apns {
            apns::validate(apns)?;
        }
        web_push::validate(&app.web_push)?;
    }
    Ok(())
}

pub use app_devices::pairing as app_pairing;

enum Platform {
    Telegram(TelegramSettings),
    Discord(DiscordSettings),
    App(AppSettings, Arc<app_server::Options>),
}

impl Platform {
    fn name(&self) -> &'static str {
        match self {
            Self::Telegram(_) => "telegram",
            Self::Discord(_) => "discord",
            Self::App(..) => "app",
        }
    }

    /// What this platform's running-turn progress shows. The app shows each
    /// response as its own message and always gets readable thinking and tool
    /// calls, for each device to show or hide; the others follow the settings.
    fn progress(
        &self,
        mut progress: vendetta_protocol::ProgressContent,
    ) -> vendetta_protocol::ProgressContent {
        if let Self::App(..) = self {
            progress.tool_calls = true;
            progress.separate_responses = true;
            progress.reasoning = true;
        }
        progress
    }

    fn connect(&self, stop: Arc<AtomicBool>) -> Result<Box<dyn Transport>> {
        match self {
            Self::Telegram(config) => Ok(Box::new(telegram::Telegram::connect(config, stop)?)),
            Self::Discord(config) => Ok(Box::new(discord::Discord::connect(config, stop)?)),
            Self::App(config, options) => Ok(Box::new(app::App::connect(config, options, stop)?)),
        }
    }
}

/// Everything one running plugin needs besides its own settings table.
pub struct Options {
    pub settings: Settings,
    pub master: vendetta_protocol::Master,
    /// The notification state directory holding router checkpoints.
    pub directory: PathBuf,
    /// The core's control socket.
    pub control: PathBuf,
}

/// Starts a router for each configured platform; `None` when none is.
pub fn start(options: Options) -> Result<Option<Runtime>> {
    let Options {
        settings,
        master,
        directory,
        control,
    } = options;
    validate(&settings, &master)?;
    if !settings.enabled() {
        return Ok(None);
    }
    // References that open nowhere else link to the web client there.
    let public_url = settings.app.as_ref().map(|app| app.public_url.clone());
    let platforms = settings
        .telegram
        .map(Platform::Telegram)
        .into_iter()
        .chain(settings.discord.map(Platform::Discord))
        .chain(settings.app.map(|config| {
            Platform::App(
                config,
                Arc::new(app_server::Options {
                    directory: directory.clone(),
                    control: control.clone(),
                    teams: true,
                    voice_max_seconds: settings.voice.max_seconds,
                    rewrite: settings.narration.rewrite.clone(),
                    master_project: master.project.clone(),
                    kept_project: master.kept.clone(),
                    idle: app_server::IDLE,
                }),
            )
        }))
        .map(|platform| vendetta_chat_router::run::Platform {
            name: platform.name(),
            progress: platform.progress(settings.progress),
            connect: Box::new(move |stop| platform.connect(stop)),
        })
        .collect();
    let runtime = Runtime::start(
        platforms,
        vendetta_chat_router::run::Shared {
            plugin: "messaging",
            master,
            directory,
            control,
            idle_timeout: settings.idle_timeout,
            voice: settings.voice,
            public_url,
        },
    )?;
    Ok(Some(runtime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_tails_start_at_boundaries_behind_a_marker_and_keep_quotes() {
        assert_eq!(utf16_tail("short text", 4000), "short text");
        let words = "alpha beta gamma delta epsilon";
        let tail = utf16_tail(words, 20);
        assert!(tail.starts_with("…\n"), "{tail}");
        assert!(tail.encode_utf16().count() <= 20);
        let body = tail.trim_start_matches("…\n");
        assert!(
            words.ends_with(body) && words.contains(&format!(" {body}")),
            "{tail}"
        );

        let lines = format!("{}\nsecond line\nthird line", "x".repeat(50));
        let tail = utf16_tail(&lines, 30);
        assert_eq!(tail, "…\nsecond line\nthird line");

        let quoted = format!("{}\n> reasoning words that keep going on", "x".repeat(50));
        let tail = utf16_tail(&quoted, 30);
        assert!(tail.starts_with("…\n> "), "{tail}");
        assert!(tail.encode_utf16().count() <= 30);

        let emoji = "😀".repeat(3000);
        let tail = utf16_tail(&emoji, 4000);
        assert!(tail.encode_utf16().count() <= 4000);
        assert!(tail.trim_start_matches("…\n").chars().all(|ch| ch == '😀'));

        // Multi-byte text across the line and word search windows.
        let dashes = "—".repeat(3000);
        let tail = utf16_tail(&dashes, 2000);
        assert!(tail.encode_utf16().count() <= 2000);
        assert!(tail.trim_start_matches("…\n").chars().all(|ch| ch == '—'));
    }

    #[test]
    fn the_app_always_gets_marked_thinking_and_tool_calls_and_the_others_follow_the_settings() {
        let hidden = vendetta_protocol::ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        };
        let app = || {
            Platform::App(
                AppSettings {
                    listen: app_listen(),
                    public_url: "wss://example.invalid/app".into(),
                    apns: None,
                    web_push: Default::default(),
                    web: None,
                },
                Arc::new(app_server::Options {
                    directory: PathBuf::new(),
                    control: PathBuf::new(),
                    teams: false,
                    voice_max_seconds: VoiceSettings::default().max_seconds,
                    rewrite: None,
                    master_project: String::new(),
                    kept_project: String::new(),
                    idle: app_server::IDLE,
                }),
            )
        };
        let progress = app().progress(hidden);
        assert!(progress.reasoning && progress.separate_responses && progress.commentary);
        assert!(progress.tool_calls);
        let (discord, _) = discord_settings();
        for platform in [
            Platform::Discord(discord.discord.unwrap()),
            Platform::Telegram(TelegramSettings {
                owner_id: 1,
                token: TokenSource::Env {
                    env: "VENDETTA_TELEGRAM_TEST_TOKEN".into(),
                },
            }),
        ] {
            for reasoning in [false, true] {
                let progress = platform.progress(vendetta_protocol::ProgressContent {
                    reasoning,
                    ..hidden
                });
                assert_eq!(progress.reasoning, reasoning);
                assert!(!progress.separate_responses && !progress.tool_calls);
            }
        }
    }

    #[test]
    fn progress_tails_keep_a_cut_thinking_response_marked() {
        let text = format!(
            "\u{2029}Before\n\n\u{2029}\u{FDD0}{}\u{2029}\n\n\u{2029}After",
            "think ".repeat(1000)
        );
        let tail = utf16_tail(&text, 2000);
        assert!(tail.encode_utf16().count() <= 2000, "{tail}");
        assert!(tail.starts_with("\u{2029}\u{FDD0}…\nthink"), "{tail:?}");
        let split = app_wire::responses(&tail);
        assert_eq!(split.thinking, [0]);
        assert_eq!(split.responses[1], "After");
        // Cut right at the marker.
        let text = format!("{}\n\u{FDD0}Thinking\u{2029}", "x".repeat(50));
        let tail = utf16_tail(&text, 20);
        assert_eq!(tail, "\u{2029}\u{FDD0}…\nThinking\u{2029}");
        // Past the thinking response, the cut is ordinary.
        let text = format!(
            "\u{2029}\u{FDD0}Old\u{2029}\n\n\u{2029}{}",
            "word ".repeat(100)
        );
        assert!(utf16_tail(&text, 50).starts_with("…\nword"));
    }

    fn discord_settings() -> (Settings, vendetta_protocol::Master) {
        (
            Settings {
                discord: Some(DiscordSettings {
                    owner_id: "123456789012345678".into(),
                    guild_id: "234567890123456789".into(),
                    category_id: "456789012345678901".into(),
                    channel_id: "345678901234567890".into(),
                    token: TokenSource::Env {
                        env: "VENDETTA_DISCORD_TEST_TOKEN".into(),
                    },
                }),
                ..Settings::default()
            },
            vendetta_protocol::Master::default(),
        )
    }

    #[test]
    fn the_listening_rewrite_is_messagings_own_and_checked() {
        let master = vendetta_protocol::Master::default();
        let parse = |text: &str| -> Result<Settings> {
            let settings: Settings = toml::from_str(text)?;
            validate(&settings, &master)?;
            Ok(settings)
        };
        let settings =
            parse("[narration.rewrite]\nprovider = 'claude'\nmodel = 'haiku'\neffort = 'low'\n")
                .unwrap();
        assert!(settings.narration.rewrite.is_some());
        assert!(parse("[narration.rewrite]\ncommand = ['/bin/rewrite']\n").is_ok());
        for bad in [
            "[narration.rewrite]\nprovider = 'gemini'\n",
            "[narration.rewrite]\nprovider = 'claude'\ncommand = ['x']\n",
            "[narration.rewrite]\nprovider = 'claude'\neffort = 'max'\n",
            "[narration.rewrite]\nprovider = 'claude'\ntimeout_seconds = 1\n",
            "[narration]\nvoice = 'abc'\n",
            "[speech]\nvoice = 'cove'\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn discord_configuration_requires_exact_scope_and_valid_token_source() {
        let (mut settings, mut master) = discord_settings();
        validate(&settings, &master).unwrap();
        for id in ["0", "-1", "01", "../123", "18446744073709551616"] {
            settings.discord.as_mut().unwrap().channel_id = id.into();
            assert!(validate(&settings, &master).is_err(), "{id}");
        }
        (settings, master) = discord_settings();
        settings.discord.as_mut().unwrap().category_id = "0".into();
        assert!(validate(&settings, &master).is_err());
        (settings, master) = discord_settings();
        settings.discord.as_mut().unwrap().category_id =
            settings.discord.as_ref().unwrap().channel_id.clone();
        assert!(validate(&settings, &master).is_err());
        (settings, master) = discord_settings();
        settings.discord.as_mut().unwrap().token = TokenSource::Env {
            env: "INVALID-NAME".into(),
        };
        assert!(validate(&settings, &master).is_err());
        settings.discord.as_mut().unwrap().token = TokenSource::Command {
            command: vec![
                "pass-cli".into(),
                "item".into(),
                "view".into(),
                "pass://share/item/password".into(),
            ],
        };
        validate(&settings, &master).unwrap();
        settings.discord.as_mut().unwrap().token = TokenSource::Command {
            command: Vec::new(),
        };
        assert!(validate(&settings, &master).is_err());
    }
}
