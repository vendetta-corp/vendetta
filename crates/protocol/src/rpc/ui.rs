//! Plugin UI, agent notes and annotations, and the proxies' methods: Claude, git, tools, exposure, Tailscale, shares' clashes, leases, and a machine's host calls.

use crate::schema::Typed;

/// This group's methods whose arguments and answer no wire type carries yet.
pub const UNTYPED: &[&str] = &[
    "ui_call",
    "ui_contributions",
    "ui_page",
    "ui_remove_page",
    "ui_reply",
    "ui_set_contributions",
    "ui_set_page",
    "ui_take",
    "agent_note",
    "agent_notes",
    "annotate_agents",
    "claude_login",
    "claude_push",
    "claude_sync",
    "proxy_report",
    "proxy_sync",
    "proxy_targets",
    "git_login",
    "git_report",
    "git_targets",
    "tools_offered",
    "tools_report",
    "tools_status",
    "tools_targets",
    "expose_report",
    "expose_sync",
    "expose_targets",
    "tailnet",
    "app_address",
    "share_clash_names",
    "share_clashes_report",
    "share_items_report",
    "lease_fence",
    "host_calls",
    "host_reply",
    "host_take",
    "remote_service_call",
];

/// This group's typed methods, as `crate::schema::typed::<T>()`.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![]
}
