//! A failed command's error as `vendetta` prints it: with the code agents and
//! scripts match (`sharing_unknown: …`) where stderr is read by a program, and
//! in words alone at a terminal.

use std::io::IsTerminal;
use std::sync::OnceLock;

/// The codes a refusal may start with. One missing here is only shown; a
/// name of the owner's before a colon, such as a sandbox's, never is one.
const CODES: &[&str] = &[
    "admin_only",
    "claude_unavailable",
    "coordinator_busy",
    "coordinator_off",
    "coordinator_unreachable",
    "credential_conflict",
    "declared_not_running",
    "focus_unavailable",
    "harness_denied",
    "harness_unavailable",
    "host_busy",
    "host_gone",
    "host_needs_coordinator",
    "host_timeout",
    "image_unavailable",
    "install_refused",
    "install_unknown",
    "lease_stale",
    "log_busy",
    "login_denied",
    "login_missing",
    "login_sandbox",
    "login_unavailable",
    "master_elsewhere",
    "master_unknown",
    "master_unreachable",
    "named_in_file",
    "not_found",
    "not_git",
    "not_in_chat",
    "not_linked",
    "not_sandbox",
    "not_shared",
    "not_stopping",
    "owner_only",
    "peer_unreachable",
    "peer_unsupported",
    "person_unknown",
    "place_unknown",
    "project_cloning",
    "project_no_checkout",
    "project_unknown",
    "project_unreachable",
    "provider_taken",
    "proxy_unavailable",
    "read_only",
    "sandbox_attached",
    "sandbox_busy",
    "sandbox_stopped",
    "sandbox_unavailable",
    "sandbox_unknown",
    "sandbox_unreachable",
    "sandbox_unsupported",
    "sandbox_updating",
    "schedule_taken",
    "secrets_ambiguous",
    "secrets_denied",
    "secrets_exists",
    "secrets_expired",
    "secrets_failed",
    "secrets_locked",
    "secrets_no_field",
    "secrets_not_found",
    "secrets_pending",
    "secrets_read_only",
    "secrets_signed_out",
    "secrets_too_large",
    "secrets_unavailable",
    "service_busy",
    "service_cancelled",
    "service_failed",
    "service_gone",
    "service_refused",
    "service_starting",
    "service_taken",
    "service_timeout",
    "service_too_large",
    "service_uncertain",
    "service_unknown",
    "share_none",
    "share_revoked",
    "shared_conflict",
    "shared_refused",
    "sharer_only",
    "sharing_ambiguous",
    "sharing_busy",
    "sharing_chats",
    "sharing_not_here",
    "sharing_unknown",
    "tools_pending",
    "ui_gone",
    "ui_page_unknown",
    "ui_timeout",
    "ui_unknown",
    "unknown_agent",
    "update_failed",
    "vm_disk_budget",
    "worker_stopping",
    "worker_uncertain",
    "worker_unreachable",
    "worker_unsupported",
];

/// Whether an agent runs this process, as the binary knows it.
static AGENT: OnceLock<fn() -> bool> = OnceLock::new();

/// How to tell that an agent runs this process: one whose shell has a terminal of its
/// own reads what programs do. Asked only when the output is a terminal.
pub fn agent_told_by(check: fn() -> bool) {
    let _ = AGENT.set(check);
}

/// Whether a person, not a program or an agent, reads what this process writes to `output`.
pub fn person_reads(output: &impl IsTerminal) -> bool {
    output.is_terminal() && !AGENT.get().is_some_and(|agent| agent())
}

/// Prints `error` on stderr as every command does.
pub fn print_error(error: &anyhow::Error) {
    eprintln!("Error: {}", text(error, person_reads(&std::io::stderr())));
}

/// `error` with its causes, its codes left out for a person.
fn text(error: &anyhow::Error, person: bool) -> String {
    let text = format!("{error:?}");
    if !person {
        return text;
    }
    text.lines().map(in_words).collect::<Vec<_>>().join("\n")
}

/// A line without the code it starts with, after a cause's indent and number.
fn in_words(line: &str) -> String {
    let body = line.trim_start();
    let body = body
        .split_once(": ")
        .filter(|(number, _)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .map_or(body, |(_, rest)| rest);
    let lead = &line[..line.len() - body.len()];
    match body.split_once(": ") {
        Some((code, rest)) if CODES.contains(&code) && !rest.is_empty() => format!("{lead}{rest}"),
        _ => line.to_owned(),
    }
}

/// `rows` under `head`, each column as wide as its widest cell.
pub fn table(head: &[&str], rows: &[Vec<String>]) -> String {
    let widths: Vec<usize> = head
        .iter()
        .enumerate()
        .map(|(at, title)| {
            rows.iter()
                .filter_map(|row| row.get(at))
                .map(|cell| cell.chars().count())
                .chain([title.chars().count()])
                .max()
                .unwrap_or_default()
        })
        .collect();
    let line = |cells: Vec<&str>| {
        let padded: String = cells
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:width$}  "))
            .collect();
        format!("{}\n", padded.trim_end())
    };
    let mut text = line(head.to_vec());
    for row in rows {
        text.push_str(&line(row.iter().map(String::as_str).collect()));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_reads_no_code_and_a_program_still_does() {
        let refused = anyhow::anyhow!("sharing_unknown: no person or project called bob");
        assert_eq!(text(&refused, true), "no person or project called bob");
        assert_eq!(
            text(&refused, false),
            "sharing_unknown: no person or project called bob"
        );
        let busy = anyhow::anyhow!("log_busy: try again in a moment");
        assert_eq!(text(&busy, true), "try again in a moment");
        let nested = anyhow::anyhow!("owner_only: at your terminal").context("Add the project");
        assert_eq!(
            text(&nested, true),
            "Add the project\n\nCaused by:\n    at your terminal"
        );
        // A sandbox's own name before a colon stays.
        let named = anyhow::anyhow!("my_box: repo is required");
        assert_eq!(text(&named, true), "my_box: repo is required");
        // So does a code with nothing after it.
        assert_eq!(text(&anyhow::anyhow!("not_git"), true), "not_git");
    }
}
