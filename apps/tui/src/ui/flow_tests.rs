//! The chooser's flows through a scripted worker ([`crate::server::fake`]):
//! keys go through `keys::event`, calls reach the worker over the real wire,
//! and assertions read what it was asked and what the chooser draws.
use super::tests::{activity, archived, rendered, tracked_panes, tree};
use super::*;
use crate::server::fake::Worker;
use crate::terminal::tests::panes;
use crossterm::event::KeyModifiers;
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) struct Flow {
    _folder: tempfile::TempDir,
    pub(super) worker: Arc<Worker>,
    pub(super) terminals: Terminals,
}

impl Flow {
    pub(super) fn new() -> Self {
        let folder = crate::test_support::tempdir().unwrap();
        let socket = folder.path().join("tmux");
        Self {
            worker: Worker::serve(&socket),
            terminals: crate::terminal::tests::terminals(socket),
            _folder: folder,
        }
    }

    pub(super) fn key(&self, app: &mut App, code: KeyCode) -> keys::Flow {
        self.key_with(app, code, KeyModifiers::empty())
    }

    pub(super) fn key_with(
        &self,
        app: &mut App,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> keys::Flow {
        keys::event(
            app,
            Event::Key(crossterm::event::KeyEvent::new(code, modifiers)),
            &self.terminals,
            &None,
        )
        .unwrap()
    }

    /// The worker's `list_history`: `entries`, each with its id.
    pub(super) fn list_history(&self, entries: &[vendetta_protocol::history::Entry]) {
        let listed: Vec<Value> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let mut value = serde_json::to_value(entry).unwrap();
                value["id"] = json!(format!("h{index}"));
                value
            })
            .collect();
        self.worker
            .reply("list_history", json!({"entries": listed}));
    }
}

fn history_app() -> App {
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.server = "/tmp/vendetta-test,100,1000".into();
    app.panes = tracked_panes();
    app.rebuild();
    app
}

#[test]
fn enter_on_an_exited_conversation_resumes_its_exact_entry_and_opens_the_receipts_pane() {
    let flow = Flow::new();
    let mut app = history_app();
    let live = activity(&app.panes[0], State::Running, 3);
    let mut exited = archived(&app.panes[1]);
    exited.session_id = "exact-conversation".into();
    exited.pid = 4242;
    let mut other = archived(&app.panes[1]);
    other.session_id = "another-conversation".into();
    other.pid = 4243;
    app.update_history(vec![live.clone(), exited.clone(), other.clone()]);
    flow.list_history(&[live, other, exited.clone()]);
    flow.worker.reply(
        "resume_agent",
        json!({"target": "$7:@8.%9", "server_key": "/tmp/vendetta-test,100,1000",
               "launch_token": null, "next": ""}),
    );
    app.focus = Focus::History;
    let position = app
        .history_rows
        .iter()
        .position(|&index| app.history[index].session_id == "exact-conversation")
        .unwrap();
    app.select_position(position);
    // Never the surviving shell's pane, never a preview of it.
    assert!(app.selected_pane().is_none());
    let opened = app.open_selected(&flow.terminals);
    assert_eq!(
        opened.map(|target| target.target),
        Some("$7:@8.%9".to_owned()),
        "{}",
        app.error
    );
    // It asked for the entry the worker lists for that exact conversation, once.
    assert_eq!(
        flow.worker.calls_of("resume_agent"),
        vec![json!({"id": "h2"})]
    );
}

#[test]
fn a_conversation_the_worker_no_longer_lists_or_refuses_is_said_and_nothing_opens() {
    let flow = Flow::new();
    let mut app = history_app();
    let exited = archived(&app.panes[1]);
    app.update_history(vec![exited.clone()]);
    app.focus = Focus::History;
    app.select_position(0);
    flow.list_history(&[]);
    assert!(app.open_selected(&flow.terminals).is_none());
    assert!(
        app.error.contains("no longer in the worker's history"),
        "{}",
        app.error
    );
    assert!(flow.worker.calls_of("resume_agent").is_empty());
    // The worker's refusal (missing or unsafe resume metadata) is its sentence.
    app.error.clear();
    flow.list_history(&[exited]);
    flow.worker.answer("resume_agent", |_| {
        Err("This conversation has no session file to resume".into())
    });
    assert!(app.open_selected(&flow.terminals).is_none());
    assert!(
        app.error.contains("no session file to resume"),
        "{}",
        app.error
    );
    assert_eq!(
        flow.worker.calls_of("resume_agent").len(),
        1,
        "never retried"
    );
}

