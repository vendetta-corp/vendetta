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

/// The title of that confirmation, by where a switch takes the agent, or the
/// login it goes on with.
pub fn question(name: &str, headless: Option<bool>, login: Option<&str>) -> String {
    if let Some(login) = login {
        return format!("Restart {name} with {login}?");
    }
    match headless {
        Some(true) => format!("Let {name} go on headless?"),
        Some(false) => format!("Let {name} go on in a terminal?"),
        None => format!("Restart {name}?"),
    }
}

/// What a forced switch to headless or a terminal asks when the agent is busy.
pub fn force_switch_prompt(headless: bool) -> &'static str {
    if headless {
        "It is working or waiting on a question. Its current turn stops, and the chat goes on with all it knows, without a terminal."
    } else {
        "It is working or waiting on a question. Its current turn stops, and the chat goes on with all it knows, in a terminal."
    }
}

/// What switching to headless or a terminal does, for confirmations before running.
pub fn switch_prompt(headless: bool) -> &'static str {
    if headless {
        "Its process stops and the chat goes on with all it knows, without a terminal."
    } else {
        "Its process stops and the chat goes on with all it knows, in a terminal."
    }
}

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
