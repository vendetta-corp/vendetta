//! What the admin has to share with people: each capability a person can take
//! through the admin (`muxscope instance --claude-login`, `--git`, `--voice`)
//! is available only while the admin itself has it configured.

use crate::instances::registry::Capability;
use std::sync::OnceLock;

#[derive(Clone, Copy, Default)]
struct Offered {
    claude: bool,
    git: bool,
    voice: bool,
}

static OFFERED: OnceLock<Offered> = OnceLock::new();

/// Read once at the worker's start, from its config.
pub fn configure(config: &crate::config::Config) {
    let proxy = config
        .plugins
        .get(crate::claude_proxy::PLUGIN)
        .filter(|plugin| plugin.enabled);
    let git = proxy.is_some_and(|plugin| {
        plugin
            .settings::<toml::Table>()
            .ok()
            .and_then(|table| table.get("git")?.get("hosts")?.as_table().cloned())
            .is_some_and(|hosts| !hosts.is_empty())
    });
    // Voice is the speech plugin's: transcription, narration, or both.
    let voice = config
        .plugins
        .get(crate::plugins::SPEECH)
        .filter(|plugin| plugin.enabled)
        .and_then(|plugin| plugin.settings::<toml::Table>().ok())
        .is_some_and(|table| {
            table.contains_key("transcription") || table.contains_key("narration")
        });
    let _ = OFFERED.set(Offered {
        claude: proxy.is_some(),
        git,
        voice,
    });
}

/// Whether the admin has `capability` to give.
pub fn available(capability: Capability) -> bool {
    let offered = OFFERED.get().copied().unwrap_or_default();
    match capability {
        Capability::Claude => offered.claude,
        Capability::Git => offered.git,
        Capability::Voice => offered.voice,
    }
}
