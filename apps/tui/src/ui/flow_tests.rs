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
use vendetta_app_wire::TopicGit;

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

    /// Waits for the deletion the last key confirmed.
    fn deleted(&self, app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.deleting.is_some() {
            assert!(Instant::now() < deadline, "the deletion never ended");
            app.poll_deletion();
            std::thread::sleep(Duration::from_millis(5));
        }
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

    // The worker may take its time: the chooser goes on meanwhile.
    let (answer, answers) = std::sync::mpsc::channel::<()>();
    let answers = std::sync::Mutex::new(answers);
    flow.worker.answer("delete_selection", move |_| {
        let _ = answers.lock().unwrap().recv();
        Ok(json!({"continues": "Its turn may go on."}))
    });
    flow.key(&mut app, KeyCode::Char('x'));
    flow.key(&mut app, KeyCode::Enter);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.notice, "Deleting…");
    assert_eq!(app.history.len(), 2, "not deleted yet");
    flow.key(&mut app, KeyCode::Char('x'));
    flow.key(&mut app, KeyCode::Enter);
    assert!(app.error.contains("still under way"), "{}", app.error);
    app.error.clear();
    drop(answer);
    flow.deleted(&mut app);
    assert!(
        app.notice.ends_with(". Its turn may go on."),
        "{}{}",
        app.notice,
        app.error
    );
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

/// An agent's chat may be bound while the owner is asked: refused for that, the deletion is asked
/// about again. Any other refusal only says why.
#[test]
fn a_deletion_whose_chats_changed_is_asked_about_again() {
    use vendetta_protocol::rpc::deletions::CHATS_CHANGED;
    for (refusal, again) in [(CHATS_CHANGED, true), ("It is kept", false)] {
        let flow = Flow::new();
        let mut app = history_app();
        app.update_history(vec![archived(&app.panes[1])]);
        app.focus = Focus::History;
        app.select_position(0);
        flow.worker
            .answer("delete_selection", move |_| Err(refusal.into()));
        flow.key(&mut app, KeyCode::Char('x'));
        flow.key(&mut app, KeyCode::Enter);
        flow.deleted(&mut app);
        assert_eq!(matches!(app.mode, Mode::Kill { .. }), again, "{refusal}");
        assert_eq!(app.error.contains(refusal), !again, "{}", app.error);
        assert_eq!(app.history.len(), 1, "nothing was deleted");
        if again {
            flow.worker.answer("delete_selection", |_| Ok(json!({})));
            flow.key(&mut app, KeyCode::Enter);
            flow.deleted(&mut app);
            assert_eq!(flow.worker.calls_of("delete_selection").len(), 2);
            assert!(app.history.is_empty(), "{}", app.error);
        }
    }
}

/// Three exited conversations in the history, which the worker resumes and
/// deletes, and their sessions as the list shows them.
fn exited_three(flow: &Flow) -> (App, Vec<vendetta_protocol::history::Entry>) {
    let mut app = history_app();
    let mut entries = Vec::new();
    for (pid, session) in [(4241, "first"), (4242, "second"), (4243, "third")] {
        let mut entry = archived(&app.panes[1]);
        entry.session_id = session.into();
        entry.detail = session.into();
        entry.pid = pid;
        entries.push(entry);
    }
    app.update_history(entries.clone());
    flow.list_history(&entries);
    flow.worker.reply(
        "resume_agent",
        json!({"target": "$7:@8.%9", "server_key": "/tmp/vendetta-test,100,1000",
               "launch_token": null, "next": ""}),
    );
    flow.worker.reply(
        "delete_selection",
        json!({"continues": "Its turn may go on."}),
    );
    app.focus = Focus::History;
    rendered(&mut app, 120, 40);
    (app, entries)
}

fn shown(app: &App) -> Vec<String> {
    let rows = app.history_rows.iter();
    rows.map(|&index| app.history[index].session_id.clone())
        .collect()
}

/// What the worker is asked to resume `session` by.
fn resumes(entries: &[vendetta_protocol::history::Entry], session: &str) -> Vec<Value> {
    let index = entries.iter().position(|entry| entry.session_id == session);
    vec![json!({"id": format!("h{}", index.unwrap())})]
}

#[test]
fn a_hint_keeps_its_row_once_a_deletion_done_meanwhile_leaves_the_list() {
    let flow = Flow::new();
    let (mut app, entries) = exited_three(&flow);
    assert!(app.config.confirm_jumps, "the default");
    let before = shown(&app);
    app.select_position(0);
    flow.key(&mut app, KeyCode::Char('x'));
    flow.key(&mut app, KeyCode::Enter);
    app.begin_jump(String::new());
    flow.deleted(&mut app);
    let hint = app.jump_hints().labels[1].clone();
    for c in hint.chars() {
        flow.key(&mut app, KeyCode::Char(c));
    }
    assert!(matches!(app.mode, Mode::Normal));
    assert!(flow.worker.calls_of("resume_agent").is_empty());
    app.settle_rows();
    assert_eq!(shown(&app), before[1..]);
    flow.key(&mut app, KeyCode::Enter);
    assert_eq!(
        flow.worker.calls_of("resume_agent"),
        resumes(&entries, &before[1]),
        "{}",
        app.error
    );
}

