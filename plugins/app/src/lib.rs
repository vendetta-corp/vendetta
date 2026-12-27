//! The native apps' endpoint for Vendetta agents: the iOS app and the web
//! client, paired devices over a loopback WebSocket, push, and media, routed by
//! `vendetta-chat-router`. The plugin reaches the core only through its
//! control socket.

mod apns;
mod app;
mod app_devices;
mod app_media;
mod app_server;
mod app_upload;
mod app_web;
mod live_activity;
mod media_store;
mod narration;
mod origin;
mod page_marks;
#[cfg(test)]
mod router_tests;
mod voice;
mod web_push;

// The router and everything it shares with its transports.
pub use vendetta_chat_router::run::Runtime;
pub(crate) use vendetta_chat_router::*;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::sync::Arc;

/// This plugin's name, its `[plugins.app]` table, and its platform.
pub const PLUGIN: &str = "app";

/// The iPhone and web apps' endpoint: your agents and their chats, pages, and
/// calls on your devices.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Where the endpoint listens, a loopback address; Tailscale or a reverse
    /// proxy carries it to your devices.
    #[serde(default = "app_listen")]
    #[schemars(with = "String")]
    pub listen: std::net::SocketAddr,
    /// The private `wss://` URL your devices connect to, shown when pairing.
    pub public_url: String,
    /// Push notifications to the iPhone app through Apple; off unless set.
    pub apns: Option<apns::ApnsSettings>,
    /// Web Push to browsers that subscribe from their Settings.
    #[serde(default)]
    pub web_push: web_push::WebPushSettings,
    /// The `https://` address of the web app when it is served apart from this
    /// endpoint. Its page may use this endpoint, beside the endpoint's own page and
    /// its coordinator's; browsers' pages from anywhere else are refused. Links to
    /// chats, pages, and changes, and those that pair a browser, open there.
    #[serde(default)]
    #[schemars(with = "String", extend("x-shared" = true))]
    pub web_address: Option<String>,
    /// The built web client's folder, served on the same port. Without it, the
    /// default install location is served when it holds a built client.
    #[schemars(extend("default" = "~/.local/share/vendetta/web"))]
    pub web: Option<std::path::PathBuf>,
    /// How replies are read aloud in the app's voice.
    #[serde(default)]
    pub(crate) narration: NarrationSettings,
    /// What a running turn's progress shows; each device shows or hides it.
    #[serde(default)]
    #[schemars(
        with = "ProgressKeys",
        extend("default" = {
            "commentary": true,
            "reasoning": true,
            "separate_responses": true,
            "tool_calls": true
        })
    )]
    #[schemars(extend("x-shared" = true))]
    pub(crate) progress: vendetta_protocol::ProgressContent,
    /// When the worker stops idle managed agents bound to the app's chats.
    #[serde(default)]
    #[schemars(extend("x-shared" = true))]
    pub idle_timeout: IdleTimeoutSettings,
    /// Voice notes' longest, and the services that hold voice calls.
    #[serde(default)]
    #[schemars(extend("x-shared" = true))]
    pub voice: voice::VoiceSettings,
    /// How long a chat sits idle before it settles on its own, as `7d`, `72h`
    /// or `1d12h`; `off` settles only what the owner settles or what finishes.
    #[serde(default = "settle_after")]
    pub settle_after: String,
    /// The apps draw a chat the message log keeps from that log. Off, they draw every chat from the
    /// messages they are sent, as they do one no log is kept of.
    #[serde(default = "on")]
    pub chats_from_log: bool,
    /// Secret requests' approval cards show here; the apps' policy can turn
    /// them off too.
    #[serde(default = "on")]
    pub secret_approvals: bool,
    /// Read by the core's supervisor.
    #[serde(default, rename = "enabled")]
    #[schemars(skip)]
    _enabled: serde::de::IgnoredAny,
}

fn settle_after() -> String {
    "7d".into()
}

fn on() -> bool {
    true
}

/// `[plugins.app.progress]` as the app takes it: thinking, tool calls, and
/// separate responses are always on, whatever the table says.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct ProgressKeys {
    /// Show the agent's commentary between tool calls.
    commentary: bool,
    /// Show the agent's thinking; always on in the app.
    reasoning: bool,
    /// Show one line per tool call; always on in the app.
    tool_calls: bool,
    /// Show each response as its own message; always on in the app.
    separate_responses: bool,
}

impl Default for ProgressKeys {
    fn default() -> Self {
        Self {
            commentary: vendetta_protocol::ProgressContent::default().commentary,
            reasoning: true,
            tool_calls: true,
            separate_responses: true,
        }
    }
}

/// `[plugins.app.narration]`: how the app's replies are read aloud with the
/// speech service's voice.
#[derive(Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct NarrationSettings {
    /// A small model that first turns each reply into something made for
    /// listening; replies are read as they are when unset.
    pub rewrite: Option<crate::narration::RewriteSettings>,
}

