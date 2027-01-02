//! Plugin capability manifests (`Manifest`) and the registry of shipped plugins (`SHIPPED`).

/// The plugins that ship with Vendetta, found beside the core executable
/// without a configured command.
pub const APP: &str = "app";
/// Transcription and narration, served to plugins as the `speech` service.
pub const SPEECH: &str = "speech";

/// Where a plugin runs in a fleet (issue #1620): once for everyone, on every
/// computer shown as one, or only where it is used.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Runs {
    /// One computer runs it for the whole fleet; calls and pages go there.
    Once,
    /// Every computer runs it, and the apps show them as one.
    Every,
    /// Only where it is used; offers nothing to another computer.
    #[default]
    Local,
}

impl Runs {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Every => "every",
            Self::Local => "local",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Every => "every computer",
            Self::Local => "local",
        }
    }
}

/// What the core must know of a plugin before it runs it: Vendetta's for the
/// plugins it ships, the plugin's table's for any other (docs/plugins.md).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    /// Where it runs in a fleet: once for everyone, on every computer, or only
    /// where it is used.
    pub runs: Runs,
    /// Human-readable name for status/away messages (e.g. "Voice" for `speech`).
    pub label: Option<&'static str>,
    /// It works on the host's terminals or desktop, or serves the admin
    /// alone: a person's Vendetta never runs it.
    pub host_only: bool,
    /// It delivers alerts (`deliver_notifications`): `vendetta notify test`
    /// fails while it is enabled and not running.
    pub delivers_alerts: bool,
    /// It exposes the app endpoint and instances beyond this host
    /// (`expose_targets`, `expose_report`).
    pub exposes: bool,
    /// It lends the admin's Claude login to sandboxes (`proxy_targets`,
    /// `proxy_report`).
    pub proxies: bool,
    /// It shares the admin's skills and MCP gateway with sandboxes and people
    /// (`tools_targets`, `tools_report`, `share_items_report`).
    pub shares_tools: bool,
    /// It lends the admin's git login to sandboxes (`git_targets`, `git_report`).
    pub proxies_git: bool,
    /// It draws conversations' pictures (`picture_targets`, `picture_report`):
    /// while none enabled does, the worker hands out none.
    pub draws_pictures: bool,
    /// It serves the apps: a person's Vendetta sets its table's `listen` and
    /// `public_url`, and its command with `pair [--json]` prints a one-time
    /// pairing code, worker or not.
    pub serves_apps: bool,
    /// It shows the owner secrets' approval cards and decides them for a
    /// paired device (`secret_requests`, `secret_decide`, and the rest the
    /// owner may call): Vendetta's messaging plugins alone; no table grants it.
    pub approves_secrets: bool,
    /// It reads its `keys` table again itself when it changes: a change there
    /// alone does not restart it.
    pub live_keys: bool,
    /// It runs no service, only the commands it registers: the worker never
    /// starts it, and it needs no table to be on.
    pub commands_only: bool,
    /// Inside a sandbox its commands register though the sandbox runs no such
    /// plugin: the sandbox's worker hands them to its host's plugin.
    pub host_commands: bool,
    /// It serves a harness (`set_harness`, docs/plugins.md "Harnesses").
    pub harness: bool,
    /// It runs with no `[plugins.NAME]` table, until `enabled = false` turns it off.
    pub default_on: bool,
    /// With `default_on`: not on a worker that joined a coordinator, which keeps its
    /// own table's word (the coordinator runs it once for all).
    pub standalone: bool,
    /// With `default_on`: only on a worker that joined a coordinator.
    pub joined_only: bool,
    /// The `vendetta` commands a plugin Vendetta ships registers; any other's
    /// come from its table.
    pub commands: &'static [crate::commands::Shipped],
    /// The job it runs once for all of a coordinator's workers ([`LEASES`]):
    /// it runs only while its worker holds that job's lease.
    pub lease: Option<&'static str>,
    /// It runs only while something asks for it ([`demand`]), and stops
    /// once nothing has for a while: Vendetta's own, for plugins it ships.
    pub on_demand: bool,
    /// On stop or restart, it may acknowledge handover and drain in-flight
    /// connections after its supervisor moves on.
    pub drain_on_stop: bool,
}