#[test]
fn a_row_selected_below_a_deleted_one_stays_selected() {
    let flow = Flow::new();
    let (mut app, entries) = exited_three(&flow);
    let before = shown(&app);
    app.select_position(0);
    flow.key(&mut app, KeyCode::Char('x'));
    flow.key(&mut app, KeyCode::Enter);
    app.select_position(1);
    flow.deleted(&mut app);
    assert_eq!(shown(&app), before[1..]);
    assert_eq!(app.selected_history().unwrap().session_id, before[1]);
    // A filter that hides a row above it, and its end, keep it too.
    app.select_position(1);
    app.query = before[2].clone();
    app.rebuild();
    assert_eq!(shown(&app), before[2..]);
    app.query.clear();
    app.rebuild();
    assert_eq!(app.selected_history().unwrap().session_id, before[2]);
    flow.key(&mut app, KeyCode::Enter);
    assert_eq!(
        flow.worker.calls_of("resume_agent"),
        resumes(&entries, &before[2]),
        "{}",
        app.error
    );
}

#[test]
fn a_deletion_done_while_hints_show_leaves_their_rows_until_they_are_gone() {
    let flow = Flow::new();
    let (mut app, entries) = exited_three(&flow);
    app.config.confirm_jumps = false;
    let before = shown(&app);
    app.select_position(0);
    flow.key(&mut app, KeyCode::Char('x'));
    flow.key(&mut app, KeyCode::Enter);
    app.begin_jump(String::new());
    flow.deleted(&mut app);
    // Said at once; the row goes once the hints do.
    assert!(
        app.notice.ends_with(". Its turn may go on."),
        "{}",
        app.notice
    );
    assert_eq!(shown(&app), before);
    let hint = app.jump_hints().labels[1].clone();
    for c in hint.chars() {
        flow.key(&mut app, KeyCode::Char(c));
    }
    assert_eq!(
        flow.worker.calls_of("resume_agent"),
        resumes(&entries, &before[1]),
        "{}",
        app.error
    );
    app.settle_rows();
    assert_eq!(shown(&app), before[1..]);
    assert_eq!(app.selected_history().unwrap().session_id, before[1]);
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

/// An agent of another worker, as a deletion names it.
fn on_another_worker(key: &str, name: &str) -> TeamAgent {
    TeamAgent {
        key: key.into(),
        name: name.into(),
        project: String::new(),
        cwd: String::new(),
        provider: "codex".into(),
        master: false,
        manager: false,
        managers: vec![],
        exited: false,
    }
}

#[test]
fn x_on_another_workers_exited_conversation_deletes_it_there_as_exited() {
    let flow = Flow::new();
    let (mut app, _, recorded) = super::tests::elsewhere_fixture();
    flow.worker
        .answer("delete_agent", |_| Ok(json!({"deleted": true})));
    app.focus = Focus::History;
    app.select_position(0);
    flow.key(&mut app, KeyCode::Char('x'));
    let screen = rendered(&mut app, 120, 40);
    assert!(screen.contains("It ran on another worker"), "{screen}");
    flow.key(&mut app, KeyCode::Enter);
    settle_team(&mut app);
    assert_eq!(
        flow.worker.calls_of("delete_agent"),
        vec![json!({"agent": recorded[0]["conversation_key"], "exited": true})]
    );
    assert!(app.error.is_empty(), "{}", app.error);
}

#[test]
fn other_workers_agents_tagged_with_this_ones_are_asked_about_once_these_are_confirmed() {
    let flow = Flow::new();
    let mut app = history_app();
    let exited = archived(&app.panes[1]);
    app.update_history(vec![exited]);
    app.focus = Focus::History;
    flow.worker.answer("delete_selection", |_| Ok(json!({})));
    flow.worker
        .answer("delete_agent", |_| Ok(json!({"deleted": true})));
    let tag = |app: &mut App| match &mut app.mode {
        Mode::Kill { elsewhere, .. } => elsewhere.push(on_another_worker("k-a", "Alpha")),
        _ => panic!("no confirmation: {}", app.error),
    };
    // Cancelled, neither is deleted and nothing more is asked.
    app.select_position(0);
    flow.key(&mut app, KeyCode::Char('x'));
    tag(&mut app);
    flow.key(&mut app, KeyCode::Esc);
    assert!(matches!(app.mode, Mode::Normal));
    // Confirmed, this worker's goes and the other's is asked about.
    flow.key(&mut app, KeyCode::Char('x'));
    tag(&mut app);
    flow.key(&mut app, KeyCode::Enter);
    let screen = rendered(&mut app, 120, 40);
    assert!(screen.contains("Delete Alpha?"), "{screen}");
    assert!(flow.worker.calls_of("delete_agent").is_empty());
    flow.key(&mut app, KeyCode::Enter);
    settle_team(&mut app);
    flow.deleted(&mut app);
    assert_eq!(flow.worker.calls_of("delete_selection").len(), 1);
    assert_eq!(
        flow.worker.calls_of("delete_agent"),
        vec![json!({"agent": "k-a"})]
    );
    assert!(app.error.is_empty(), "{}", app.error);
}

#[test]
fn agents_of_other_workers_that_are_not_deleted_are_all_named_and_the_others_go() {
    let flow = Flow::new();
    let mut app = history_app();
    flow.worker.answer("delete_agent", move |args| {
        match args["agent"].as_str().unwrap() {
            "k-a" => Ok(json!({"deleted": false, "reason": "It is kept"})),
            "k-b" => Ok(json!({"deleted": true, "continues": "Its turn may go on."})),
            "k-c" => Err("the link closed".into()),
            _ => Ok(json!({"deleted": true})),
        }
    });
    let agents = [
        ("k-a", "Alpha"),
        ("k-b", "Beta"),
        ("k-c", "Gamma"),
        ("k-d", "Delta"),
    ];
    app.mode = Mode::DeleteElsewhere(
        agents
            .map(|(key, name)| on_another_worker(key, name))
            .into(),
    );
    flow.key(&mut app, KeyCode::Enter);
    settle_team(&mut app);
    // Each asked once, whatever became of the one before it.
    assert_eq!(
        flow.worker.calls_of("delete_agent"),
        agents.map(|(key, _)| json!({"agent": key}))
    );
    assert_eq!(
        app.error,
        "Alpha was not deleted: It is kept. Deleting Gamma failed: the link closed. \
         Check the tree before trying again. Deleted: Beta, Delta. Beta: Its turn may go on."
    );
}

/// One whose computer is off is not said to be deleted, nor to have failed.
#[test]
fn a_delete_that_waits_says_so_in_the_tree() {
    let flow = Flow::new();
    let mut app = history_app();
    flow.worker
        .answer("delete_agent", move |args| match args["agent"].as_str() {
            Some("k-a") => Ok(json!({"deleted": false, "reason": "Its computer is off",
                "deletion": {"asked_ms": 1, "state": "waits", "computer": "mini"}})),
            _ => Ok(json!({"deleted": true})),
        });
    let agents = [("k-a", "Alpha"), ("k-b", "Beta")];
    let agents = agents.map(|(key, name)| on_another_worker(key, name));
    app.mode = Mode::DeleteElsewhere(agents.into());
    flow.key(&mut app, KeyCode::Enter);
    settle_team(&mut app);
    assert_eq!(app.error, "");
    let said = "Deleted 1 agent. Alpha will be deleted when mini is back. Its chat takes it back.";
    let screen = rendered(&mut app, 400, 40);
    assert!(screen.contains(said), "{screen}");
}

/// A sandbox's refusal shows without its reason code, and takes the place of
/// nothing else in the message.
#[test]
fn a_sandboxs_refusal_of_a_delete_leaves_the_other_agents_named() {
    let flow = Flow::new();
    let mut app = history_app();
    flow.worker.answer("delete_agent", move |args| {
        match args["agent"].as_str().unwrap() {
            "k-a" => Ok(json!({"deleted": false, "reason": "It is kept"})),
            "k-b" => Ok(json!({"deleted": true})),
            "k-c" => Err("sandbox_unreachable: demo's link is down.".into()),
            _ => Err("sandbox_busy: every channel of its link is in use".into()),
        }
    });
    let agents = [
        ("k-a", "Alpha"),
        ("k-b", "Beta"),
        ("k-c", "Gamma"),
        ("k-d", "Delta"),
    ];
    app.mode = Mode::DeleteElsewhere(
        agents
            .map(|(key, name)| on_another_worker(key, name))
            .into(),
    );
    flow.key(&mut app, KeyCode::Enter);
    settle_team(&mut app);
    let said = "Alpha was not deleted: It is kept. \
         Deleting Gamma failed: demo's link is down. Check the tree before trying again. \
         Deleting Delta failed: The sandbox is busy; try again in a moment. \
         Check the tree before trying again. Deleted: Beta.";
    assert_eq!(app.error, said);
    let screen = rendered(&mut app, 400, 40);
    assert!(screen.contains(said), "{screen}");
}

/// An agent's worker can take a while, or not answer at all: the chooser's
/// other calls do not wait behind it.
#[test]
fn a_delete_on_another_worker_holds_no_other_call() {
    let flow = Flow::new();
    let mut app = history_app();
    let (answer, held) = std::sync::mpsc::channel::<()>();
    let (asked, deleting) = std::sync::mpsc::channel();
    flow.worker.answer("delete_agent", move |_| {
        asked.send(()).unwrap();
        let _ = held.recv();
        Ok(json!({"deleted": true}))
    });
    app.mode = Mode::DeleteElsewhere(vec![on_another_worker("k-a", "Alpha")]);
    flow.key(&mut app, KeyCode::Enter);
    deleting.recv().unwrap();
    let (done, other) = std::sync::mpsc::channel();
    let shared = crate::server::shared(flow.terminals.socket()).unwrap();
    std::thread::spawn(move || done.send(shared.call("list_agents", json!({})).is_ok()));
    assert_eq!(other.recv_timeout(Duration::from_secs(10)), Ok(true));
    answer.send(()).unwrap();
    settle_team(&mut app);
    assert_eq!(app.notice, "Deleted 1 agent.");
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
fn a_listing_asked_for_before_a_mute_never_undoes_it_and_d_again_unmutes() {
    use super::tests::{row_of, team_fixture};
    let flow = Flow::new();
    let mut app = team_fixture();
    flow.worker
        .reply("mute_agents", json!({"agents": ["k-201"], "muted": true}));
    app.selected = row_of(&app, "Fix A");
    let asked = std::time::Instant::now();
    assert!(!app.stale_read(Some(asked)) && !app.stale_read(None));
    flow.key(&mut app, KeyCode::Char('d'));
    let deadline = asked + std::time::Duration::from_secs(10);
    while app.muting.is_some() {
        assert!(std::time::Instant::now() < deadline, "{}", app.error);
        app.poll_marks();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(app.teams.muted.contains("k-201"), "{}", app.error);
    // The worker is read again at once.
    assert!(app.reread.load(std::sync::atomic::Ordering::Relaxed));
    // A listing asked for before the mute, or the snapshot's, is dropped; a later one is taken.
    assert!(app.stale_read(Some(asked)) && app.stale_read(None));
    assert!(!app.stale_read(Some(std::time::Instant::now())));
    flow.worker
        .reply("mute_agents", json!({"agents": ["k-201"], "muted": false}));
    flow.key(&mut app, KeyCode::Char('d'));
    while flow.worker.calls_of("mute_agents").len() < 2 {
        assert!(std::time::Instant::now() < deadline, "{}", app.error);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        flow.worker.calls_of("mute_agents")[1],
        json!({"agents": ["k-201"], "muted": false})
    );
}

/// Waits for the project file's change under way and takes its outcome.
fn settle_file(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.file_change.is_some() {
        assert!(Instant::now() < deadline, "the change never ended");
        app.poll_file_change();
        std::thread::sleep(Duration::from_millis(5));
    }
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
    assert_eq!(app.notice, "Trusting…");
    settle_file(&mut app);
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
    assert_eq!(app.notice, "Starting Backend…");
    settle_file(&mut app);
    assert_eq!(
        flow.worker.calls_of("start_declared"),
        vec![json!({"folder": folder, "id": "backend"})]
    );
    assert_eq!(app.notice, "Starting it on the worker's next pass.");
    // Another worker's file is that worker's to trust and start.
    let theirs = |state: &str, agents: [&str; 3]| {
        let mut files = listing(&folder, state, agents);
        files["files"][0]["worker"] = json!("mac");
        crate::project_file_ui::parse(files).unwrap()
    };
    app.teams.files = theirs("trusted", ["running", "paused", "failed"]);
    app.rebuild();
    app.selected = row_of(&app, "Backend");
    assert!(app.start_declared(flow.terminals.socket()));
    settle_file(&mut app);
    assert_eq!(
        flow.worker.calls_of("start_declared")[1],
        json!({"folder": folder, "at": "mac", "id": "backend"})
    );
    app.teams.files = theirs("untrusted", ["untrusted"; 3]);
    app.rebuild();
    app.selected = row_of(&app, "shop");
    flow.key(&mut app, KeyCode::Char('A'));
    flow.key(&mut app, KeyCode::Enter);
    settle_file(&mut app);
    assert_eq!(
        flow.worker.calls_of("trust_project")[1],
        json!({"folder": folder, "at": "mac", "trusted": true, "hash": "h1"})
    );
    // A refusal is the worker's sentence.
    flow.worker
        .answer("trust_project", |_| Err("the file changed since".into()));
    app.teams.files =
        crate::project_file_ui::parse(listing(&folder, "untrusted", ["untrusted"; 3])).unwrap();
    app.rebuild();
    app.selected = row_of(&app, "shop");
    flow.key(&mut app, KeyCode::Char('A'));
    flow.key(&mut app, KeyCode::Enter);
    settle_file(&mut app);
    assert!(
        app.error.contains("the file changed since"),
        "{}",
        app.error
    );
    assert!(app.notice.is_empty(), "{}", app.notice);
}

#[test]
fn a_worker_slow_to_trust_a_project_file_holds_no_key_up() {
    use super::tests::row_of;
    use crate::project_file_ui::tests::listing;
    let flow = Flow::new();
    let (answer, asked) = std::sync::mpsc::channel::<()>();
    flow.worker.answer("trust_project", move |_| {
        // Until the test lets it, or for long enough to be noticed.
        let _ = asked.recv_timeout(Duration::from_secs(5));
        Ok(json!({}))
    });
    let mut app = App::new(Config {
        view: View::All,
        icons: vendetta_ui_common::icons::Icons::Text,
        ..tree()
    });
    app.panes = tracked_panes();
    app.teams.files =
        crate::project_file_ui::parse(listing("/p/shop", "untrusted", ["untrusted"; 3])).unwrap();
    app.rebuild();
    app.selected = row_of(&app, "shop");
    flow.key(&mut app, KeyCode::Char('A'));
    flow.key(&mut app, KeyCode::Enter);
    // The keys go on, though nothing about a project file is asked twice.
    app.poll_file_change();
    assert!(app.file_change.is_some() && matches!(app.mode, Mode::Normal));
    let selected = app.selected;
    flow.key(&mut app, KeyCode::Down);
    assert_ne!(app.selected, selected);
    for ask in [App::project_file_mode as fn(&mut App), |app| {
        app.decide_file("/p/shop")
    }] {
        app.error.clear();
        ask(&mut app);
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.error.contains("still under way"), "{}", app.error);
    }
    answer.send(()).unwrap();
    settle_file(&mut app);
    assert_eq!(app.notice, "Trusted; its agents start a few at a time.");
    assert_eq!(flow.worker.calls_of("trust_project").len(), 1);
}

/// Three agents: an approval, a question, and one working.
fn waiting_app(flow: &Flow) -> App {
    let mut app = history_app();
    for (i, (state, detail)) in [
        (State::Approval, "cargo test"),
        (State::Input, "Per key or per IP?"),
        (State::Running, "editing"),
    ]
    .into_iter()
    .enumerate()
    {
        let agent = &mut app.panes[i].agents[0];
        agent.state = state;
        agent.question_pending = state == State::Input;
        agent.detail = detail.into();
        agent.title = format!("Agent {i}");
        agent.updated_ms = 1000 * (i as i64 + 1);
    }
    app.rebuild();
    flow.worker.reply(
        "list_agents",
        json!({"agents": (0..3).map(|i| json!({
            "id": format!("h{i}"), "provider": "codex", "pid": 100 + i,
        })).collect::<Vec<_>>()}),
    );
    flow.worker.reply(
        "read_agent_question",
        json!({"id": "h1", "question_pending": true, "images_supported": false,
            "question": {"id": "q1", "questions": [{"id": "i1",
                "question": "Per key or per IP?",
                "options": [{"label": "Per key"}, {"label": "Per IP"}]}]}}),
    );
    flow.worker.reply(
        "read_agent_approval",
        json!({"id": "h0", "approvals": [{"id": "a1", "tool": "Bash",
            "input": {"command": "cargo test"}, "full": {"command": "cargo test --all"},
            "whole": true, "reason": null}]}),
    );
    flow.worker.reply(
        "answer_agent_question",
        json!({"id": "h1", "submitted": true}),
    );
    flow.worker.reply(
        "answer_agent_approval",
        json!({"id": "h0", "answered": true, "allow": true}),
    );
    app
}

#[test]
fn by_state_leaves_out_muted_agents_but_keeps_a_muted_approval() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    for i in 0..3 {
        let agent = &app.panes[i].agents[0];
        let key = app
            .teams
            .key(agent)
            .map(str::to_owned)
            .unwrap_or_else(|| live_key(agent.provider.as_str(), agent.pid, &agent.session_id));
        app.teams.muted.insert(key);
    }
    flow.key(&mut app, KeyCode::Char('U'));
    let screen = rendered(&mut app, 100, 24);
    // Agent 0 waits on an approval: it stays. The muted question and the muted worker go.
    assert!(screen.contains("Agent 0"), "{screen}");
    assert!(!screen.contains("Agent 1"), "{screen}");
    assert!(!screen.contains("Agent 2"), "{screen}");
    assert!(!screen.contains("WORKING"), "{screen}");
}

#[test]
fn by_state_lists_what_needs_you_first_and_back_returns_to_the_lists() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    flow.key(&mut app, KeyCode::Char('U'));
    let screen = rendered(&mut app, 100, 24);
    let needs = screen.find("NEEDS YOU").expect(&screen);
    let working = screen.find("WORKING").expect(&screen);
    assert!(needs < working, "{screen}");
    // The longest wait leads: the approval, updated first.
    assert!(
        screen.find("Agent 0").unwrap() < screen.find("Agent 1").unwrap(),
        "{screen}"
    );
    assert!(screen.contains("Per key or per IP?"), "{screen}");
    flow.key(&mut app, KeyCode::Char('U'));
    assert!(app.by_state.is_none());
}

