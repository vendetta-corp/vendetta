//! What the binary's unit tests share.

use vendetta_agents::agents::history::Entry;

use std::path::Path;
use vendetta_agents::terminals::terminal::Pane;

pub(crate) const CLAUDE_ID: &str = "977e0895-9d0d-429f-976b-2241cf573f0a";

/// A Codex agent that ran in `cwd` and exited.
pub(crate) fn exited_entry(cwd: &Path) -> Entry {
    Entry {
        server: "fixture".into(),
        boot: vendetta_ui_common::process::boot_id().into(),
        managed: false,
        pane: "%1".into(),
        tmux_session: "$1".into(),
        provider: "codex".into(),
        pid: u32::MAX,
        process_start: "1".into(),
        session_id: "thread-123".into(),
        session_profile_id: None,
        cwd: cwd.to_string_lossy().into_owned(),
        session_file: String::new(),
        exited: true,
        state: vendetta_agents::agents::discovery::State::Idle,
        activity: None,
        detail: String::new(),
        updated_ms: 0,
        title: String::new(),
        project: String::new(),
        tab: String::new(),
        background: Vec::new(),
        events: Vec::new(),
    }
}

/// The configured Master's shell pane.
pub(crate) fn master_pane() -> Pane {
    Pane {
        server: String::new(),
        session: "$1".into(),
        session_name: "configured-master".into(),
        managed_project: None,
        attached: false,
        activity: 0,
        window: "@1".into(),
        window_index: 0,
        window_name: "Master".into(),
        window_active: true,
        id: "%1".into(),
        index: 0,
        active: true,
        pid: 100,
        command: "fish".into(),
        dead: false,
        program: None,
        title: "Master".into(),
        title_fixed: false,
        cwd: vendetta_protocol_rt::master_directory()
            .to_string_lossy()
            .into_owned(),
        agents: vec![],
    }
}