/// What the app transport and its endpoint run with.
#[derive(Clone)]
pub struct AppSettings {
    pub listen: std::net::SocketAddr,
    pub public_url: String,
    pub apns: Option<apns::ApnsSettings>,
    pub web_push: web_push::WebPushSettings,
    pub web: Option<std::path::PathBuf>,
    pub web_address: Option<String>,
}

fn app_listen() -> std::net::SocketAddr {
    ([127, 0, 0, 1], 8743).into()
}

impl Settings {
    fn app(&self) -> AppSettings {
        AppSettings {
            listen: self.listen,
            public_url: self.public_url.clone(),
            apns: self.apns.clone(),
            web_push: self.web_push.clone(),
            web: self.web.clone(),
            web_address: self.web_address.clone(),
        }
    }

    /// Where links to this endpoint open.
    pub fn web_client(&self) -> Option<vendetta_protocol::WebClient> {
        self.app().web_client()
    }

    /// The endpoint devices pair with, which the worker may move.
    pub fn endpoint(&self) -> vendetta_protocol::services::Endpoint {
        vendetta_protocol::services::Endpoint {
            listen: self.listen.to_string(),
            public_url: self.public_url.clone(),
            web_address: self.web_address.clone(),
        }
    }
}

impl AppSettings {
    /// Where links to the endpoint open.
    pub fn web_client(&self) -> Option<vendetta_protocol::WebClient> {
        vendetta_protocol::WebClient::new(&self.public_url, self.web_address.as_deref())
    }
}

/// What the app's running-turn progress shows: each response as its own
/// message, with readable thinking and tool calls always, for each device to
/// show or hide.
fn progress(
    mut progress: vendetta_protocol::ProgressContent,
) -> vendetta_protocol::ProgressContent {
    progress.tool_calls = true;
    progress.separate_responses = true;
    progress.reasoning = true;
    // The apps draw code changes live, each device by its own setting.
    progress.edits = true;
    progress
}

pub fn validate(settings: &Settings, master: &vendetta_protocol::Master) -> Result<()> {
    vendetta_chat_router::plugin::validate_shared(
        PLUGIN,
        master,
        &settings.idle_timeout,
        &settings.voice.notes(),
    )?;
    settings.voice.validate()?;
    app::lifecycle::parse_settle_after(&settings.settle_after)?;
    if let Some(rewrite) = &settings.narration.rewrite {
        crate::narration::validate_rewrite(rewrite).context("plugins.app.narration.rewrite")?;
    }
    ensure!(
        settings.listen.ip().is_loopback(),
        "plugins.app.listen must be a loopback address; publish it privately with a proxy"
    );
    ensure!(
        settings.public_url.starts_with("wss://")
            && settings.public_url.len() <= 512
            && !settings.public_url.contains(char::is_whitespace),
        "plugins.app.public_url must be a wss:// URL"
    );
    if let Some(web_address) = &settings.web_address {
        origin::validate(web_address)?;
    }
    if let Some(apns) = &settings.apns {
        apns::validate(apns)?;
    }
    web_push::validate(&settings.web_push)
}

pub use app_devices::pairing as app_pairing;

/// The address devices are given, once `start` asked the worker where it moved it.
static PUBLIC_URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// What the app adds to its service: its endpoint, and `pair`.
pub fn apps(settings: &Settings) -> vendetta_chat_router::service::Apps {
    vendetta_chat_router::service::Apps {
        endpoint: settings.endpoint(),
        pair,
        chats: app_server::chats_call,
    }
}

/// `pair`: a new pairing code, as `vendetta app pair --json` makes, with the
/// loopback address a client on this host reaches and the one devices use.
fn pair(
    directory: &std::path::Path,
    endpoint: &vendetta_protocol::services::Endpoint,
) -> Result<serde_json::Value> {
    let code = app_pairing::begin(directory)?;
    Ok(serde_json::json!({
        "code": code,
        "url": format!("ws://{}/v1", endpoint.listen),
        "public_url": PUBLIC_URL.get().unwrap_or(&endpoint.public_url),
        "expires_ms": app_pairing::expires_ms(),
    }))
}