/// The Chats model holding what the owner did with `waiting_app`'s agents:
/// the approval has a pull request, the question is settled with `+14 −2`,
/// the working one is snoozed.
fn lifecycle_chats(app: &App) -> crate::chat::ChatView {
    let mut frame = crate::chat::tests::fixture("sync.json")[0].clone();
    let key = |i: usize| {
        let agent = &app.panes[i].agents[0];
        app.teams
            .key(agent)
            .map(str::to_owned)
            .unwrap_or_else(|| live_key(agent.provider.as_str(), agent.pid, &agent.session_id))
    };
    let topic = |id: &str, i: usize, extra: Value| {
        let mut topic = json!({"created_ms": 1, "ephemeral": false, "group": "g1", "id": id,
            "kept": false, "manager": false, "master": false, "muted": false, "read": "0",
            "reload_pending": false, "state": "idle", "title": id,
            "conversation": vendetta_protocol::reference::conversation_hash(&key(i))});
        for (name, value) in extra.as_object().unwrap() {
            topic[name] = value.clone();
        }
        topic
    };
    let far = chrono::Utc::now().timestamp_millis() + 86_400_000;
    let master = frame["topics"][0].clone();
    frame["topics"] = json!([
        master,
        topic(
            "c0",
            0,
            json!({"git": {"added": 3, "removed": 1, "pr": {"number": 412, "state": "open"}}})
        ),
        topic(
            "c1",
            1,
            json!({"settled": {"at_ms": 5, "why": "manual"}, "git": {"added": 14, "removed": 2}})
        ),
        topic("c2", 2, json!({"snoozed_until_ms": far})),
    ]);
    frame["list"]["sections"][0]["rows"] = json!([
        {"band": "live", "depth": 0, "topic": "c0"},
        {"band": "live", "depth": 0, "topic": "c1"},
        {"band": "live", "depth": 0, "topic": "c2"},
    ]);
    crate::chat::tests::view(&[frame])
}

