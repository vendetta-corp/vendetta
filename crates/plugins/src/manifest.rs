//! Plugin capability manifests (`Manifest`) and the registry of shipped plugins (`SHIPPED`).

use vendetta_protocol::rpc::coordinator::job_plugin;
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
    /// One computer runs it for the whole fleet, the one its coordinator granted the
    /// plugin's job ([`crate::Plugin::job`]); calls and pages go there.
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

    /// The mode in words for the owner; none for a plugin that runs where it is used.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Once => "on one computer",
            Self::Every => "on every computer",
            Self::Local => "",
        }
    }
}

/// The files a shipped plugin keeps that go along when its job moves to another computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keeps {
    /// Their folder under Vendetta's state folder.
    pub folder: &'static str,
    /// Their names; none for a plugin that keeps nothing. In a chat plugin's, `*` is an
    /// account and `OWNER` the job's owner.
    pub files: &'static [&'static str],
}

impl Keeps {
    /// Whether these are named by the chat's owner.
    pub fn by_owner(&self) -> bool {
        self.files.iter().any(|file| file.contains('*'))
    }

    /// Whether `name` is one of them, in `owner`'s chat or with none a plugin's own.
    pub fn holds(&self, owner: Option<&str>, name: &str) -> bool {
        plain_name(name)
            && self
                .files
                .iter()
                .any(|file| match (file.split_once('*'), owner) {
                    (Some((before, after)), Some(owner)) => name
                        .strip_prefix(before)
                        .and_then(|rest| rest.strip_suffix(&after.replace("OWNER", owner)))
                        .is_some_and(|account| !account.is_empty()),
                    (None, None) => name == *file,
                    _ => false,
                })
    }
}

/// Whether `name` is a file's name alone: no path, not hidden, no control character.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.chars().any(|c| c == '/' || c.is_control())
}

/// The folder, under Vendetta's state folder, of the files a plugin Vendetta does not ship
/// takes along: one for each `owner_id`.
pub fn state_folder(name: &str, owner: Option<&str>) -> std::path::PathBuf {
    ["plugins", name].into_iter().chain(owner).collect()
}

/// The most files a plugin Vendetta does not ship takes along.
pub const MAX_STATE_FILES: usize = 16;

/// The chat owner `job` names, if it names one.
pub fn job_owner(job: &str) -> Option<&str> {
    match job.split(':').collect::<Vec<_>>()[..] {
        ["chat", _, owner] if !owner.is_empty() => Some(owner),
        _ => None,
    }
}

/// What a shipped plugin keeps under `job`, with the chat's owner where its files are named
/// by one.
pub fn kept(job: &str) -> Option<(Keeps, Option<&str>)> {
    let keeps = shipped_manifest(job_plugin(job)?)?.state;
    let owner = job_owner(job);
    (!keeps.files.is_empty() && keeps.by_owner() == owner.is_some()).then_some((keeps, owner))
}

/// The shipped plugins that keep files, each with which.
pub fn shipped_keeping() -> impl Iterator<Item = (&'static str, Keeps)> {
    SHIPPED
        .iter()
        .filter(|(_, manifest)| !manifest.state.files.is_empty())
        .map(|(name, manifest)| (*name, manifest.state))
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
    /// It keeps the fleet's library: its job goes only to a computer whose
    /// library is the current one, and stays with its holder while that is away.
    pub library: bool,
    /// With `default_on`: not on a worker that joined a coordinator, which keeps its
    /// own table's word (the coordinator runs it once for all).
    pub standalone: bool,
    /// With `default_on`: only on a worker that joined a coordinator.
    pub joined_only: bool,
    /// The `vendetta` commands a plugin Vendetta ships registers; any other's
    /// come from its table.
    pub commands: &'static [crate::commands::Shipped],
    /// It runs only while something asks for it ([`demand`]), and stops
    /// once nothing has for a while: Vendetta's own, for plugins it ships.
    pub on_demand: bool,
    /// On stop or restart, it may acknowledge handover and drain in-flight
    /// connections after its supervisor moves on.
    pub drain_on_stop: bool,
    /// What it keeps that goes along with its job: a shipped plugin's alone, any
    /// other's is in its table (`state`).
    pub state: Keeps,
}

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
    library: false,
    standalone: false,
    joined_only: false,
    commands: &[],
    on_demand: false,
    drain_on_stop: false,
    state: Keeps {
        folder: "",
        files: &[],
    },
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
            state: Keeps {
                folder: "notifications",
                files: &[
                    "messaging-telegram-*-OWNER.json",
                    "messaging-telegram-*-OWNER.json.cursors",
                ],
            },
            ..NONE
        },
    ),
    (
        "telegram-group",
        Manifest {
            state: Keeps {
                folder: "telegram-group",
                files: &["state.json"],
            },
            ..HOST_ONCE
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
            state: Keeps {
                folder: "notifications",
                files: &[
                    "messaging-discord-*-OWNER.json",
                    "messaging-discord-*-OWNER.json.cursors",
                ],
            },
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
            drain_on_stop: true,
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
            library: true,
            ..HOST_ONLY
        },
    ),
    (
        "git-proxy",
        Manifest {
            proxies_git: true,
            // With hosts set, one computer serves the fleet's git.
            runs: Runs::Once,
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
    // It serves github.com git to its own computer's sandboxes, so it runs on each.
    ("github", EVERY),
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
    ("forges", ONCE),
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
        // Each computer sends its own alerts.
        Manifest {
            runs: Runs::Every,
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
            state: Keeps {
                folder: "personal-hub",
                files: &["state.json"],
            },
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
