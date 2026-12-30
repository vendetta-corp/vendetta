//! The worker's harnesses, as `harnesses {}` lists them: each provider's name,
//! icon, capabilities, and efforts, in the worker's order. The chooser keeps the
//! last it read; an id it does not know shows as itself with the generic icon.
use std::sync::{
    RwLock,
    atomic::{AtomicU64, Ordering},
};
use vendetta_protocol::{Capability, HarnessInfo, Harnesses};

static TABLE: RwLock<Option<Harnesses>> = RwLock::new(None);
/// Counts the changes to the table, so what is drawn from it is redone.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Reads the worker's harnesses.
pub(crate) fn read(server: &crate::server::Server) -> anyhow::Result<()> {
    let harnesses = server
        .request(&vendetta_protocol::rpc::harnesses::ListHarnesses::default())?
        .harnesses;
    set(harnesses);
    Ok(())
}

pub(crate) fn set(harnesses: Harnesses) {
    let mut table = TABLE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if table.as_ref() != Some(&harnesses) {
        *table = Some(harnesses);
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Changes each time the table does.
pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

pub(crate) fn with<R>(read: impl FnOnce(&Harnesses) -> R) -> R {
    #[cfg(test)]
    if TABLE.read().is_ok_and(|table| table.is_none()) {
        tests::defaults();
    }
    let table = TABLE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match table.as_ref() {
        Some(harnesses) => read(harnesses),
        None => read(&Harnesses::default()),
    }
}

/// A provider's declared name; else its id; "Agent" for none.
pub(crate) fn name(id: &str) -> String {
    with(|harnesses| harnesses.name(id))
}

/// Whether `id` declares `capability`; never for an id the worker did not list.
pub(crate) fn has(id: &str, capability: Capability) -> bool {
    with(|harnesses| harnesses.has(id, capability))
}

/// A listed harness.
pub(crate) fn get(id: &str) -> Option<HarnessInfo> {
    with(|harnesses| harnesses.get(id).cloned())
}

/// Every listed id, in the worker's order.
pub(crate) fn ids() -> Vec<String> {
    with(|harnesses| harnesses.iter().map(|h| h.id.to_string()).collect())
}

/// The ids new agents can run, in the worker's order.
pub(crate) fn launchable() -> Vec<String> {
    with(|harnesses| harnesses.launchable().map(|h| h.id.to_string()).collect())
}

/// The efforts a provider's launch takes, lowest first.
pub(crate) fn efforts(id: &str) -> Vec<String> {
    with(|harnesses| {
        harnesses
            .get(id)
            .map(|harness| harness.efforts.clone())
            .unwrap_or_default()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    /// The worker's harnesses as shipped, for unit tests.
    pub(crate) fn defaults() {
        let harness =
            |id: &str, name: &str, icon: [&str; 3], capabilities: &[&str], efforts: &[&str]| {
                serde_json::json!({
                    "id": id, "name": name,
                    "icon": {"glyph": icon[0], "fallback": icon[1], "color": icon[2],
                        "large_glyph": (["codex", "omp"].contains(&id))},
                    "capabilities": capabilities, "efforts": efforts,
                    "launchable": capabilities.contains(&"launch"), "running": true,
                })
            };
        let listed = serde_json::json!([
            harness(
                "codex",
                "Codex",
                ["\u{ec81}", "Codex", "#cba6f7"],
                &["launch", "transcripts", "sandboxes"],
                &["minimal", "low", "medium", "high", "xhigh"]
            ),
            harness(
                "omp",
                "OMP",
                ["\u{e22c}", "pi", "#94e2d5"],
                &[
                    "launch",
                    "transcripts",
                    "session_profiles",
                    "changes_model_live",
                    "sandboxes",
                    "headless"
                ],
                &["off", "minimal", "low", "medium", "high", "xhigh", "max"]
            ),
            harness(
                "claude",
                "Claude",
                ["\u{ec82}", "Claude", "#fab387"],
                &[
                    "launch",
                    "transcripts",
                    "transcript_cwd",
                    "moves",
                    "session_profiles",
                    "changes_model_live",
                    "sandboxes",
                    "headless"
                ],
                &["low", "medium", "high", "xhigh", "max"]
            ),
            harness(
                "opencode",
                "OpenCode",
                ["\u{f121}", "OpenCode", "#cdd6f4"],
                &["launch"],
                &[]
            ),
            harness(
                "agy",
                "Antigravity",
                ["\u{f135}", "Antigravity", "#89b4fa"],
                &[],
                &[]
            ),
        ]);
        super::set(serde_json::from_value(listed).unwrap());
    }
}