#[test]
fn by_state_folds_snoozed_and_settled_and_shows_git_on_the_right() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    for (i, pane) in app.panes.iter_mut().take(3).enumerate() {
        pane.agents[0].session_id = format!("session-{i}");
    }
    app.chats = Some(lifecycle_chats(&app));
    flow.key_with(&mut app, KeyCode::Char('U'), KeyModifiers::SHIFT);
    let screen = rendered(&mut app, 100, 24);
    // The approval stays under Needs you with its pull request.
    assert!(screen.contains("NEEDS YOU 1"), "{screen}");
    assert!(screen.contains("#412"), "{screen}");
    // Snoozed and Settled are one row each, their agents hidden.
    assert!(
        screen.contains("SNOOZED 1") && screen.contains("SETTLED 1"),
        "{screen}"
    );
    assert!(
        !screen.contains("Agent 1") && !screen.contains("Agent 2"),
        "{screen}"
    );
    assert!(!screen.contains("WORKING"), "{screen}");
    // Down to the Settled row and Enter opens it, showing the lines changed.
    flow.key(&mut app, KeyCode::Char('j'));
    flow.key(&mut app, KeyCode::Char('j'));
    flow.key(&mut app, KeyCode::Enter);
    let screen = rendered(&mut app, 100, 24);
    assert!(
        screen.contains("Agent 1") && screen.contains("+14 \u{2212}2"),
        "{screen}"
    );
    assert!(!screen.contains("Agent 2"), "{screen}");
    // Enter on the row again folds it; nothing was opened or sent.
    flow.key(&mut app, KeyCode::Enter);
    assert!(!rendered(&mut app, 100, 24).contains("Agent 1"));
    assert!(app.by_state.is_some());
}

