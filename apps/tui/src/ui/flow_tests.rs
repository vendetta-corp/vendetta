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