#[test]
fn x_on_an_exited_conversation_confirms_then_deletes_only_it_and_esc_sends_nothing() {
    let flow = Flow::new();
    let mut app = history_app();
    let live = activity(&app.panes[0], State::Idle, 3);
    let exited = archived(&app.panes[1]);
    app.update_history(vec![live, exited.clone()]);
    app.focus = Focus::History;
    let position = app
        .history_rows
        .iter()
        .position(|&index| app.history[index].exited)
        .unwrap();
    app.select_position(position);
    flow.key(&mut app, KeyCode::Char('x'));
    assert!(matches!(app.mode, Mode::Kill { .. }), "{}", app.error);
    let screen = rendered(&mut app, 120, 40);
    assert!(screen.contains("Delete 1 conversation"), "{screen}");
    flow.key(&mut app, KeyCode::Esc);
    assert!(matches!(app.mode, Mode::Normal));
    assert!(
        flow.worker.calls_of("delete_selection").is_empty(),
        "cancel deleted"
    );
    assert_eq!(app.history.len(), 2);

    flow.key(&mut app, KeyCode::Char('x'));
    flow.key(&mut app, KeyCode::Enter);
    let sent = flow.worker.calls_of("delete_selection");
    assert_eq!(sent.len(), 1, "{}", app.error);
    let entries = sent[0]["plan"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0][0]["session_id"], json!(exited.session_id));
    // It closes no terminal.
    assert!(
        sent[0]["plan"]["targets"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{sent:?}"
    );
    assert!(app.history.iter().all(|entry| !entry.exited));
}

#[test]
fn x_on_a_live_history_entry_is_refused_and_the_tree_keeps_its_close_confirmation() {
    let flow = Flow::new();
    let mut app = history_app();
    app.update_history(vec![activity(&app.panes[0], State::Idle, 3)]);
    app.focus = Focus::History;
    app.select_position(0);
    flow.key(&mut app, KeyCode::Char('x'));
    assert!(matches!(app.mode, Mode::Normal));
    assert!(!app.error.is_empty());
    app.error.clear();
    app.focus = Focus::Tree;
    app.selected = 0;
    flow.key(&mut app, KeyCode::Char('x'));
    assert!(matches!(app.mode, Mode::Kill { .. }), "{}", app.error);
    let screen = rendered(&mut app, 120, 40);
    assert!(
        screen.contains("Close") || screen.contains("Delete"),
        "{screen}"
    );
    flow.key(&mut app, KeyCode::Esc);
    assert!(
        flow.worker
            .calls()
            .iter()
            .all(|(method, _)| method != "delete_selection")
    );
}

#[test]
fn a_remapped_delete_key_replaces_x() {
    let flow = Flow::new();
    let mut config = Config::parse(
        "icons = \"text\"\n[tui]\nview = \"all\"\n[tui.keys]\nclose = [\"D\"]\n",
        std::path::Path::new("config.toml"),
    )
    .unwrap();
    config.layout = tree().layout;
    let mut app = App::new(config);
    app.panes = panes();
    app.update_history(vec![archived(&app.panes[1])]);
    app.focus = Focus::History;
    app.select_position(0);
    flow.key(&mut app, KeyCode::Char('x'));
    assert!(matches!(app.mode, Mode::Normal), "x still deletes");
    flow.key(&mut app, KeyCode::Char('D'));
    assert!(matches!(app.mode, Mode::Kill { .. }), "{}", app.error);
}

#[test]
fn a_project_header_with_only_exited_conversations_opens_its_session_without_resuming() {
    let flow = Flow::new();
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.server = "/tmp/vendetta-test,100,1000".into();
    let mut entry = archived(&panes()[0]);
    entry.project = "restore-origin".into();
    app.update_history(vec![entry]);
    app.rebuild();
    flow.worker.reply(
        "open_project",
        json!({"location": {"server": "/tmp/vendetta-test,100,1000", "target": "$3:@4"}}),
    );
    app.focus = Focus::Tree;
    app.selected = app
        .rows
        .iter()
        .position(|row| row.label.contains("restore-origin"))
        .expect("the archive's project has a header");
    let opened = app.open_selected(&flow.terminals);
    assert_eq!(
        opened.map(|target| target.target),
        Some("$3:@4".to_owned()),
        "{}",
        app.error
    );
    assert_eq!(flow.worker.calls_of("open_project").len(), 1);
    assert!(
        flow.worker.calls_of("resume_agent").is_empty(),
        "the header resumed a conversation"
    );
}

/// Waits for the team change under way and takes its outcome.
fn settle_team(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.team_change.is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "the team change never ended"
        );
        app.poll_team_change();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn m_gives_the_selected_manager_the_tagged_agents_through_the_worker_once() {
    use super::tests::{row_of, team_fixture};
    let flow = Flow::new();
    let mut app = team_fixture();
    flow.worker.reply(
        "assign_agents",
        json!({"members": ["k-202"], "notified": false, "notice_error": "it is busy"}),
    );
    app.selected = row_of(&app, "Fix B");
    flow.key(&mut app, KeyCode::Char('t'));
    app.selected = row_of(&app, "Lead");
    flow.key(&mut app, KeyCode::Char('m'));
    assert!(matches!(app.mode, Mode::Absorb { .. }), "{}", app.error);
    flow.key(&mut app, KeyCode::Enter);
    settle_team(&mut app);
    assert_eq!(
        flow.worker.calls_of("assign_agents"),
        vec![json!({"manager": "k-200", "members": ["k-202"]})]
    );
    assert!(app.tags.is_empty(), "tags outlived the change");
    // The manager not told is a warning beside the notice.
    assert_eq!(
        app.warning,
        "Lead now manages 1 more agent. It was not told: it is busy."
    );
}