#[test]
fn alt_period_on_a_by_state_row_opens_its_chats_actions_and_unsettles_it() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    for (i, pane) in app.panes.iter_mut().take(3).enumerate() {
        pane.agents[0].session_id = format!("session-{i}");
    }
    app.chats = Some(lifecycle_chats(&app));
    flow.key_with(&mut app, KeyCode::Char('U'), KeyModifiers::SHIFT);
    // Open Settled and move onto its agent.
    for _ in 0..2 {
        flow.key(&mut app, KeyCode::Char('j'));
    }
    flow.key(&mut app, KeyCode::Enter);
    flow.key(&mut app, KeyCode::Char('j'));
    flow.key_with(&mut app, KeyCode::Char('.'), KeyModifiers::ALT);
    let screen = rendered(&mut app, 100, 30);
    assert!(
        screen.contains("Unsettle") && screen.contains("Snooze…"),
        "{screen}"
    );
    // What needs the open chat is listed but does nothing: no digit moves.
    flow.key(&mut app, KeyCode::Char('1'));
    assert!(app.chats.as_ref().unwrap().overlay_open());
    // Down to Unsettle (after Change picture and Snooze) and Enter.
    flow.key(&mut app, KeyCode::Home);
    for _ in 0..10 {
        flow.key(&mut app, KeyCode::Down);
    }
    flow.key(&mut app, KeyCode::Enter);
    let pending = app.chats.as_ref().unwrap().pending_for_test("c1");
    assert!(
        pending.iter().any(|a| a == "unsettle"),
        "{pending:?}\n{}",
        rendered(&mut app, 100, 30)
    );
    assert!(app.by_state.is_some());
    // The same keys close the menu with Esc and leave the list as it was.
    flow.key_with(&mut app, KeyCode::Char('.'), KeyModifiers::ALT);
    flow.key(&mut app, KeyCode::Esc);
    assert!(!app.chats.as_ref().unwrap().overlay_open());
    assert!(app.by_state.is_some());
}