/// The kinds of `lease` a plugin may run under. `chat` is the job
/// `chat:PLUGIN:OWNER_ID`, named by the chat's owner in its table (never its
/// token); the others are the job of their name.
pub const LEASES: [&str; 4] = ["chat", "personal-hub", "forges", "telegram-group"];

const NONE: Manifest = Manifest {
    runs: Runs::Local,
    label: None,
    host_only: false,
    delivers_alerts: false,
    exposes: false,
    proxies: false,
    shares_tools: false,
    proxies_git: false,
    draws_pictures: false,
    serves_apps: false,
    approves_secrets: false,
    live_keys: false,
    commands_only: false,
    host_commands: false,
    harness: false,
    default_on: false,
    standalone: false,
    joined_only: false,
    commands: &[],
    lease: None,
    on_demand: false,
    drain_on_stop: false,
};
const ONCE: Manifest = Manifest {
    runs: Runs::Once,
    ..NONE
};
const EVERY: Manifest = Manifest {
    runs: Runs::Every,
    ..NONE
};
const HOST_ONLY: Manifest = Manifest {
    host_only: true,
    ..NONE
};
const HOST_ONCE: Manifest = Manifest {
    runs: Runs::Once,
    ..HOST_ONLY
};
const HOST_EVERY: Manifest = Manifest {
    runs: Runs::Every,
    ..HOST_ONLY
};
/// A harness plugin: it declares one harness (`set_harness`).
const HARNESS: Manifest = Manifest {
    harness: true,
    ..NONE
};
/// A harness plugin that runs while an agent of its harness lives or the
/// worker calls it.
const HARNESS_ON_DEMAND: Manifest = Manifest {
    on_demand: true,
    ..HARNESS
};
/// A host or desktop plugin that binds its `keys` table live.
const KEYS: Manifest = Manifest {
    live_keys: true,
    ..HOST_ONLY
};