#[test]
fn shift_m_releases_a_member_or_dissolves_a_team_and_a_failure_is_never_retried() {
    use super::tests::{row_of, team_fixture};
    let flow = Flow::new();
    let mut app = team_fixture();
    flow.worker.reply(
        "release_agents",
        json!({"members": ["k-201"], "notified": true}),
    );
    app.selected = row_of(&app, "Fix A");
    flow.key(&mut app, KeyCode::Char('M'));
    assert!(matches!(app.mode, Mode::Release(_)), "{}", app.error);
    flow.key(&mut app, KeyCode::Enter);
    settle_team(&mut app);
    assert_eq!(
        flow.worker.calls_of("release_agents"),
        vec![json!({"agents": ["k-201"]})]
    );
    assert!(app.error.is_empty(), "{}", app.error);
    // Dissolving the manager's team, refused by the worker: said, once.
    flow.worker
        .answer("release_agents", |_| Err("the team changed".into()));
    app.selected = row_of(&app, "Lead");
    flow.key(&mut app, KeyCode::Char('M'));
    let screen = rendered(&mut app, 120, 30);
    assert!(screen.contains("Dissolve 1 team?"), "{screen}");
    flow.key(&mut app, KeyCode::Enter);
    settle_team(&mut app);
    assert_eq!(flow.worker.calls_of("release_agents").len(), 2);
    assert!(app.error.contains("the team changed"), "{}", app.error);
    assert!(app.error.contains("Check the tree"), "{}", app.error);
}

#[test]
fn d_mutes_the_selected_agent_through_the_worker() {
    use super::tests::{row_of, team_fixture};
    let flow = Flow::new();
    let mut app = team_fixture();
    flow.worker
        .reply("mute_agents", json!({"agents": ["k-201"], "muted": true}));
    app.selected = row_of(&app, "Fix A");
    flow.key(&mut app, KeyCode::Char('d'));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while flow.worker.calls_of("mute_agents").is_empty() {
        assert!(std::time::Instant::now() < deadline, "{}", app.error);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        flow.worker.calls_of("mute_agents"),
        vec![json!({"agents": ["k-201"], "muted": true})]
    );
}

#[test]
fn trusting_a_project_file_sends_the_hash_confirmed_and_a_paused_agent_starts_on_enter() {
    use super::tests::row_of;
    use crate::project_file_ui::tests::listing;
    let flow = Flow::new();
    let folder = "/p/shop".to_owned();
    let mut app = App::new(Config {
        view: View::All,
        sort: Sort::Name,
        icons: vendetta_ui_common::icons::Icons::Text,
        ..tree()
    });
    app.panes = tracked_panes();
    app.teams.files =
        crate::project_file_ui::parse(listing(&folder, "untrusted", ["untrusted"; 3])).unwrap();
    app.rebuild();
    // An untrusted file's agent says the trust key, and nothing is sent.
    app.selected = row_of(&app, "Backend");
    assert!(app.start_declared(flow.terminals.socket()));
    assert!(app.error.contains("waits for your trust"), "{}", app.error);
    assert!(flow.worker.calls_of("start_declared").is_empty());
    app.error.clear();
    // A, then Esc: nothing sent; A, then Enter: trusted by the hash shown, once.
    app.selected = row_of(&app, "shop");
    flow.key(&mut app, KeyCode::Char('A'));
    assert!(matches!(app.mode, Mode::ProjectFile(_)), "{}", app.error);
    flow.key(&mut app, KeyCode::Esc);
    assert!(flow.worker.calls_of("trust_project").is_empty());
    flow.key(&mut app, KeyCode::Char('A'));
    flow.key(&mut app, KeyCode::Enter);
    assert_eq!(
        flow.worker.calls_of("trust_project"),
        vec![json!({"folder": folder, "trusted": true, "hash": "h1"})]
    );
    assert_eq!(app.notice, "Trusted; its agents start a few at a time.");
    // Trusted, a paused agent starts again through the worker.
    app.teams.files = crate::project_file_ui::parse(listing(
        &folder,
        "trusted",
        // A failed one keeps the file's row open.
        ["running", "paused", "failed"],
    ))
    .unwrap();
    app.rebuild();
    app.selected = row_of(&app, "Backend");
    assert!(app.start_declared(flow.terminals.socket()));
    assert_eq!(
        flow.worker.calls_of("start_declared"),
        vec![json!({"folder": folder, "id": "backend"})]
    );
    assert_eq!(app.notice, "Starting it on the worker's next pass.");
    // A refusal is the worker's sentence.
    flow.worker
        .answer("trust_project", |_| Err("the file changed since".into()));
    app.teams.files =
        crate::project_file_ui::parse(listing(&folder, "untrusted", ["untrusted"; 3])).unwrap();
    app.rebuild();
    app.selected = row_of(&app, "shop");
    flow.key(&mut app, KeyCode::Char('A'));
    flow.key(&mut app, KeyCode::Enter);
    assert!(
        app.error.contains("the file changed since"),
        "{}",
        app.error
    );
}
