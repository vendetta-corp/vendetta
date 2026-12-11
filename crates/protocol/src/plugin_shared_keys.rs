//! Generated from docs/schema/plugins/*.schema.json by `python3 tests/config_docs.py --write`; do not edit.
//! Each shipped plugin's leaves a coordinator may share (`x-shared`), dotted below
//! `[plugins.NAME]`, `*` any name, each with its kind (`crate::shared_keys::Kind`).

/// Each shipped plugin with settings, and its shared leaves.
#[rustfmt::skip]
pub const SHIPPED: &[(&str, &[(&str, &str)])] = &[
    ("app", &[("idle_timeout.enabled", "bool"), ("idle_timeout.timeout_secs", "integer 1 9000000000000000"), ("progress.commentary", "bool"), ("progress.reasoning", "bool"), ("progress.separate_responses", "bool"), ("progress.tool_calls", "bool"), ("voice.brain", "string"), ("voice.max_minutes", "integer 1 120"), ("voice.max_seconds", "integer 60 1800"), ("voice.provider", "string"), ("web_push.preview", "bool")]),
    ("apps", &[]),
    ("claude-proxy", &[]),
    ("dashboard", &[]),
    ("desktop-alerts", &[]),
    ("dictation", &[("delivery", "one of agent paste"), ("recording.max_seconds", "integer 1 7200")]),
    ("diff", &[]),
    ("discord", &[("idle_timeout.enabled", "bool"), ("idle_timeout.timeout_secs", "integer 1 9000000000000000"), ("progress.commentary", "bool"), ("progress.reasoning", "bool"), ("progress.separate_responses", "bool"), ("progress.tool_calls", "bool"), ("voice.max_seconds", "integer 60 1800")]),
    ("forges", &[]),
    ("git-proxy", &[]),
    ("github", &[]),
    ("harness-agy", &[]),
    ("harness-claude", &[]),
    ("harness-codex", &[]),
    ("harness-omp", &[]),
    ("harness-opencode", &[]),
    ("hud", &[("collapse", "one of manual hover"), ("font_size", "number 6 36"), ("layer", "one of top overlay"), ("opacity", "number 0 1")]),
    ("hud-kitty", &[("font_family", "string"), ("font_size", "number 6 36"), ("max_agents", "integer 1 20")]),
    ("ntfy", &[("app_links", "bool")]),
    ("personal-hub", &[("poll_seconds", "integer 1 3600")]),
    ("pictures", &[]),
    ("proton-pass", &[]),
    ("resources", &[]),
    ("scopes", &[("cpu_weight", "integer 1 10000"), ("io_weight", "integer 1 10000"), ("tasks_max", "integer 16 -")]),
    ("shortcuts", &[("keys.*", "string")]),
    ("speech", &[]),
    ("tailscale", &[]),
    ("telegram", &[("idle_timeout.enabled", "bool"), ("idle_timeout.timeout_secs", "integer 1 9000000000000000"), ("progress.commentary", "bool"), ("progress.reasoning", "bool"), ("progress.separate_responses", "bool"), ("progress.tool_calls", "bool"), ("voice.max_seconds", "integer 60 1800")]),
    ("terminal-kitty", &[("keys.agents", "string"), ("keys.chooser", "string"), ("keys.history", "string"), ("keys.layout", "string"), ("keys.master", "string"), ("keys.overview", "string"), ("keys.previous", "string"), ("popup", "one of auto panel overlay"), ("tab_labels", "bool")]),
    ("terminal-tmux", &[("keys.agents", "string"), ("keys.chooser", "string"), ("keys.history", "string"), ("keys.layout", "string"), ("keys.master", "string"), ("keys.overview", "string"), ("keys.previous", "string"), ("program_status", "bool"), ("tab_label_width", "integer 8 200"), ("tab_labels", "bool")]),
    ("tools", &[]),
    ("voice-brain", &[("effort", "string"), ("model", "string"), ("model_harness", "string"), ("progress_seconds", "integer 15 300")]),
    ("voice-elevenlabs", &[("eagerness", "one of patient normal eager"), ("language", "string"), ("model", "string"), ("transcription", "string"), ("voice", "string")]),
    ("webhooks", &[]),
];