pub(crate) const SHIPPED: [(&str, Manifest); 40] = [
    (
        APP,
        Manifest {
            serves_apps: true,
            approves_secrets: true,
            commands: &[(
                "app",
                "Pair and manage app devices (pair, devices, revoke) and inspect the app's recovery",
                &[],
            )],
            ..NONE
        },
    ),
    (
        "telegram",
        Manifest {
            runs: Runs::Once,
            approves_secrets: true,
            commands: &[(
                "telegram",
                "Inspect or retire Telegram's uncertain operations (recovery)",
                &[],
            )],
            lease: Some("chat"),
            ..NONE
        },
    ),
    (
        "telegram-group",
        Manifest {
            runs: Runs::Once,
            lease: Some("telegram-group"),
            ..HOST_ONLY
        },
    ),
    (
        "discord",
        Manifest {
            runs: Runs::Once,
            approves_secrets: true,
            commands: &[(
                "discord",
                "Inspect or retire Discord's uncertain operations (recovery)",
                &[],
            )],
            lease: Some("chat"),
            ..NONE
        },
    ),
    ("hud-kitty", HOST_ONLY),
    ("dictation", HOST_ONLY),
    ("hud", HOST_ONLY),
    ("terminal-kitty", KEYS),
    (vendetta_protocol_rt::TERMINAL_TMUX, KEYS),
    ("shortcuts", KEYS),
    ("webhooks", HOST_ONCE),
    (
        "claude-proxy",
        Manifest {
            proxies: true,
            drain_on_stop: true,
            // The reserve for the coordinator's login.
            default_on: true,
            joined_only: true,
            commands: &[(
                "claude-proxy",
                "The Claude proxy: the admin's Claude login for sandboxes and instances (status)",
                &[],
            )],
            ..HOST_ONLY
        },
    ),
    (
        "shared-logins",
        Manifest {
            runs: Runs::Once,
            proxies: true,
            drain_on_stop: true,
            lease: Some("shared-logins"),
            ..HOST_ONLY
        },
    ),
    (
        "tools",
        Manifest {
            shares_tools: true,
            default_on: true,
            ..HOST_ONLY
        },
    ),
    (
        "library",
        Manifest {
            // The skills, MCP servers and their gateway, on one computer.
            runs: Runs::Once,
            default_on: true,
            lease: Some("library"),
            ..HOST_ONLY
        },
    ),
    (
        "git-proxy",
        Manifest {
            proxies_git: true,
            // With hosts set, one computer serves the fleet's git.
            runs: Runs::Once,
            lease: Some("git-proxy"),
            commands: &[(
                "git-proxy",
                "The git proxy: the admin's git login for sandboxes and instances (status)",
                &[],
            )],
            ..HOST_ONLY
        },
    ),
    (
        "tailscale",
        Manifest {
            exposes: true,
            ..HOST_ONLY
        },
    ),
    ("github", ONCE),
    // The `pass` secrets provider (docs/dev/plans/secrets.md).
    (
        "proton-pass",
        Manifest {
            on_demand: true,
            ..NONE
        },
    ),
    // The `local` secrets provider: sealed files on this host.
    (
        "local-secrets",
        Manifest {
            default_on: true,
            standalone: true,
            ..NONE
        },
    ),
    ("dashboard", ONCE),
    (
        "pictures",
        Manifest {
            draws_pictures: true,
            ..NONE
        },
    ),
    // A voice call's brain: it runs the owner's own model login.
    ("voice-brain", HOST_ONCE),
    // Resources: this host's figures, read where the worker runs.
    ("resources", HOST_EVERY),
    // Usage: provider quotas, shared-login splits, and top-consumer agents.
    ("usage", EVERY),
    (
        "forges",
        Manifest {
            runs: Runs::Once,
            lease: Some("forges"),
            ..NONE
        },
    ),
    (
        "diff",
        Manifest {
            runs: Runs::Every,
            commands: &[(
                "diff",
                "Changes: open and keep your committed work on a branch for the owner to review",
                &["cli"],
            )],
            host_commands: true,
            ..NONE
        },
    ),
    (
        "apps",
        Manifest {
            runs: Runs::Every,
            commands: &[(
                "apps",
                "Apps: ready-made pages from the marketplace, used by your chat",
                &["cli"],
            )],
            host_commands: true,
            ..NONE
        },
    ),
    (
        "ntfy",
        Manifest {
            runs: Runs::Once,
            delivers_alerts: true,
            ..NONE
        },
    ),
    (
        "desktop-alerts",
        Manifest {
            delivers_alerts: true,
            ..HOST_ONLY
        },
    ),
    // Agent scopes: on this host's own systemd user manager.
    ("scopes", HOST_ONLY),
    (
        SPEECH,
        Manifest {
            runs: Runs::Once,
            label: Some("Voice"),
            ..NONE
        },
    ),
    // Voice calls' audio, for the app plugin's `[plugins.app.voice] provider`;
    // calls are the admin's alone, as the brain's are.
    ("voice-elevenlabs", HOST_ONCE),
    (
        "personal-hub",
        Manifest {
            runs: Runs::Once,
            label: Some("Personal Hub"),
            lease: Some("personal-hub"),
            ..HOST_ONLY
        },
    ),
    (
        "tui",
        Manifest {
            commands_only: true,
            commands: &[(
                "tui",
                "The chooser in this terminal: projects, agents, history, and preview",
                &[],
            )],
            ..NONE
        },
    ),
    // The order harnesses list in, as they did built in.
    ("harness-codex", HARNESS_ON_DEMAND),
    ("harness-omp", HARNESS_ON_DEMAND),
    ("harness-claude", HARNESS),
    ("harness-opencode", HARNESS_ON_DEMAND),
    ("harness-agy", HARNESS_ON_DEMAND),
];

/// The plugins Vendetta ships that take a `[plugins.NAME]` table of settings: each has
/// `docs/schema/plugins/NAME.schema.json`.
pub fn shipped_with_settings() -> impl Iterator<Item = &'static str> {
    SHIPPED
        .iter()
        .filter(|(_, manifest)| !manifest.commands_only)
        .map(|(name, _)| *name)
}

/// The plugins Vendetta ships that deliver alerts.
pub fn shipped_alert_plugins() -> impl Iterator<Item = &'static str> {
    SHIPPED
        .iter()
        .filter(|(_, manifest)| manifest.delivers_alerts)
        .map(|(name, _)| *name)
}

/// The manifest of a plugin Vendetta ships.
pub fn shipped_manifest(name: &str) -> Option<Manifest> {
    SHIPPED
        .iter()
        .find(|(shipped, _)| *shipped == name)
        .map(|(_, manifest)| *manifest)
}