#[test]
fn space_peeks_at_a_question_and_a_number_answers_it() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    flow.key(&mut app, KeyCode::Char('U'));
    // The approval leads; move to the question.
    flow.key(&mut app, KeyCode::Char('j'));
    flow.key(&mut app, KeyCode::Char(' '));
    let screen = rendered(&mut app, 100, 24);
    assert!(
        screen.contains("1 Per key") && screen.contains("2 Per IP"),
        "{screen}"
    );
    flow.key(&mut app, KeyCode::Char('2'));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(
        flow.worker.calls_of("answer_agent_question"),
        vec![json!({"id": "h1", "question_id": "q1", "answers": [
            {"id": "i1", "selected_options": ["Per IP"]}], "cancel": false})]
    );
    assert!(app.notice.contains("Per IP"), "{}", app.notice);
}

#[test]
fn k_peeks_at_the_selected_approval_in_the_tree_and_escape_sends_nothing() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    app.select_position(0);
    let row = app
        .rows
        .iter()
        .position(|row| row.pane == Some(0) && row.kind != Kind::Session)
        .expect("a row for the approval");
    app.selected = row;
    flow.key_with(&mut app, KeyCode::Char('K'), KeyModifiers::SHIFT);
    let screen = rendered(&mut app, 100, 24);
    assert!(
        screen.contains("cargo test --all") && screen.contains("Allow once"),
        "{screen}"
    );
    flow.key(&mut app, KeyCode::Esc);
    assert!(matches!(app.mode, Mode::Normal));
    assert!(flow.worker.calls_of("answer_agent_approval").is_empty());
    // Asking a quiet agent says so and opens nothing.
    app.selected = app
        .rows
        .iter()
        .position(|row| row.pane == Some(2) && row.kind != Kind::Session)
        .unwrap();
    flow.key_with(&mut app, KeyCode::Char('K'), KeyModifiers::SHIFT);
    assert!(matches!(app.mode, Mode::Normal));
    assert!(app.notice.contains("asks nothing"), "{}", app.notice);
}

/// The approval agent 0 waits on, as the worker reads it next.
fn asks(flow: &Flow, tool: &str, full: Value, whole: bool) {
    flow.worker.reply(
        "read_agent_approval",
        json!({"id": "h0", "approvals": [{"id": "a1", "tool": tool, "input": {}, "full": full,
            "whole": whole, "reason": null}]}),
    );
}

