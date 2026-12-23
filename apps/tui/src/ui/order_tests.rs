//! The steady order and pinning: the worker's list order as given, and what
//! the list does not hold placed among it.
use super::flow_tests::Flow;
use super::tests::{archived, rendered, row_of, team_fixture, tracked_panes, tree};
use super::*;
use crate::terminal::tests::panes;
use serde_json::json;

/// One project of five single-pane tabs, agents A–E (pids 501–505, created
/// 1–5), and an exited conversation; D declared, E pinned; the worker's list
/// in an order no sort of the chooser's makes.
fn steady_fixture(layout: crate::chooser_layout::Layout) -> App {
    let mut app = App::new(Config {
        view: View::All,
        icons: vendetta_ui_common::icons::Icons::Text,
        layout,
        ..Config::default()
    });
    assert!(app.config.sort == Sort::Steady, "the default sort");
    app.icons = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    app.server = "/tmp/vendetta-test,100,1000".into();
    let base = tracked_panes().remove(0);
    let mut listed = Vec::new();
    for (index, title) in ["A", "B", "C", "D", "E"].into_iter().enumerate() {
        let pid = 501 + index as u32;
        let mut pane = base.clone();
        pane.window = format!("@{index}");
        pane.window_index = index as u32;
        pane.window_name = format!("tab {index}");
        pane.window_active = index == 0;
        pane.id = format!("%{pid}");
        pane.pid = pid;
        pane.agents[0].pid = pid;
        pane.agents[0].title = title.into();
        pane.agents[0].state = State::Idle;
        app.panes.push(pane);
        let mut value = json!({"provider": "codex", "pid": pid, "title": title,
            "conversation_key": format!("k-{pid}"), "created_ms": index + 1});
        if title == "D" {
            value["declared"] = json!({"folder": "/tmp/project", "id": "d"});
        }
        listed.push(value);
    }
    let mut exited = archived(&panes()[0]);
    exited.title = "Old".into();
    exited.tab = "9: old".into();
    app.history.push(exited);
    app.teams = Teams::listed(&listed, &[]);
    let exited = app.conversation(&app.history[0]);
    app.teams.order.list = list(&[(
        "project",
        &["k-503", "k-505", "k-501", &exited, "k-502", "k-504"],
    )]);
    app.teams.order.agents = vec!["k-505".into()];
    app.rebuild();
    app
}

/// A list order of `sections`, each a project's top-level rows by key.
fn list(sections: &[(&str, &[&str])]) -> vendetta_protocol::rpc::teams::ListOrder {
    serde_json::from_value(json!({"sections": sections
        .iter()
        .map(|(project, keys)| json!({"project": project, "rows": keys
            .iter()
            .map(|key| json!({"key": key, "depth": 0, "band": "live"}))
            .collect::<Vec<_>>()}))
        .collect::<Vec<_>>()}))
    .unwrap()
}

/// The titles of the project's rows beneath its header, in order.
fn agent_titles(app: &App) -> Vec<String> {
    let header = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Session && row.label == "project")
        .expect("the project's header");
    app.rows[header + 1..]
        .iter()
        .take_while(|row| row.kind != Kind::Session)
        .map(|row| {
            if row.archive.is_some() {
                "exited".to_owned()
            } else {
                row_agents(row, &app.panes, &app.unplaced)
                    .map(|agent| agent.title.clone())
                    .collect()
            }
        })
        .collect()
}

#[test]
fn a_projects_agents_show_the_workers_list_as_given() {
    for layout in [
        crate::chooser_layout::Layout::tree(),
        crate::chooser_layout::Layout::default(),
    ] {
        let mut app = steady_fixture(layout);
        if app.projects_view() {
            app.selected = row_of(&app, "project");
            app.branch(true);
        }
        assert_eq!(agent_titles(&app), ["C", "E", "A", "exited", "B", "D"]);
        // Nothing an agent does moves it: a reply, a state, activity.
        for pane in &mut app.panes {
            pane.activity += 100;
        }
        app.panes[0].agents[0].state = State::Running;
        app.panes[0].agents[0].updated_ms = 9_999;
        app.panes[1].agents[0].state = State::Approval;
        app.rebuild();
        assert_eq!(agent_titles(&app), ["C", "E", "A", "exited", "B", "D"]);
        // One the list does not hold goes by its group: the declared D
        // before the first live row, as no pinned row is above it.
        let exited = app.conversation(&app.history[0]);
        app.teams.order.list = list(&[("project", &["k-503", "k-505", "k-501", &exited, "k-502"])]);
        app.rebuild();
        assert_eq!(agent_titles(&app), ["D", "C", "E", "A", "exited", "B"]);
    }
}