/// Starts the app's endpoint and its router.
pub fn start(
    mut settings: Settings,
    master: vendetta_protocol::Master,
    serving: &vendetta_chat_router::plugin::Serving,
) -> Result<Runtime> {
    validate(&settings, &master)?;
    let master = app_server::coordinator::fleet_master(master, app_server::coordinator::own_app());
    // Devices, links, and pages use the address the worker moved it to.
    if let Some((url, _)) = vendetta_chat_router::service::address_in_use(&serving.control, PLUGIN)
    {
        settings.public_url = url;
    }
    let _ = PUBLIC_URL.set(settings.public_url.clone());
    let app = settings.app();
    let options = Arc::new(app_server::Options {
        directory: serving.directory.clone(),
        control: serving.control.clone(),
        teams: true,
        voice_max_seconds: settings.voice.max_seconds,
        settle_after_ms: app::lifecycle::parse_settle_after(&settings.settle_after)?,
        voice_calls: settings.voice.calls(),
        rewrite: settings.narration.rewrite.clone(),
        has_master: master.on(),
        idle: app_server::IDLE,
        watch_worker: true,
        coordinator: app_server::coordinator::own_app(),
        chats_from_log: settings.chats_from_log,
    });
    // References that open nowhere else link to the web client there.
    let web = settings.web_client();
    Runtime::start(
        serving,
        vendetta_chat_router::run::Platform {
            name: PLUGIN,
            secret_approvals: settings.secret_approvals,
            progress: progress(settings.progress),
            connect: Box::new(move |stop| {
                Ok(Box::new(app::App::connect(&app, &options, stop)?) as Box<dyn Transport>)
            }),
        },
        master,
        settings.idle_timeout,
        settings.voice.notes(),
        web,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("app");
    }

    #[test]
    fn pair_answers_a_code_that_redeems_and_the_loopback_address() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let directory = dir.path().join("notifications");
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        let endpoint = vendetta_protocol::services::Endpoint {
            listen: "127.0.0.1:8790".into(),
            public_url: "wss://host.example/v1".into(),
            web_address: None,
        };
        let before = vendetta_protocol::now_ms_i64() as u64;
        let answer = pair(&directory, &endpoint).unwrap();
        assert_eq!(answer["url"], "ws://127.0.0.1:8790/v1");
        assert_eq!(answer["public_url"], "wss://host.example/v1");
        assert!(answer["expires_ms"].as_u64().unwrap() > before + 60_000);
        let code = answer["code"].as_str().unwrap();
        let store = app_devices::store_for(&directory);
        store.redeem(code, "Terminal on host").unwrap();
    }

    #[test]
    fn secret_approvals_are_on_by_default() {
        let table = "[plugins.app]\npublic_url = 'wss://example.invalid/v1'\n";
        let loaded = vendetta_chat_router::plugin::parse::<Settings>(table, PLUGIN).unwrap();
        assert!(loaded.settings.unwrap().secret_approvals);
    }

    /// A shared value the app's own rules refuse is left out, and the rest applies.
    #[test]
    fn a_shared_value_the_app_refuses_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'https://c.example'\n\
             [plugins.app]\npublic_url = 'wss://example.invalid/v1'\n",
        )
        .unwrap();
        let voice = |shared: &str| {
            let shared = format!("[plugins.app.voice]\nmax_minutes = 5\n{shared}\n");
            std::fs::write(dir.path().join("shared.toml"), shared).unwrap();
            let loaded = vendetta_chat_router::plugin::load(Some(config.clone()), PLUGIN, validate);
            let voice = loaded.unwrap().settings.unwrap().voice;
            assert_eq!(voice.max_minutes, 5);
            voice.calls().map(|calls| (calls.provider, calls.brain))
        };
        assert_eq!(voice("provider = 'Not A Service'\nbrain = 'b'"), None);
        assert_eq!(voice("provider = 'p'"), None);
        assert_eq!(
            voice("provider = 'p'\nbrain = 'b'"),
            Some(("p".into(), "b".into()))
        );
    }

    #[test]
    fn the_app_always_gets_marked_thinking_and_tool_calls() {
        let hidden = vendetta_protocol::ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        };
        let progress = progress(hidden);
        assert!(progress.reasoning && progress.separate_responses && progress.commentary);
        assert!(progress.tool_calls);
    }

    #[test]
    fn the_listening_rewrite_is_messagings_own_and_checked() {
        let master = vendetta_protocol::Master::default();
        let parse = |text: &str| -> Result<Settings> {
            let settings: Settings =
                toml::from_str(&format!("public_url = 'wss://example.invalid/v1'\n{text}"))?;
            validate(&settings, &master)?;
            Ok(settings)
        };
        let settings =
            parse("[narration.rewrite]\nprovider = 'claude'\nmodel = 'haiku'\neffort = 'low'\n")
                .unwrap();
        assert!(settings.narration.rewrite.is_some());
        assert!(parse("[narration.rewrite]\ncommand = ['/bin/rewrite']\n").is_ok());
        for bad in [
            "[narration.rewrite]\nprovider = 'Not An Id'\n",
            "[narration.rewrite]\nprovider = 'claude'\ncommand = ['x']\n",
            "[narration.rewrite]\nprovider = 'claude'\neffort = 'max'\n",
            "[narration.rewrite]\nprovider = 'claude'\ntimeout_seconds = 1\n",
            "[narration]\nvoice = 'abc'\n",
            "[speech]\nvoice = 'cove'\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