#[test]
fn a_peek_answers_an_approval_only_once_all_of_it_was_on_screen() {
    let long = (1..=40)
        .map(|n| format!("step {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let edit = json!({"file_path": "/src/a.rs", "old_string": "a", "new_string": "b",
        "replace_all": "true"});
    for (tool, full, whole, shown, allowed) in [
        (
            "Edit",
            edit,
            true,
            vec!["/src/a.rs", "- a", "+ b", "replace_all: true"],
            true,
        ),
        (
            "Bash",
            json!({"command": long}),
            true,
            vec!["Not all of it fits here: open it to answer."],
            false,
        ),
        (
            "Bash",
            json!({"command": "ls…"}),
            false,
            vec![
                "Not all of this request is shown here",
                "Open it to answer.",
            ],
            false,
        ),
    ] {
        let flow = Flow::new();
        let mut app = waiting_app(&flow);
        asks(&flow, tool, full, whole);
        app.selected = app
            .rows
            .iter()
            .position(|row| row.pane == Some(0) && row.kind != Kind::Session)
            .unwrap();
        flow.key_with(&mut app, KeyCode::Char('K'), KeyModifiers::SHIFT);
        // A key before it was drawn answers nothing.
        flow.key(&mut app, KeyCode::Char('1'));
        assert!(flow.worker.calls_of("answer_agent_approval").is_empty());
        let screen = rendered(&mut app, 100, 24);
        for part in shown {
            assert!(screen.contains(part), "{part}: {screen}");
        }
        assert_eq!(screen.contains("Allow once"), allowed, "{screen}");
        flow.key(&mut app, KeyCode::Char('1'));
        let calls = flow.worker.calls_of("answer_agent_approval");
        assert_eq!(calls.len(), usize::from(allowed));
    }
}

/// Agent 0 waits on its own approval, which only its terminal answers, and on two subagents'.
fn subagents_ask(flow: &Flow) {
    let one = |id: &str, command: &str| {
        json!({"id": id, "tool": "Bash", "input": {"command": command},
            "full": {"command": command}, "whole": true, "reason": null})
    };
    let mut open = vec![one("a1", "make"), one("a2", "rm -rf out"), one("a3", "ls")];
    open[0]["terminal"] = json!(true);
    open[1]["agent"] = json!("Clean up");
    open[2]["agent"] = json!("Review");
    flow.worker.reply(
        "read_agent_approval",
        json!({"id": "h0", "approvals": open}),
    );
}

#[test]
fn a_peek_shows_one_subagents_approval_at_a_time_and_says_how_many_wait() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    subagents_ask(&flow);
    app.selected = app
        .rows
        .iter()
        .position(|row| row.pane == Some(0) && row.kind != Kind::Session)
        .unwrap();
    flow.key_with(&mut app, KeyCode::Char('K'), KeyModifiers::SHIFT);
    let screen = rendered(&mut app, 100, 24);
    for part in [
        "Approve Bash?",
        "Subagent: Clean up",
        "rm -rf out",
        "2 more approvals wait, 1 of them in its terminal.",
    ] {
        assert!(screen.contains(part), "{part}: {screen}");
    }
    flow.key(&mut app, KeyCode::Char('2'));
    assert_eq!(
        flow.worker.calls_of("answer_agent_approval"),
        vec![json!({"id": "h0", "approval_id": "a2", "allow": false})]
    );
    // Closed: a second press answers nothing unread.
    assert!(matches!(app.mode, Mode::Normal));
    assert!(
        app.notice
            .ends_with("2 more approvals wait, 1 of them in its terminal."),
        "{}",
        app.notice
    );
}

#[test]
fn b_lists_each_subagents_approval_and_leaves_the_terminals() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    subagents_ask(&flow);
    app.tags = app
        .rows
        .iter()
        .filter(|row| row.kind != Kind::Session && row.pane == Some(0))
        .map(|row| row.key.clone())
        .collect();
    flow.key_with(&mut app, KeyCode::Char('B'), KeyModifiers::SHIFT);
    let screen = rendered(&mut app, 100, 24);
    for part in [
        "Allow 2 approvals once",
        "Subagent “Clean up” wants to run rm -rf out",
        "Subagent “Review” wants to run ls",
        "Answer Agent 0's in its terminal.",
    ] {
        assert!(screen.contains(part), "{part}: {screen}");
    }
    flow.key(&mut app, KeyCode::Enter);
    let ids: Vec<Value> = flow
        .worker
        .calls_of("answer_agent_approval")
        .iter()
        .map(|call| call["approval_id"].clone())
        .collect();
    assert_eq!(ids, ["a2", "a3"]);
}

#[test]
fn b_leaves_out_an_approval_no_line_can_say() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    asks(
        &flow,
        "Edit",
        json!({"file_path": "/src/a.rs", "old_string": "a", "new_string": "b"}),
        true,
    );
    app.tags = app
        .rows
        .iter()
        .filter(|row| row.kind != Kind::Session && row.pane == Some(0))
        .map(|row| row.key.clone())
        .collect();
    flow.key_with(&mut app, KeyCode::Char('B'), KeyModifiers::SHIFT);
    assert!(matches!(app.mode, Mode::Normal));
    assert!(
        app.error.contains("Open Agent 0 to answer"),
        "{}",
        app.error
    );
}

#[test]
fn b_lists_the_tagged_approvals_and_enter_allows_each_once() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    // Nothing tagged: nothing to approve.
    flow.key_with(&mut app, KeyCode::Char('B'), KeyModifiers::SHIFT);
    assert!(app.error.contains("None of the selected"), "{}", app.error);
    app.tags = app
        .rows
        .iter()
        .filter(|row| row.kind != Kind::Session && matches!(row.pane, Some(0 | 2)))
        .map(|row| row.key.clone())
        .collect();
    flow.key_with(&mut app, KeyCode::Char('B'), KeyModifiers::SHIFT);
    let screen = rendered(&mut app, 100, 24);
    assert!(
        screen.contains("Allow 1 approval once") && screen.contains("cargo test --all"),
        "{screen}"
    );
    assert!(flow.worker.calls_of("answer_agent_approval").is_empty());
    flow.key(&mut app, KeyCode::Enter);
    assert_eq!(
        flow.worker.calls_of("answer_agent_approval"),
        vec![json!({"id": "h0", "approval_id": "a1", "allow": true})]
    );
    assert!(app.tags.is_empty());
    assert!(app.notice.contains("Allowed 1"), "{}", app.notice);
}