#[test]
fn members_follow_the_list_beneath_their_manager_and_a_pin_lifts_one_at_once() {
    let mut app = team_fixture();
    let lead = row_of(&app, "Lead");
    let section = app.rows[..lead]
        .iter()
        .rev()
        .find(|row| row.kind == Kind::Session)
        .map(|row| row.label.clone())
        .unwrap();
    let row = |key: &str, depth: u32| json!({"key": key, "depth": depth, "band": "live"});
    app.teams.order.list = serde_json::from_value(json!({"sections": [{"project": section,
        "rows": [row("k-200", 0), row("k-202", 1), row("k-201", 1)]}]}))
    .unwrap();
    app.rebuild();
    let beneath = |app: &App| -> Vec<String> {
        let lead = row_of(app, "Lead");
        app.rows[lead + 1..]
            .iter()
            .take_while(|row| row.parent.as_ref() == Some(&app.rows[lead].key))
            .map(|row| row.label.clone())
            .collect()
    };
    let titles = beneath(&app);
    assert!(titles.len() == 2, "{titles:?}");
    assert!(titles[0].contains("Fix B"), "{titles:?}");
    // Pinning shows at once: the pinned member first among its siblings.
    app.teams
        .order
        .pin_now(&vendetta_protocol::rpc::teams::SetPin {
            agent: Some("k-201".into()),
            pinned: true,
            ..Default::default()
        });
    app.rebuild();
    let titles = beneath(&app);
    assert!(titles[0].contains("Fix A"), "{titles:?}");
    assert!(app.teams.order.agent_pinned("k-201"));
}

#[test]
fn projects_follow_the_list_then_pinned_and_named_ones_it_lacks() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Sessions,
        ..tree()
    });
    let mut fixture = tracked_panes();
    let mut listed = Vec::new();
    let mut keys = Vec::new();
    for (i, name) in ["alpha", "beta", "gamma"].into_iter().enumerate() {
        fixture[i].session = format!("${i}");
        fixture[i].session_name = name.into();
        fixture[i].window = format!("@{i}");
        // Activity no longer orders them.
        fixture[i].activity = 10 - i as u64;
        let pid = fixture[i].pid;
        keys.push(format!("k-{pid}"));
        listed.push(json!({"provider": "codex", "pid": pid,
            "conversation_key": format!("k-{pid}"), "created_ms": 100 * (i + 1)}));
    }
    app.panes = fixture;
    app.teams = Teams::listed(&listed, &[]);
    // Neither by name, nor newest, nor activity: as the worker lists them.
    app.teams.order.list = list(&[
        ("beta", &[&keys[1]]),
        ("alpha", &[&keys[0]]),
        ("gamma", &[&keys[2]]),
    ]);
    app.rebuild();
    let headers = |app: &App| -> Vec<String> {
        app.rows
            .iter()
            .filter(|row| row.kind == Kind::Session)
            .map(|row| row.label.clone())
            .collect()
    };
    assert_eq!(headers(&app), ["beta", "alpha", "gamma"]);
    // A pin's mark shows on the project's row.
    app.teams.order.projects = vec!["alpha".into()];
    let pin = app.icons.get(Icon::Pinned).to_owned();
    let screen = rendered(&mut app, 120, 30);
    let line = |name: &str| {
        screen
            .lines()
            .find(|line| line.contains(name))
            .unwrap_or_else(|| panic!("no {name} in {screen}"))
            .to_owned()
    };
    assert!(line("alpha").contains(&pin), "{screen}");
    assert!(!line("gamma").contains(&pin), "{screen}");
    // Projects the list lacks: a pinned one before those it holds, the rest
    // after them by name.
    app.teams.order.list = list(&[("gamma", &[&keys[2]])]);
    app.teams.order.projects = vec!["beta".into()];
    app.rebuild();
    assert_eq!(headers(&app), ["beta", "gamma", "alpha"]);
}

#[test]
fn o_cycles_steady_activity_name_status_and_back() {
    let flow = Flow::new();
    let mut app = App::new(tree());
    let mut seen = vec![];
    for _ in 0..4 {
        flow.key(&mut app, KeyCode::Char('O'));
        seen.push(match app.config.sort {
            Sort::Steady => "steady",
            Sort::Activity => "activity",
            Sort::Name => "name",
            Sort::Status => "status",
        });
    }
    assert_eq!(seen, ["activity", "name", "status", "steady"]);
}

/// Waits for the pin in flight to come back.
fn settle_pin(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.pinning.is_some() {
        assert!(std::time::Instant::now() < deadline, "{}", app.error);
        app.poll_pin();
        std::thread::yield_now();
    }
}

