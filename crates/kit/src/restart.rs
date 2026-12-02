//! Restart (`agents restart`): what a chat whose agent runs an older build of
//! its harness shows, as both apps word it.

/// "Claude 2.1.330 · update available"; the version where its build names one.
pub fn update_label(provider: &str, running: Option<&str>) -> String {
    match running.map(str::trim).filter(|running| !running.is_empty()) {
        Some(running) => format!("{provider} {running} · update available"),
        None => format!("{provider} · update available"),
    }
}

/// The confirmation a Restart the worker refused as busy asks before forcing.
pub const FORCE_RESTART_PROMPT: &str =
    "It is working or waiting on a question. Restart it anyway? Its current turn stops.";

/// Whether a refused restart's message asks to offer Force restart.
pub fn offers_force(message: &str) -> bool {
    message.starts_with("busy: ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_names_the_running_version_where_known() {
        assert_eq!(
            update_label("Claude", Some("2.1.330")),
            "Claude 2.1.330 · update available"
        );
        assert_eq!(update_label("Codex", None), "Codex · update available");
        assert_eq!(update_label("Codex", Some(" ")), "Codex · update available");
        assert!(offers_force("busy: It is in a turn"));
        assert!(!offers_force("gone: It is no longer running"));
    }
}