#[test]
fn tab_moves_between_the_by_state_groups_and_shift_tab_back() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    flow.key(&mut app, KeyCode::Char('U'));
    let selected = |app: &App| app.by_state.as_ref().unwrap().selected.clone();
    assert_eq!(selected(&app), "p0");
    flow.key(&mut app, KeyCode::Tab);
    assert_eq!(selected(&app), "p2", "Working follows Needs you");
    flow.key_with(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(selected(&app), "p0");
}

#[test]
fn a_sandbox_agent_is_found_by_its_process_key_not_its_handle() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    let handle = crate::sandboxes_ui::handle("sandbox:one");
    app.unplaced.push(vendetta_protocol::agent::Agent {
        pid: handle,
        state: State::Input,
        question_pending: true,
        ..app.panes[1].agents[0].clone()
    });
    app.teams.sandboxes.insert(
        handle,
        crate::sandboxes_ui::SandboxAgent {
            process_key: "sandbox:one".into(),
            ..Default::default()
        },
    );
    flow.worker.reply(
        "list_agents",
        json!({"agents": [{"id": "s1", "provider": "codex", "pid": 0,
            "process_key": "sandbox:one", "sandbox": {"name": "box", "project": "p"}}]}),
    );
    flow.worker.reply(
        "read_agent_question",
        json!({"id": "s1", "question_pending": true, "images_supported": false,
            "question": {"id": "q9", "questions": [{"id": "i9", "question": "Go?",
                "options": [{"label": "Yes"}]}]}}),
    );
    let agent = app.unplaced[0].clone();
    app.peek(&agent, flow.terminals.socket());
    assert!(matches!(app.mode, Mode::Peek(_)), "{}", app.error);
}

#[test]
fn enter_on_a_by_state_agent_the_tree_hides_opens_nothing() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    flow.key(&mut app, KeyCode::Char('U'));
    app.query = "no such agent".into();
    app.rebuild();
    let before = app.selected;
    flow.key(&mut app, KeyCode::Enter);
    assert!(app.error.contains("hidden"), "{}", app.error);
    assert_eq!(app.selected, before);
}

#[test]
fn a_modified_digit_answers_nothing_in_a_peek() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    flow.key(&mut app, KeyCode::Char('U'));
    flow.key(&mut app, KeyCode::Char('j'));
    flow.key(&mut app, KeyCode::Char(' '));
    flow.key_with(&mut app, KeyCode::Char('1'), KeyModifiers::ALT);
    assert!(matches!(app.mode, Mode::Peek(_)));
    assert!(flow.worker.calls_of("answer_agent_question").is_empty());
}

#[test]
fn a_by_state_row_with_no_detail_has_no_dangling_separator() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    app.panes[2].agents[0].detail.clear();
    flow.key(&mut app, KeyCode::Char('U'));
    let screen = rendered(&mut app, 60, 20);
    assert!(
        !screen.contains("· \n") && !screen.lines().any(|l| l.trim_end().ends_with('·')),
        "{screen}"
    );
    // A long project name is cut to the row.
    app.panes[2].session_name = "x".repeat(80);
    let screen = rendered(&mut app, 40, 20);
    assert!(screen.lines().all(|l| l.chars().count() <= 40), "{screen}");
}

#[test]
fn a_row_with_no_known_time_waits_for_nothing_and_lists_after_the_others() {
    let flow = Flow::new();
    let mut app = waiting_app(&flow);
    // The approval, listed first by its wait, has none known.
    app.panes[0].agents[0].updated_ms = 0;
    let now = chrono::Utc::now().timestamp_millis();
    app.panes[1].agents[0].updated_ms = now - 60_000;
    app.panes[2].agents[0].updated_ms = now - 120_000;
    flow.key_with(&mut app, KeyCode::Char('U'), KeyModifiers::SHIFT);
    let screen = rendered(&mut app, 100, 24);
    assert!(!screen.contains("20806d"), "{screen}");
    assert!(
        screen.find("Agent 1").unwrap() < screen.find("Agent 0").unwrap(),
        "{screen}"
    );
}

#[test]
fn the_right_column_never_ends_in_spaces() {
    let git = TopicGit {
        added: 3,
        removed: 1,
        pr: None,
    };
    // Git alone: no wait to separate it from.
    assert_eq!(
        super::states::right_column(0, Some(&git), 1_000_000),
        ("+3 \u{2212}1".into(), String::new())
    );
    let (git_text, waited) = super::states::right_column(1_000, Some(&git), 301_000);
    assert_eq!(
        (git_text.as_str(), waited.as_str()),
        ("+3 \u{2212}1  ", "5m")
    );
    assert_eq!(
        super::states::right_column(0, None, 5),
        (String::new(), String::new())
    );
}

#[test]
fn a_two_line_row_selected_in_a_list_of_no_or_one_line_does_not_panic() {
    for height in [3, 4, 5] {
        let flow = Flow::new();
        let mut app = waiting_app(&flow);
        flow.key_with(&mut app, KeyCode::Char('U'), KeyModifiers::SHIFT);
        for _ in 0..3 {
            let screen = rendered(&mut app, 100, height);
            assert!(screen.contains("By state"), "{screen}");
            flow.key(&mut app, KeyCode::Char('j'));
        }
        flow.key_with(&mut app, KeyCode::Char('.'), KeyModifiers::ALT);
        rendered(&mut app, 100, height);
    }
}