#[test]
fn star_pins_and_unpins_the_selected_agent_and_project_through_the_worker() {
    let flow = Flow::new();
    let mut app = team_fixture();
    let pin = app.icons.get(Icon::Pinned).to_owned();
    // An agent: pinned, its mark shown, and the worker's list after it shown
    // as given.
    flow.worker
        .reply("set_pin", json!({"agents": ["k-202"], "projects": []}));
    flow.worker.reply(
        "list_order",
        json!({"sections": [{"project": "other", "rows": [{"key": "k-202", "depth": 0, "band": "pinned"}]}]}),
    );
    app.selected = row_of(&app, "Fix B");
    flow.key(&mut app, KeyCode::Char('*'));
    settle_pin(&mut app);
    assert!(app.error.is_empty(), "{}", app.error);
    assert_eq!(
        flow.worker.calls_of("set_pin"),
        vec![json!({"agent": "k-202", "pinned": true})]
    );
    assert_eq!(app.notice, "Pinned Fix B.");
    assert_eq!(app.teams.order.list.sections[0].rows[0].key, "k-202");
    let screen = rendered(&mut app, 120, 30);
    let line = |screen: &str, name: &str| {
        screen
            .lines()
            .find(|line| line.contains(name))
            .unwrap_or_else(|| panic!("no {name} in {screen}"))
            .to_owned()
    };
    assert!(line(&screen, "0: Fix B").contains(&pin), "{screen}");
    assert!(!line(&screen, "[Manager] Lead").contains(&pin), "{screen}");
    // Again: unpinned.
    flow.worker
        .reply("set_pin", json!({"agents": [], "projects": []}));
    app.selected = row_of(&app, "Fix B");
    flow.key(&mut app, KeyCode::Char('*'));
    settle_pin(&mut app);
    assert_eq!(
        flow.worker.calls_of("set_pin")[1],
        json!({"agent": "k-202", "pinned": false})
    );
    assert!(app.teams.order.agents.is_empty());
    // A project, by its name.
    flow.worker
        .reply("set_pin", json!({"agents": [], "projects": ["other"]}));
    app.selected = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Session && row.label == "other")
        .unwrap();
    flow.key(&mut app, KeyCode::Char('*'));
    settle_pin(&mut app);
    assert_eq!(
        flow.worker.calls_of("set_pin")[2],
        json!({"project": "other", "pinned": true})
    );
    assert_eq!(app.teams.order.projects, ["other"]);
    // The worker's refusal is said; what showed before it comes back.
    flow.worker
        .answer("set_pin", |_| Err("too many pins".into()));
    app.selected = row_of(&app, "Lead");
    flow.key(&mut app, KeyCode::Char('*'));
    settle_pin(&mut app);
    assert!(app.error.contains("too many pins"), "{}", app.error);
    assert_eq!(app.teams.order.projects, ["other"]);
    assert!(!app.teams.order.agent_pinned("k-200"));
}

#[test]
fn star_on_the_master_or_chats_says_they_are_always_first() {
    let flow = Flow::new();
    let mut app = App::new(tree());
    app.panes = tracked_panes();
    app.panes[0].session_name = vendetta_protocol::CHATS.into();
    app.rebuild();
    app.selected = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Session && row.label == vendetta_protocol::CHATS)
        .unwrap();
    flow.key(&mut app, KeyCode::Char('*'));
    assert!(app.error.contains("always first"), "{}", app.error);
    assert!(app.pinning.is_none());
    assert!(flow.worker.calls_of("set_pin").is_empty());
}

#[test]
fn a_pin_answered_while_hints_show_moves_no_row_until_they_are_gone() {
    let flow = Flow::new();
    let mut app = team_fixture();
    app.teams.order.list = list(&[("other", &["k-202"])]);
    app.rebuild();
    let shown = |app: &App| -> Vec<String> { app.rows.iter().map(|r| r.key.clone()).collect() };
    let project = |app: &App, name: &str| {
        let mut rows = app.rows.iter();
        rows.position(|row| row.kind == Kind::Session && row.label == name)
            .unwrap()
    };
    let headers = |app: &App| -> Vec<String> {
        let rows = app.rows.iter().filter(|row| row.kind == Kind::Session);
        rows.map(|row| row.label.clone()).collect()
    };
    let last = headers(&app).pop().unwrap();
    // The worker refuses the pin, which puts back what showed before it.
    for refused in [false, true] {
        app.teams.order.projects.clear();
        app.rebuild();
        let unpinned = headers(&app);
        if refused {
            flow.worker
                .answer("set_pin", |_| Err("too many pins".into()));
        } else {
            let pinned = unpinned.clone();
            // Another chooser pinned the rest meanwhile.
            flow.worker
                .reply("set_pin", json!({"agents": [], "projects": pinned}));
        }
        app.selected = project(&app, &last);
        flow.key(&mut app, KeyCode::Char('*'));
        app.begin_jump(String::new());
        let before = shown(&app);
        settle_pin(&mut app);
        assert_eq!(shown(&app), before, "refused: {refused}");
        flow.key(&mut app, KeyCode::Esc);
        app.settle_rows();
        assert_eq!(headers(&app), unpinned, "refused: {refused}");
        assert_ne!(shown(&app), before, "refused: {refused}");
        app.error.clear();
    }
}
