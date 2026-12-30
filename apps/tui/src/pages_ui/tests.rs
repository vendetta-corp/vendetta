//! Tests for the chooser pages view, secrets requests, and actions.

use super::*;
use crate::keys::Keys;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use std::time::Duration;
use vendetta_kit::ui::Page;
use vendetta_protocol::secrets::Scope;

type Log = Arc<Mutex<Vec<(String, Value)>>>;

fn agents() -> Value {
    json!({"agents": [
        {"id": "a1", "process_key": "p:ask", "pid": 100, "state": "input"},
        {"id": "a2", "process_key": "p:one", "pid": 100, "state": "running",
            "title": "Second", "project": "app", "updated_ms": 2},
    ]})
}

/// A screen fed by hand, its calls recorded, on the dashboard-shaped page.
fn screen() -> (Screen, mpsc::SyncSender<Read>, Log) {
    screen_with(json!({}))
}

/// The same, the worker answering with `more` too.
fn screen_with(more: Value) -> (Screen, mpsc::SyncSender<Read>, Log) {
    let (sender, results) = mpsc::sync_channel(8);
    let (refresh, _requests) = mpsc::sync_channel(8);
    let log: Log = Arc::default();
    let mut held = agents();
    let held_too = held.as_object_mut().unwrap();
    held_too.extend(more.as_object().unwrap().clone());
    let mut screen = Screen::with(results, refresh, Worker::Log(log.clone(), held), false);
    sender
        .send(Read {
            contributions: Some(json!({"version": 1, "contributions": [
                {"plugin": "dashboard", "id": "overview", "slot": "nav", "label": "Overview",
                    "badge": 1, "home": true, "on": {"page": "overview"}},
                {"plugin": "diff", "id": "diff", "slot": "nav", "label": "Diff", "on": {"page": "changes"}},
                {"plugin": "dashboard", "id": "menu", "slot": "chat_menu", "label": "Pin",
                    "on": {"action": "pin"}},
            ]})),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    // The home page is asked for.
    assert_eq!(
        *screen.wanted.lock().unwrap(),
        Some(Shown {
            plugin: "dashboard".into(),
            page: "overview".into()
        })
    );
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "dashboard".into(),
                    page: "overview".into(),
                },
                Ok(Some(crate::plugin_page::tests::dashboard())),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    (screen, sender, log)
}

fn icons() -> IconSet {
    IconSet::detect(vendetta_ui_common::icons::Icons::Text)
}

fn draw(screen: &Screen, width: u16, height: u16) -> String {
    crate::test_support::screen(width, height, |frame| {
        screen.draw(frame, &Keys::default(), &icons(), None)
    })
}

fn press(screen: &mut Screen, code: KeyCode) -> Outcome {
    screen.key(
        KeyEvent::new(code, KeyModifiers::empty()),
        &Keys::default(),
        &icons(),
    )
}

fn wait(log: &Log, method: &str) -> Value {
    for _ in 0..200 {
        if let Some((_, params)) = log.lock().unwrap().iter().find(|(m, _)| m == method) {
            return params.clone();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{method} was never called: {:?}", log.lock().unwrap());
}

/// Polls until `done` holds.
fn until(screen: &mut Screen, done: impl Fn(&Screen) -> bool) {
    for _ in 0..200 {
        screen.poll();
        if done(screen) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("never settled");
}

#[test]
fn the_overview_is_the_home_page_with_the_other_nav_pages_as_tabs() {
    let (mut screen, _sender, _log) = screen();
    let shown = draw(&screen, 140, 30);
    // The nav entries, the home one first, with its badge.
    assert!(
        shown.contains("Overview 1") && shown.contains("Diff"),
        "{shown}"
    );
    assert!(
        shown.contains("Needs you 1") && shown.contains("First worker"),
        "{shown}"
    );
    // Tab opens the next page, Shift+Tab goes back.
    press(&mut screen, KeyCode::Tab);
    assert_eq!(
        screen
            .wanted
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.plugin.clone()),
        Some("diff".into())
    );
    assert!(draw(&screen, 140, 30).contains("Reading the page"));
    press(&mut screen, KeyCode::BackTab);
    assert_eq!(
        screen
            .wanted
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.page.clone()),
        Some("overview".into())
    );
}

#[test]
fn a_card_opens_its_pane_and_takes_the_trees_actions() {
    let (mut screen, _sender, _log) = screen();
    draw(&screen, 140, 30);
    // The page opens on its first card; Right is the next lane's.
    screen.settle();
    assert_eq!(screen.focus().as_deref(), Some("agent:ask"));
    press(&mut screen, KeyCode::Right);
    assert_eq!(screen.focus().as_deref(), Some("agent:one"));
    let Outcome::Open(Entry::Agent {
        pid, pane, exited, ..
    }) = press(&mut screen, KeyCode::Enter)
    else {
        panic!("Enter did not open the card");
    };
    assert_eq!((pid, pane.as_str(), exited), (100, "%one", false));
    assert!(matches!(
        press(&mut screen, KeyCode::Char('S')),
        Outcome::Act(Action::Stop, Entry::Agent { .. })
    ));
    // The New agent button opens the launch dialog.
    screen.view.as_mut().unwrap().focus = Some("new".into());
    assert!(matches!(
        press(&mut screen, KeyCode::Enter),
        Outcome::NewAgent {
            project: None,
            draft: None
        }
    ));
    // A notice opens its schedule.
    screen.view.as_mut().unwrap().focus = Some("notice:a".into());
    assert!(matches!(
        press(&mut screen, KeyCode::Enter),
        Outcome::Open(Entry::Schedule(id)) if id == "nightly"
    ));
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Close));
}

#[test]
fn a_question_is_answered_on_its_card_by_number_once() {
    let (mut screen, _sender, log) = screen();
    draw(&screen, 140, 30);
    screen.settle();
    assert_eq!(screen.focus().as_deref(), Some("agent:ask"));
    until(&mut screen, |screen| screen.answers.is_some());
    let shown = draw(&screen, 140, 30);
    assert!(shown.contains("1 Yes") && shown.contains("2 No"), "{shown}");
    assert_eq!(wait(&log, "read_agent_question"), json!({"id": "a1"}));
    press(&mut screen, KeyCode::Char('2'));
    assert_eq!(
        wait(&log, "answer_agent_question"),
        json!({"id": "a1", "question_id": "q1",
            "answers": [{"id": "i1", "selected_options": ["No"]}]})
    );
    until(&mut screen, |screen| !screen.answered.is_empty());
    // Answered here, the card leaves its lane until the page moves it on.
    let shown = draw(&screen, 140, 30);
    assert!(
        shown.contains("Nothing needs you") && shown.contains("Needs you 0"),
        "{shown}"
    );
    assert!(shown.contains("Answered Ask me: No."), "{shown}");
}

#[test]
fn an_approval_is_approved_or_denied_on_its_card() {
    let (mut screen, sender, log) = screen();
    let mut page = crate::plugin_page::tests::dashboard();
    page.nodes.get_mut("agent:ask").unwrap()["agent"]["state"] = json!("approval");
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "dashboard".into(),
                    page: "overview".into(),
                },
                Ok(Some(page)),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    draw(&screen, 140, 30);
    screen.settle();
    until(&mut screen, |screen| screen.answers.is_some());
    assert!(draw(&screen, 140, 30).contains("1 Approve Bash"));
    press(&mut screen, KeyCode::Char('1'));
    assert_eq!(
        wait(&log, "answer_agent_approval"),
        json!({"id": "a1", "approval_id": "a1", "allow": true})
    );
}

#[test]
fn a_plugin_action_is_called_with_its_node_and_a_filter_picks_options() {
    let (mut screen, sender, log) = screen();
    let mut page = crate::plugin_page::tests::dashboard();
    page.nodes.get_mut("agent:one").unwrap()["actions"] = json!([
        {"label": "Show team", "on": {"filter": {"project": ["web"]}}},
        {"label": "Pin", "on": {"action": "pin"}},
    ]);
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "dashboard".into(),
                    page: "overview".into(),
                },
                Ok(Some(page)),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    draw(&screen, 140, 30);
    screen.view.as_mut().unwrap().focus = Some("agent:one".into());
    // The menu ends with the plugin's actions.
    press(&mut screen, KeyCode::Char('a'));
    let labels: Vec<String> = screen
        .menu
        .as_ref()
        .unwrap()
        .items
        .iter()
        .map(|(_, label, _)| label.clone())
        .collect();
    assert_eq!(labels.last().map(String::as_str), Some("Pin"));
    screen.menu.as_mut().unwrap().selected = labels.len() - 1;
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        wait(&log, "ui_call"),
        json!({"plugin": "dashboard", "page": "overview", "node": "agent:one", "item": 1})
    );
    // Before the card's own, the plugins' chat menu items, called with its chat.
    press(&mut screen, KeyCode::Char('a'));
    let menu = screen.menu.as_ref().unwrap();
    let chat = menu
        .items
        .iter()
        .position(|(item, _, _)| matches!(item, Item::Chat(_)))
        .unwrap();
    assert_eq!(menu.items[chat].1, "Pin");
    assert!(matches!(menu.items[chat + 1].0, Item::Plugin(..)));
    screen.menu.as_mut().unwrap().selected = chat;
    log.lock().unwrap().clear();
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        wait(&log, "ui_call"),
        json!({"plugin": "dashboard", "node": "menu", "context": {"conversation_key": "c:one"}})
    );
    until(&mut screen, |screen| screen.status.is_some());
    assert_eq!(screen.status, Some(("Done".into(), false)));
    // Show team narrows the page by its facets.
    press(&mut screen, KeyCode::Char('a'));
    let at = labels.len() - 2;
    screen.menu.as_mut().unwrap().selected = at;
    press(&mut screen, KeyCode::Enter);
    let view = screen.view.as_ref().unwrap();
    assert_eq!(view.filter.facets["project"], ["web"]);
    // The filter list toggles an option.
    press(&mut screen, KeyCode::Char('f'));
    assert!(screen.filtering.is_some());
    assert!(draw(&screen, 140, 30).contains("[x] web"));
    press(&mut screen, KeyCode::Down);
    press(&mut screen, KeyCode::Enter);
    let view = screen.view.as_ref().unwrap();
    assert_eq!(view.filter.facets["project"], ["web", "api"]);
    press(&mut screen, KeyCode::Esc);
    assert!(screen.filtering.is_none());
}

#[test]
fn search_types_into_the_page_and_esc_clears_it_before_leaving() {
    let (mut screen, _sender, _log) = screen();
    draw(&screen, 140, 30);
    press(&mut screen, KeyCode::Char('/'));
    for character in "second".chars() {
        press(&mut screen, KeyCode::Char(character));
    }
    press(&mut screen, KeyCode::Enter);
    let shown = draw(&screen, 140, 30);
    assert!(
        shown.contains("Second worker") && !shown.contains("First worker"),
        "{shown}"
    );
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Stay));
    assert!(draw(&screen, 140, 30).contains("First worker"));
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Close));
}

#[test]
fn the_home_page_opens_once_its_plugin_comes_unless_a_key_was_pressed() {
    let diff = json!({"plugin": "diff", "id": "diff", "slot": "nav", "label": "Diff",
        "on": {"page": "changes"}});
    let overview = json!({"plugin": "dashboard", "id": "overview", "slot": "nav",
        "label": "Overview", "home": true, "on": {"page": "overview"}});
    let shown = |screen: &Screen| screen.shown.as_ref().unwrap().page.clone();
    for pressed in [false, true] {
        let (sender, results) = mpsc::sync_channel(8);
        let (refresh, _requests) = mpsc::sync_channel(8);
        let mut screen = Screen::with(
            results,
            refresh,
            Worker::Log(Log::default(), agents()),
            false,
        );
        let offer = |screen: &mut Screen, pages: Value| {
            let contributions = Some(json!({"version": 1, "contributions": pages}));
            sender
                .send(Read {
                    contributions,
                    ..Read::default()
                })
                .unwrap();
            screen.poll();
        };
        offer(&mut screen, json!([diff]));
        assert_eq!(shown(&screen), "changes", "the first there is");
        if pressed {
            press(&mut screen, KeyCode::Down);
        }
        offer(&mut screen, json!([diff, overview]));
        assert_eq!(shown(&screen), if pressed { "changes" } else { "overview" });
        // It came: another listing moves nothing.
        press(&mut screen, KeyCode::Tab);
        let moved = shown(&screen);
        offer(&mut screen, json!([diff, overview]));
        assert_eq!(shown(&screen), moved);
    }
}

#[test]
fn a_page_that_goes_away_says_so_and_none_offered_says_how() {
    let (mut screen, sender, _log) = screen();
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "dashboard".into(),
                    page: "overview".into(),
                },
                Ok(None),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    assert!(draw(&screen, 140, 30).contains("no longer offered"));
    sender
        .send(Read {
            contributions: Some(json!({"version": 1, "contributions": []})),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    assert!(draw(&screen, 140, 30).contains("turn on [plugins.dashboard]"));
}

#[test]
fn patches_apply_to_the_page_held_and_a_gone_page_reads_as_none() {
    let held = crate::plugin_page::tests::dashboard();
    let reply = json!({"rev": 3, "patches": [
        {"rev": 2, "set": {"agent:two": null}},
        {"rev": 3, "set": {"head": {"kind": "header", "title": "Changed"}}, "title": "New"},
    ]});
    let page = page_from(Ok(reply), Some(&held)).unwrap().unwrap();
    assert_eq!(page.rev, 3);
    assert!(!page.nodes.contains_key("agent:two"));
    assert_eq!(page.nodes["head"]["title"], "Changed");
    assert_eq!(page.title, "New");
    let whole = page_from(
        Ok(json!({"rev": 9, "title": "T", "root": "r", "nodes": {"r": {"kind": "text"}}})),
        Some(&held),
    )
    .unwrap()
    .unwrap();
    assert_eq!((whole.rev, whole.root.as_str()), (9, "r"));
    assert!(
        page_from(Err("ui_page_unknown".into()), None)
            .unwrap()
            .is_none()
    );
    assert!(page_from(Err("broken".into()), None).is_err());
}

#[test]
fn the_menu_offers_interrupt_only_while_it_runs_and_ended_ones_restore() {
    let running = menu_items("running");
    assert!(
        running
            .iter()
            .any(|(action, _, on)| *action == Action::Interrupt && *on)
    );
    assert!(
        running
            .iter()
            .any(|(action, _, on)| *action == Action::Pin && *on)
    );
    assert!(
        running
            .iter()
            .any(|(action, _, on)| *action == Action::Restart && *on)
    );
    let idle = menu_items("idle");
    assert!(
        idle.iter()
            .any(|(action, _, on)| *action == Action::Interrupt && !*on)
    );
    let ended = menu_items("exited");
    assert!(
        ended
            .iter()
            .any(|(action, label, on)| *action == Action::Confirm
                && *on
                && *label == "Restore its conversation")
    );
    assert!(
        ended
            .iter()
            .any(|(action, _, on)| *action == Action::Prompt && !*on)
    );
    assert!(
        ended
            .iter()
            .any(|(action, _, on)| *action == Action::Pin && !*on)
    );

    // Persisted stale facets (e.g. retired `level`) are pruned once a page arrives.
    let page: Page = serde_json::from_value(json!({
        "rev": 1,
        "title": "Overview",
        "root": "top",
        "nodes": {
            "top": {"kind": "stack", "children": ["filters", "lane"]},
            "filters": {"kind": "filter_bar", "facets": [
                {"id": "muted", "label": "Hide muted", "style": "toggle", "options": [{"value": "show", "label": "Show muted"}]}
            ]},
            "lane": {"kind": "lane", "children": ["agent:a"]},
            "agent:a": {"kind": "agent", "agent": {"title": "Alpha", "state": "idle"}, "facets": {"muted": ["show"]}}
        }
    }))
    .unwrap();
    let stale = Filter {
        facets: [("level".to_owned(), vec!["top".to_owned()])].into(),
        query: String::new(),
    };
    let view = crate::plugin_page::View::new(page, stale);
    assert!(view.filter.facets.is_empty());
    assert!(!view.hidden.contains("agent:a"));
}

#[test]
fn marks_on_a_diff_are_picked_written_and_sent_to_its_agent_as_the_apps_send_them() {
    let page = crate::plugin_page::tests::change();
    let mut agents = agents();
    agents["agents"][1]["conversation_key"] = json!("c:one");
    agents["agents"][1]["title"] = json!("Login fixer");
    agents["page"] = serde_json::to_value(&page).unwrap();
    let (sender, results) = mpsc::sync_channel(8);
    let (refresh, _requests) = mpsc::sync_channel(8);
    let log: Log = Arc::default();
    let mut screen = Screen::with(results, refresh, Worker::Log(log.clone(), agents), false);
    screen.show("diff", "change-1");
    let shown = Shown {
        plugin: "diff".into(),
        page: "change-1".into(),
    };
    sender
        .send(Read {
            page: Some((shown, Ok(Some(page)))),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    draw(&screen, 120, 50);
    // m on a line starts a pick, Down takes the next line, m writes the note.
    let view = screen.view.as_mut().unwrap();
    view.focus = Some("h:0:0".into());
    view.cursor = Some(1);
    press(&mut screen, KeyCode::Char('m'));
    assert!(screen.view.as_ref().unwrap().marking.is_some());
    press(&mut screen, KeyCode::Down);
    press(&mut screen, KeyCode::Char('m'));
    let composer = screen.composer.as_ref().expect("the note opens");
    assert_eq!(composer.place, "src/auth.rs · old 41 to new 41");
    for character in "Read it from the config".chars() {
        press(&mut screen, KeyCode::Char(character));
    }
    press(&mut screen, KeyCode::Enter);
    assert!(screen.composer.is_none());
    let drafts = &screen.view.as_ref().unwrap().drafts;
    assert_eq!(drafts.len(), 1);
    assert_eq!((drafts[0].line, drafts[0].end_line), (Some(1), Some(2)));
    let shown = draw(&screen, 120, 50);
    assert!(
        shown.contains("1 mark") && shown.contains("M send"),
        "{shown}"
    );
    // M opens the marks; typing writes the message, Enter sends them.
    press(&mut screen, KeyCode::Char('M'));
    assert!(screen.sending.is_some());
    assert!(draw(&screen, 120, 50).contains("Send 1 mark"));
    for character in "Two things".chars() {
        press(&mut screen, KeyCode::Char(character));
    }
    press(&mut screen, KeyCode::Enter);
    let sent = wait(&log, "send_message");
    assert_eq!(sent["id"], "a2");
    let text = sent["text"].as_str().unwrap();
    assert!(
        text.starts_with(
            "Two things\n\nVendetta page marks: the owner marked 1 place on pages. Act on each numbered note.\n\n\
             Mark 1 on \"change 1 r2 · src/auth.rs\", old 41 to new 41\n\
             - Page: diff change-1 \"h:0:0\" lines 1-2\n- Lines:\n  > -     let n = 2;\n  > + ?let n = 3;"
        ),
        "{text}"
    );
    assert!(
        text.ends_with("- Note: \"Read it from the config\""),
        "{text}"
    );
    for _ in 0..200 {
        screen.poll();
        if screen.sending.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(screen.view.as_ref().unwrap().drafts.is_empty());
    assert_eq!(
        screen.status.as_ref().map(|(text, _)| text.as_str()),
        Some("Sent 1 mark to Login fixer.")
    );
    // An edited draft emptied goes; Esc leaves a pick.
    press(&mut screen, KeyCode::Char('m'));
    press(&mut screen, KeyCode::Esc);
    assert!(screen.view.as_ref().unwrap().marking.is_none());
}

#[test]
fn a_page_opened_from_another_goes_back_to_it_as_it_was_left_on_esc() {
    let (mut screen, sender, _log) = screen();
    draw(&screen, 140, 30);
    screen.settle();
    let before = screen.focus();
    assert!(matches!(
        screen.follow("dashboard", On::Page("detail".into()), "", None),
        Outcome::Stay
    ));
    assert_eq!(screen.shown.as_ref().unwrap().page, "detail");
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "dashboard".into(),
                    page: "detail".into(),
                },
                Ok(Some(crate::plugin_page::tests::change())),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    assert!(draw(&screen, 140, 30).contains("Retry logins"));
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Stay));
    assert_eq!(screen.shown.as_ref().unwrap().page, "overview");
    assert_eq!(screen.focus(), before, "the overview is as it was left");
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Close));
}

#[test]
fn a_chat_route_opens_the_agent_bound_to_that_chat() {
    let mut agents = agents();
    agents["agents"][1]["conversation_key"] = json!("c:one");
    agents["agents"][1]["pane"] = json!("%one");
    agents["agents"][1]["provider"] = json!("claude");
    agents["services"] = json!({"services": [{"name": "messaging", "plugin": "messaging",
        "methods": [{"name": "bound_topics", "callers": ["owner"]}]}]});
    agents["bound"] = json!({"p:one": {"topics": [
        {"platform": "app", "destination": {"channel": "app", "thread": "55"}}]}});
    let worker = Worker::Log(Arc::default(), agents);
    assert_eq!(
        chat_agent(&worker, "55"),
        Ok(Entry::Agent {
            pid: 100,
            provider: "claude".into(),
            pane: "%one".into(),
            exited: false
        })
    );
    assert!(chat_agent(&worker, "56").is_err());
}

/// A forge item's page, as `vendetta-forges` builds it.
fn item_page() -> Page {
    let draft = "Issue #12 in me/app: Crash on start\nhttps://git.example.dev/me/app/issues/12\n\n";
    Page {
        rev: 1,
        title: "Crash on start".into(),
        root: "top".into(),
        nodes: serde_json::from_value(json!({
            "top": {"kind": "stack", "children": ["head", "actions"]},
            "head": {"kind": "header", "title": "Crash on start", "subtitle": "Issue #12 in me/app · Open"},
            "actions": {"kind": "stack", "axis": "row", "children": ["new", "forward", "copy"]},
            "new": {"kind": "button", "label": "New agent", "style": "primary",
                "on": {"navigate": {"new_agent": {"project": "app", "draft": draft}}}},
            "forward": {"kind": "button", "label": "Send to agent",
                "on": {"navigate": {"forward": {"draft": draft}}}},
            "copy": {"kind": "button", "label": "Copy link",
                "on": {"copy": "https://git.example.dev/me/app/issues/12"}},
        }))
        .unwrap(),
    }
}

fn show_item(screen: &mut Screen, sender: &mpsc::SyncSender<Read>) {
    screen.open_page("forges", "item-1");
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "forges".into(),
                    page: "item-1".into(),
                },
                Ok(Some(item_page())),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
}

#[test]
fn an_items_buttons_copy_start_an_agent_and_forward_its_draft() {
    let (mut screen, sender, log) = screen();
    show_item(&mut screen, &sender);
    let drawn = draw(&screen, 120, 20);
    assert!(
        drawn.contains("New agent")
            && drawn.contains("Send to agent")
            && drawn.contains("Copy link"),
        "{drawn}"
    );
    // Copy: to the clipboard, and said.
    screen.view.as_mut().unwrap().focus = Some("copy".into());
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        wait(&log, "copy"),
        json!("https://git.example.dev/me/app/issues/12")
    );
    assert!(draw(&screen, 120, 20).contains("Copied https://git.example.dev/me/app/issues/12"));
    // New agent: the launch dialog in its project, the draft its first message.
    screen.view.as_mut().unwrap().focus = Some("new".into());
    match press(&mut screen, KeyCode::Enter) {
        Outcome::NewAgent { project, draft } => {
            assert_eq!(project.as_deref(), Some("app"));
            assert!(
                draft
                    .unwrap()
                    .starts_with("Issue #12 in me/app: Crash on start\n")
            );
        }
        _ => panic!("not the launch dialog"),
    }
    // Forward: the live agents to pick, then the message, the draft first.
    screen.view.as_mut().unwrap().focus = Some("forward".into());
    press(&mut screen, KeyCode::Enter);
    until(&mut screen, |screen| {
        screen
            .forward
            .as_ref()
            .is_some_and(|forward| forward.agents.is_some())
    });
    let drawn = draw(&screen, 120, 20);
    assert!(
        drawn.contains("Send to agent") && drawn.contains("Second"),
        "{drawn}"
    );
    // Typing narrows the list; Enter picks.
    for character in "sec".chars() {
        press(&mut screen, KeyCode::Char(character));
    }
    assert_eq!(screen.forward.as_ref().unwrap().shown().len(), 1);
    press(&mut screen, KeyCode::Enter);
    assert!(screen.forward.is_none());
    let prompt = screen.prompt.as_ref().unwrap();
    assert_eq!(prompt.title, "Second");
    assert!(prompt.text.ends_with("issues/12\n\n"));
    let drawn = draw(&screen, 120, 20);
    assert!(drawn.contains("Message Second"), "{drawn}");
    for character in "fix it".chars() {
        press(&mut screen, KeyCode::Char(character));
    }
    press(&mut screen, KeyCode::Enter);
    let sent = wait(&log, "send_message");
    assert_eq!(sent["id"], "a2");
    assert_eq!(
        sent["text"],
        "Issue #12 in me/app: Crash on start\nhttps://git.example.dev/me/app/issues/12\n\nfix it"
    );
}

#[test]
fn a_rows_actions_menu_copies_and_starts_an_agent_without_opening_it() {
    let (mut screen, sender, log) = screen();
    let draft = "Issue #12 in me/app: Crash on start\nhttps://git.example.dev/me/app/issues/12\n\n";
    let page = Page {
        rev: 1,
        title: "Issues".into(),
        root: "open".into(),
        nodes: serde_json::from_value(json!({
            "open": {"kind": "list", "title": "Open", "children": ["item"]},
            "item": {"kind": "row", "kicker": "me/app #12", "title": "Crash on start",
                "on": {"page": "item-1"},
                "actions": [
                    {"label": "New agent", "on": {"navigate": {"new_agent": {"project": "app", "draft": draft}}}},
                    {"label": "Send to agent", "on": {"navigate": {"forward": {"draft": draft}}}},
                    {"label": "Copy link", "on": {"copy": "https://git.example.dev/me/app/issues/12"}},
                ]},
        }))
        .unwrap(),
    };
    screen.open_page("forges", "forges");
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "forges".into(),
                    page: "forges".into(),
                },
                Ok(Some(page)),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    screen.view.as_mut().unwrap().focus = Some("item".into());
    assert!(
        draw(&screen, 120, 20).contains("actions"),
        "the hint names the key"
    );
    press(&mut screen, KeyCode::Char('a'));
    let drawn = draw(&screen, 120, 20);
    assert!(
        drawn.contains("Crash on start")
            && drawn.contains("New agent")
            && drawn.contains("Send to agent")
            && drawn.contains("Copy link"),
        "{drawn}"
    );
    press(&mut screen, KeyCode::Down);
    press(&mut screen, KeyCode::Down);
    press(&mut screen, KeyCode::Enter);
    assert!(screen.menu.is_none());
    assert_eq!(
        wait(&log, "copy"),
        json!("https://git.example.dev/me/app/issues/12")
    );
    assert_eq!(
        screen.shown.as_ref().unwrap().page,
        "forges",
        "the item stays closed"
    );
    press(&mut screen, KeyCode::Char('a'));
    match press(&mut screen, KeyCode::Enter) {
        Outcome::NewAgent { project, draft } => {
            assert_eq!(project.as_deref(), Some("app"));
            assert!(draft.unwrap().starts_with("Issue #12 in me/app"));
        }
        _ => panic!("not the launch dialog"),
    }
}

#[test]
fn forward_targets_are_the_live_agents_most_recent_first() {
    let listed = json!({"agents": [
        {"process_key": "p:old", "pid": 1, "title": "Old", "project": "a", "state": "idle", "updated_ms": 5},
        {"process_key": "", "pid": 2, "title": "No process"},
        {"process_key": "p:new", "pid": 3, "title": "", "project": "b", "state": "running", "updated_ms": 9},
    ]});
    let targets = forward::targets(&listed);
    assert_eq!(
        targets.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
        ["Untitled agent", "Old"]
    );
}

/// The screen with the secrets requests of `secrets_ui`'s tests read, as
/// they stand a while later, when the cards take keys.
fn with_secrets() -> (Screen, mpsc::SyncSender<Read>, Log) {
    let (mut screen, sender, log) = screen();
    sender
        .send(Read {
            secrets: Some(crate::secrets_ui::parse(crate::secrets_ui::tests::listed()).unwrap()),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    settled(&mut screen);
    (screen, sender, log)
}

/// The cards' changes as if they came a while ago.
fn settled(screen: &mut Screen) {
    let then = Instant::now() - HOLD * 2;
    for (_, at) in screen.changed.values_mut() {
        *at = then;
    }
}

/// `secrets_ui`'s first request, asked by `conversation`.
fn request_from(conversation: &str) -> vendetta_protocol::secrets::SecretRequest {
    let mut request = crate::secrets_ui::parse(crate::secrets_ui::tests::listed())
        .unwrap()
        .requests
        .remove(0);
    let vendetta_protocol::secrets::Actor::Agent(agent) = &mut request.requester else {
        panic!("an agent asks");
    };
    agent.conversation_key = conversation.into();
    request
}

fn asked(requests: Vec<SecretRequest>) -> RequestsAnswer {
    RequestsAnswer {
        requests,
        ..RequestsAnswer::default()
    }
}

fn called(log: &Log, method: &str) -> bool {
    log.lock().unwrap().iter().any(|(m, _)| m == method)
}

#[test]
fn a_secrets_request_shows_on_its_agents_card_and_is_answered_by_number() {
    let (mut screen, _sender, log) = with_secrets();
    // Unfocused, the card says what its agent asks for, in place of what it does.
    let shown = draw(&screen, 140, 30);
    assert!(shown.contains("Asks for GitHub PAT"), "{shown}");
    assert!(!shown.contains("First worker detail"), "{shown}");
    assert!(!shown.contains("This session"), "{shown}");
    screen.view.as_mut().unwrap().focus = Some("agent:one".into());
    let shown = draw(&screen, 140, 30);
    for words in [
        "password · Agents · Proton Pass",
        "expiring",
        "“publish v1.2”",
        "$ gh release create v1.2",
        "1 This session",
        "2 Deny",
        "3 Once",
        "4 Project, 8 h",
        "5 Always…",
        "1 more request after this",
    ] {
        assert!(shown.contains(words), "{words}: {shown}");
    }
    press(&mut screen, KeyCode::Char('1'));
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r1", "allow": true, "scope": "session"})
    );
    until(&mut screen, |screen| !screen.decided.is_empty());
    // Answered here, the agent's next request takes the card.
    let shown = draw(&screen, 140, 30);
    assert!(
        shown.contains("Allowed GitHub PAT for this session."),
        "{shown}"
    );
    assert!(shown.contains("Asks for npm"), "{shown}");
    assert!(!shown.contains("more request"), "{shown}");
}

#[test]
fn a_save_goes_to_the_vault_picked_on_its_card() {
    let (mut screen, _sender, log) = with_secrets();
    draw(&screen, 140, 30);
    screen.view.as_mut().unwrap().focus = Some("agent:two".into());
    let shown = draw(&screen, 140, 30);
    assert!(
        shown.contains("Asks to save Cloudflare deploy")
            && shown.contains("password · to Agents · Proton Pass")
            && shown.contains("5 Other vault…"),
        "{shown}"
    );
    press(&mut screen, KeyCode::Char('5'));
    let shown = draw(&screen, 140, 30);
    assert!(
        shown.contains("Save Cloudflare deploy to") && shown.contains("Deploys"),
        "{shown}"
    );
    press(&mut screen, KeyCode::Char('2'));
    assert!(screen.vault_menu.is_none());
    assert!(draw(&screen, 140, 30).contains("to Deploys · Proton Pass"));
    press(&mut screen, KeyCode::Char('3'));
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r2", "allow": true, "scope": "once", "vault": "v2"})
    );
}

#[test]
fn an_ask_is_typed_masked_on_its_card_and_sent_with_enter() {
    let (mut screen, sender, log) = screen();
    let mut ask = request_from("c:one");
    ask.id = "r9".into();
    ask.access = vendetta_protocol::secrets::Access::Ask;
    ask.items.clear();
    ask.scopes = vec![Scope::Once];
    ask.ask = Some(vendetta_protocol::secrets::AskTarget {
        label: "GitHub 2FA code".into(),
        origin: None,
    });
    sender
        .send(Read {
            secrets: Some(asked(vec![ask])),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    settled(&mut screen);
    draw(&screen, 140, 30);
    screen.view.as_mut().unwrap().focus = Some("agent:one".into());
    let shown = draw(&screen, 140, 30);
    assert!(
        shown.contains("Asks you for “GitHub 2FA code”") && shown.contains("1 Type it…"),
        "{shown}"
    );
    press(&mut screen, KeyCode::Char('1'));
    for digit in "4821".chars() {
        press(&mut screen, KeyCode::Char(digit));
    }
    let shown = draw(&screen, 140, 30);
    assert!(shown.contains("••••"), "{shown}");
    assert!(!shown.contains("4821"), "{shown}");
    assert!(!called(&log, "secret_decide"));
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r9", "allow": true, "value": "4821"})
    );
    assert!(screen.typing_answer.is_none());
}

/// The `ui_call`s made so far, by the node each names.
fn ui_calls(log: &Log) -> Vec<Value> {
    log.lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "ui_call")
        .map(|(_, params)| params.clone())
        .collect()
}

fn call_for(screen: &mut Screen, log: &Log, node: &str) -> Value {
    for _ in 0..200 {
        screen.poll();
        if let Some(call) = ui_calls(log).into_iter().find(|call| call["node"] == node) {
            return call;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no ui_call for {node}: {:?}", ui_calls(log));
}

#[test]
fn a_pages_switches_and_asks_act() {
    let (mut screen, sender, log) = screen();
    screen.open_plugin_page("vendetta", "secrets");
    let secrets = Shown {
        plugin: "vendetta".into(),
        page: "secrets".into(),
    };
    assert_eq!(*screen.wanted.lock().unwrap(), Some(secrets.clone()));
    sender
        .send(Read {
            page: Some((secrets, Ok(Some(crate::plugin_page::tests::secrets_page())))),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    assert!(draw(&screen, 120, 40).contains("Vaults agents see"));
    // A switch flips through its action.
    screen.view.as_mut().unwrap().focus = Some("vault:pass:v2".into());
    assert!(draw(&screen, 120, 40).contains("Enter\u{a0}switch"));
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        call_for(&mut screen, &log, "vault:pass:v2"),
        json!({"plugin": "vendetta", "page": "secrets", "node": "vault:pass:v2"})
    );
    until(&mut screen, |screen| screen.calls.is_empty());
    assert!(screen.view.as_ref().unwrap().busy.is_empty());
    // YOLO asks first, and the choice is sent by its number.
    screen.view.as_mut().unwrap().focus = Some("yolo".into());
    press(&mut screen, KeyCode::Enter);
    let shown = draw(&screen, 120, 40);
    assert!(
        shown.contains("Agents get every item they ask for") && shown.contains("1 Turn on YOLO"),
        "{shown}"
    );
    // Nothing is selected when the first choice is destructive: Enter, Enter
    // turns nothing on.
    assert_eq!(screen.asking.as_ref().unwrap().selected, None);
    press(&mut screen, KeyCode::Enter);
    assert!(screen.asking.is_some());
    assert!(!ui_calls(&log).iter().any(|call| call["node"] == "yolo"));
    press(&mut screen, KeyCode::Char('1'));
    assert_eq!(
        call_for(&mut screen, &log, "yolo"),
        json!({"plugin": "vendetta", "page": "secrets", "node": "yolo", "choice": 0})
    );
    // A row's action from the actions menu asks first too; Esc sends nothing.
    screen.view.as_mut().unwrap().focus = Some("grant:g1".into());
    press(&mut screen, KeyCode::Char('a'));
    assert!(draw(&screen, 120, 40).contains("Revoke"));
    press(&mut screen, KeyCode::Enter);
    assert!(draw(&screen, 120, 40).contains("Revoke this grant?"));
    press(&mut screen, KeyCode::Esc);
    assert!(screen.asking.is_none());
    press(&mut screen, KeyCode::Enter);
    press(&mut screen, KeyCode::Char('1'));
    assert_eq!(
        call_for(&mut screen, &log, "grant:g1"),
        json!({"plugin": "vendetta", "page": "secrets", "node": "grant:g1", "item": 0,
            "choice": 0})
    );
    // Esc goes back to the page it came from.
    press(&mut screen, KeyCode::Esc);
    assert_eq!(screen.shown_plugin(), Some("dashboard"));
}

#[test]
fn a_settings_route_says_where_the_choosers_settings_are() {
    let (mut screen, _sender, _log) = screen();
    let route = plugin_page::on(&json!({"navigate": {"settings": {}}})).unwrap();
    screen.follow("dashboard", route, "", None);
    assert_eq!(screen.shown_plugin(), Some("dashboard"));
    assert!(draw(&screen, 120, 30).contains("settings are in config.toml"));
}

/// Settings are confirmed once all of them were read, none of it cut.
#[test]
fn what_agents_may_do_is_read_whole_before_it_is_confirmed() {
    use vendetta_protocol::secrets::ConfirmSubject;
    read_whole(ConfirmSubject::OwnerAgents);
    read_whole(ConfirmSubject::Secrets);
}

fn read_whole(subject: vendetta_protocol::secrets::ConfirmSubject) {
    let (mut screen, sender, log) = with_secrets();
    let mut request = request_from("c:one");
    request.access = vendetta_protocol::secrets::Access::Confirm;
    request.items.clear();
    request.scopes = vec![Scope::Once];
    let changes = (0..40).map(|n| vendetta_protocol::secrets::ConfigChange {
        title: format!("claude env once confirmed {n}"),
        detail: format!("\"V{n}={} end{n}\"", "x".repeat(140)),
    });
    request.confirm = Some(vendetta_protocol::secrets::ConfirmTarget {
        subject,
        title: "what agents may do".into(),
        hash: ";1f".into(),
        changes: changes.collect(),
    });
    sender
        .send(Read {
            secrets: Some(asked(vec![request])),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    settled(&mut screen);
    screen.view.as_mut().unwrap().focus = Some("agent:one".into());
    let shown = draw(&screen, 140, 30);
    assert!(shown.contains("1 Read and confirm"), "{shown}");
    press(&mut screen, KeyCode::Char('1'));
    let mut seen = String::new();
    for _ in 0..40 {
        let shown = draw(&screen, 140, 30);
        assert!(shown.contains("Confirm what agents may do?"), "{shown}");
        seen.push_str(&shown);
        if seen.contains("end39") {
            break;
        }
        // Not read to its end: a yes does nothing.
        press(&mut screen, KeyCode::Enter);
        assert!(screen.confirming.is_some());
        press(&mut screen, KeyCode::PageDown);
    }
    assert!(
        (0..40).all(|n| seen.contains(&format!("end{n}\""))),
        "{seen}"
    );
    assert!(!called(&log, "secret_decide"));
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r1", "allow": true, "scope": "once"})
    );
}

#[test]
fn always_asks_first_and_deny_is_two_as_on_an_approval() {
    let (mut screen, _sender, log) = with_secrets();
    draw(&screen, 140, 30);
    screen.view.as_mut().unwrap().focus = Some("agent:one".into());
    press(&mut screen, KeyCode::Char('5'));
    let shown = draw(&screen, 140, 30);
    assert!(
        shown.contains("Always allow GitHub PAT?")
            && shown.contains("Every agent of web reads it without asking"),
        "{shown}"
    );
    press(&mut screen, KeyCode::Esc);
    assert!(screen.always.is_none());
    assert!(!called(&log, "secret_decide"));
    press(&mut screen, KeyCode::Char('5'));
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r1", "allow": true, "scope": "always"})
    );
    // 2 denies, here the save on the other card.
    until(&mut screen, |screen| screen.deciding.is_none());
    screen.view.as_mut().unwrap().focus = Some("agent:two".into());
    press(&mut screen, KeyCode::Char('2'));
    let decisions = || -> Vec<Value> {
        log.lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == "secret_decide")
            .map(|(_, params)| params.clone())
            .collect()
    };
    for _ in 0..200 {
        if decisions().len() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(decisions()[1], json!({"request": "r2", "allow": false}));
}

#[test]
fn a_request_on_a_card_with_an_approval_takes_its_keys_and_gives_them_back() {
    let (mut screen, sender, log) = screen();
    let mut page = crate::plugin_page::tests::dashboard();
    page.nodes.get_mut("agent:ask").unwrap()["agent"]["state"] = json!("approval");
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "dashboard".into(),
                    page: "overview".into(),
                },
                Ok(Some(page)),
            )),
            secrets: Some(asked(vec![request_from("c:ask")])),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    settled(&mut screen);
    draw(&screen, 140, 30);
    screen.settle();
    assert_eq!(screen.focus().as_deref(), Some("agent:ask"));
    until(&mut screen, |screen| screen.answers.is_some());
    let shown = draw(&screen, 140, 30);
    assert!(
        shown.contains("2 Deny") && !shown.contains("Approve Bash"),
        "{shown}"
    );
    // 2 denies the request, never the approval.
    press(&mut screen, KeyCode::Char('2'));
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r1", "allow": false})
    );
    until(&mut screen, |screen| screen.deciding.is_none());
    assert!(!called(&log, "answer_agent_approval"));
    // Gone, the request gives the card back to the approval, after a moment.
    sender
        .send(Read {
            secrets: Some(asked(Vec::new())),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    assert!(draw(&screen, 140, 30).contains("1 Approve Bash"));
    press(&mut screen, KeyCode::Char('1'));
    assert!(draw(&screen, 140, 30).contains("card just changed"));
    // sleep-ok: a window in which the held card's key may call nothing.
    std::thread::sleep(Duration::from_millis(50));
    assert!(!called(&log, "answer_agent_approval"));
    settled(&mut screen);
    press(&mut screen, KeyCode::Char('1'));
    assert_eq!(
        wait(&log, "answer_agent_approval"),
        json!({"id": "a1", "approval_id": "a1", "allow": true})
    );
}

/// The overview with its asking agent waiting on this approval.
fn approving(approval: Value) -> (Screen, Log) {
    approving_several(vec![approval])
}

fn approving_several(approvals: Vec<Value>) -> (Screen, Log) {
    let (mut screen, sender, log) = screen_with(json!({"approvals": approvals}));
    let mut page = crate::plugin_page::tests::dashboard();
    page.nodes.get_mut("agent:ask").unwrap()["agent"]["state"] = json!("approval");
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "dashboard".into(),
                    page: "overview".into(),
                },
                Ok(Some(page)),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    draw(&screen, 140, 30);
    screen.settle();
    until(&mut screen, |screen| screen.answers.is_some());
    (screen, log)
}

#[test]
fn an_approval_only_the_terminal_answers_offers_no_key_here() {
    let approval = json!({"id": "a9", "tool": "Bash", "input": {"command": "mkdir -p exp"},
        "full": {"command": "mkdir -p exp"}, "whole": true, "reason": null,
        "agent": "Review", "terminal": true});
    let (screen, _log) = approving(approval);
    let shown = draw(&screen, 140, 30);
    assert!(!shown.contains("Approve Bash"), "{shown}");
    assert!(matches!(
        screen.answers.as_ref().map(|(_, answers)| answers),
        Some(Ok(Answers::Elsewhere))
    ));
}

#[test]
fn an_approval_its_card_cuts_is_read_in_full_before_it_is_allowed() {
    let allowed = json!({"id": "a1", "approval_id": "a9", "allow": true});
    let approval = |tool: &str, full: Value| json!({"id": "a9", "tool": tool, "input": {}, "full": full, "whole": true, "reason": null});
    // An edit's lines, then a command longer than the screen.
    let edit = json!({"file_path": "/src/a.rs", "old_string": "a", "new_string": "b"});
    let (mut screen, log) = approving(approval("Edit", edit));
    assert!(draw(&screen, 140, 30).contains("1 Approve Edit…"));
    press(&mut screen, KeyCode::Char('1'));
    // Nothing is allowed before it was drawn.
    press(&mut screen, KeyCode::Enter);
    let shown = draw(&screen, 140, 30);
    for part in ["Allow Edit once?", "/src/a.rs", "- a", "+ b"] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert!(!called(&log, "answer_agent_approval"));
    press(&mut screen, KeyCode::Enter);
    assert_eq!(wait(&log, "answer_agent_approval"), allowed);

    let steps: Vec<String> = (1..=40).map(|n| format!("step {n}")).collect();
    let long = approval("Bash", json!({"command": steps.join("\n")}));
    let (mut screen, log) = approving(long);
    assert!(draw(&screen, 140, 30).contains("1 Approve Bash…"));
    press(&mut screen, KeyCode::Char('1'));
    let shown = draw(&screen, 140, 30);
    assert!(
        shown.contains("more") && !shown.contains("step 40"),
        "{shown}"
    );
    press(&mut screen, KeyCode::Enter);
    assert!(screen.allowing.is_some() && !called(&log, "answer_agent_approval"));
    for _ in 0..3 {
        press(&mut screen, KeyCode::PageDown);
        draw(&screen, 140, 30);
    }
    assert!(draw(&screen, 140, 30).contains("step 40"));
    press(&mut screen, KeyCode::Enter);
    assert_eq!(wait(&log, "answer_agent_approval"), allowed);
}

#[test]
fn a_card_takes_the_next_subagents_approval_and_no_key_before_it_is_read() {
    let one = |id: &str, agent: &str, command: &str| {
        json!({"id": id, "tool": "Bash", "input": {"command": command}, "agent": agent,
            "full": {"command": command}, "whole": true, "reason": null})
    };
    let (mut screen, log) = approving_several(vec![
        one("a1", "Release notes review", "rm -rf out"),
        one("a2", "Review", "ls"),
    ]);
    let shown = draw(&screen, 140, 30);
    for part in ["2 approvals · Subagent: Release", "Wants to run rm -rf out"] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    press(&mut screen, KeyCode::Char('1'));
    until(&mut screen, |screen| screen.answering.is_none());
    let (said, failed) = screen.status.clone().unwrap();
    assert!(
        !failed && said.ends_with("1 more approval waits."),
        "{said}"
    );
    // A second press just after answers nothing.
    press(&mut screen, KeyCode::Char('1'));
    let shown = draw(&screen, 140, 30);
    assert!(shown.contains("card just changed"), "{shown}");
    settled(&mut screen);
    press(&mut screen, KeyCode::Char('2'));
    until(&mut screen, |screen| screen.answering.is_none());
    let answered: Vec<(Value, Value)> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "answer_agent_approval")
        .map(|(_, params)| (params["approval_id"].clone(), params["allow"].clone()))
        .collect();
    assert_eq!(
        answered,
        [(json!("a1"), json!(true)), (json!("a2"), json!(false))]
    );
}

#[test]
fn a_focused_card_follows_an_approval_answered_elsewhere_and_holds_its_keys() {
    let one = |id: &str, command: &str| {
        json!({"id": id, "tool": "Bash", "input": {"command": command},
            "full": {"command": command}, "whole": true, "reason": null})
    };
    let (mut screen, log) = approving_several(vec![one("a1", "make"), one("a2", "ls")]);
    assert!(draw(&screen, 140, 30).contains("Wants to run make"));
    // The first is answered on the phone.
    let answered = json!({"approval_id": "a1", "allow": true});
    log.lock()
        .unwrap()
        .push(("answer_agent_approval".into(), answered));
    changed(&mut screen, |node| {
        node["agent"]["updated_ms"] = json!(9_000)
    });
    until(&mut screen, |screen| {
        draw(screen, 140, 30).contains("Wants to run ls")
    });
    assert!(!draw(&screen, 140, 30).contains("2 approvals"));
    press(&mut screen, KeyCode::Char('1'));
    assert!(screen.answering.is_none());
    assert!(draw(&screen, 140, 30).contains("card just changed"));
    // A read that fails takes nothing off the card, and is tried again in a while.
    let reads = || {
        let log = log.lock().unwrap();
        log.iter()
            .filter(|(method, _)| method == "read_agent_approval")
            .count()
    };
    let (key, before) = (screen.answers.as_ref().unwrap().0.clone(), reads());
    screen.take_answers(key.clone(), Err("The worker is slow".into()));
    screen.poll();
    assert!(draw(&screen, 140, 30).contains("Wants to run ls"));
    assert!(screen.reading.is_none());
    screen.read_failed = Some(Instant::now() - RETRY * 2);
    until(&mut screen, |screen| {
        screen.reading.is_none() && reads() > before
    });
    // A card whose first read failed offers nothing, and is tried again too; no key before it settles.
    screen.answers = None;
    screen.take_answers(key.clone(), Err("The worker is slow".into()));
    screen.poll();
    assert!(!draw(&screen, 140, 30).contains("Approve Bash"));
    assert!(screen.reading.is_none());
    screen.read_failed = Some(Instant::now() - RETRY * 2);
    until(&mut screen, |screen| {
        draw(screen, 140, 30).contains("Approve Bash")
    });
    press(&mut screen, KeyCode::Char('1'));
    assert!(screen.answering.is_none());
    // So is one that came while the card's request was read in full, once it is closed.
    let Some((_, Ok(Answers::Approval(request)))) = &screen.answers else {
        panic!("{:?}", screen.answers);
    };
    screen.allowing = Some(Allowing {
        agent: screen.chosen().unwrap(),
        reading: crate::approvals::Reading::new(&request.call),
        request: crate::approvals::Request::clone(request),
    });
    let before = reads();
    screen.take_answers(key, Ok(Answers::Elsewhere));
    screen.poll();
    assert!(matches!(
        screen.answers,
        Some((_, Ok(Answers::Approval(_))))
    ));
    assert!(screen.reading.is_none());
    screen.allowing = None;
    until(&mut screen, |screen| {
        screen.reading.is_none() && reads() > before
    });
    // The last one is answered there too, and the agent asks a question instead.
    changed(&mut screen, |node| {
        node["agent"]["state"] = json!("question")
    });
    until(&mut screen, |screen| {
        draw(screen, 140, 30).contains("1 Yes")
    });
    assert!(!draw(&screen, 140, 30).contains("Approve Bash"));
    // Then it runs on, with nothing to answer.
    changed(&mut screen, |node| {
        node["agent"]["state"] = json!("running");
        node["answers"] = json!(false);
    });
    assert!(!draw(&screen, 140, 30).contains("1 Yes"));
    assert!(screen.answers.is_none());
}

/// The asking card's node, changed as the dashboard's page tells it.
fn changed(screen: &mut Screen, change: impl FnOnce(&mut Value)) {
    let mut page = screen.view.as_ref().unwrap().page.clone();
    change(page.nodes.get_mut("agent:ask").unwrap());
    screen.view.as_mut().unwrap().set_page(page);
    screen.poll();
}

#[test]
fn a_card_stays_while_an_approval_is_left_that_only_the_terminal_answers() {
    let one = |id: &str, terminal: bool| {
        json!({"id": id, "tool": "Bash", "input": {"command": "ls"}, "full": {"command": "ls"},
            "whole": true, "reason": null, "terminal": terminal})
    };
    let (mut screen, _log) = approving_several(vec![one("a1", false), one("a2", true)]);
    press(&mut screen, KeyCode::Char('2'));
    until(&mut screen, |screen| screen.answering.is_none());
    let (said, _) = screen.status.clone().unwrap();
    assert!(said.ends_with("1 more waits in its terminal."), "{said}");
    assert!(screen.answered.is_empty());
    assert_eq!(screen.focus().as_deref(), Some("agent:ask"));
    assert!(!draw(&screen, 140, 30).contains("Approve Bash"));
}

#[test]
fn an_approval_not_all_known_is_answered_in_its_terminal() {
    let cut = json!({"id": "a9", "tool": "Bash", "input": {"command": "ls"}, "full": {},
        "whole": false, "reason": null});
    let (mut screen, log) = approving(cut);
    let shown = draw(&screen, 140, 30);
    assert!(!shown.contains("Approve Bash"), "{shown}");
    press(&mut screen, KeyCode::Char('1'));
    assert!(screen.allowing.is_none() && !called(&log, "answer_agent_approval"));
}

#[test]
fn a_request_arriving_just_before_a_key_takes_none() {
    let (mut screen, sender, log) = screen();
    draw(&screen, 140, 30);
    screen.settle();
    assert_eq!(screen.focus().as_deref(), Some("agent:ask"));
    until(&mut screen, |screen| screen.answers.is_some());
    assert!(draw(&screen, 140, 30).contains("1 Yes"));
    // The owner reads the question and presses 1 as a request comes.
    sender
        .send(Read {
            secrets: Some(asked(vec![request_from("c:ask")])),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    press(&mut screen, KeyCode::Char('1'));
    let shown = draw(&screen, 140, 30);
    assert!(shown.contains("card just changed"), "{shown}");
    // sleep-ok: a window in which the held card's key may call nothing.
    std::thread::sleep(Duration::from_millis(50));
    assert!(!called(&log, "secret_decide"));
    assert!(!called(&log, "answer_agent_question"));
    // Once it has been there a moment, the keys answer it.
    settled(&mut screen);
    press(&mut screen, KeyCode::Char('1'));
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r1", "allow": true, "scope": "session"})
    );
}

#[test]
fn an_ask_closes_when_its_node_changes() {
    let (mut screen, sender, log) = screen();
    let secrets = Shown {
        plugin: "vendetta".into(),
        page: "secrets".into(),
    };
    screen.open_page("vendetta", "secrets");
    sender
        .send(Read {
            page: Some((
                secrets.clone(),
                Ok(Some(crate::plugin_page::tests::secrets_page())),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    draw(&screen, 120, 40);
    screen.view.as_mut().unwrap().focus = Some("yolo".into());
    press(&mut screen, KeyCode::Enter);
    assert!(screen.asking.is_some());
    // YOLO turns on elsewhere before the owner picks.
    let mut page = crate::plugin_page::tests::secrets_page();
    let yolo = page.nodes.get_mut("yolo").unwrap();
    yolo["value"] = json!(true);
    yolo["on"] = json!({"action": "yolo", "args": {"on": false}});
    yolo.as_object_mut().unwrap().remove("ask");
    sender
        .send(Read {
            page: Some((secrets, Ok(Some(page)))),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    assert!(screen.asking.is_none());
    assert!(draw(&screen, 120, 40).contains("That changed while you were asked"));
    press(&mut screen, KeyCode::Char('1'));
    // sleep-ok: a window in which the refused key may call nothing.
    std::thread::sleep(Duration::from_millis(50));
    assert!(ui_calls(&log).is_empty(), "{:?}", ui_calls(&log));
}

#[test]
fn a_tenth_vault_is_picked_with_the_arrows() {
    let (mut screen, sender, log) = screen();
    let mut requests = crate::secrets_ui::parse(crate::secrets_ui::tests::listed()).unwrap();
    let save = requests.requests[1].save.as_mut().unwrap();
    save.vaults = (1..=10)
        .map(|n| vendetta_protocol::secrets::VaultName {
            id: format!("v{n}"),
            name: format!("Vault {n}"),
        })
        .collect();
    sender
        .send(Read {
            secrets: Some(requests),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    settled(&mut screen);
    draw(&screen, 140, 40);
    screen.view.as_mut().unwrap().focus = Some("agent:two".into());
    press(&mut screen, KeyCode::Char('5'));
    assert!(draw(&screen, 140, 40).contains("Vault 10"));
    press(&mut screen, KeyCode::End);
    press(&mut screen, KeyCode::Enter);
    assert!(draw(&screen, 140, 40).contains("to Vault 10"));
    press(&mut screen, KeyCode::Char('1'));
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r2", "allow": true, "scope": "session", "vault": "v10"})
    );
}

#[test]
fn every_request_is_listed_behind_a_notice_even_without_a_card() {
    let (mut screen, sender, log) = screen();
    // A sandbox's agent the overview shows no card for.
    let mut hidden = request_from("c:sandbox");
    hidden.id = "r9".into();
    if let vendetta_protocol::secrets::Actor::Agent(agent) = &mut hidden.requester {
        agent.title = Some("Sandbox builder".into());
    }
    let mut requests = crate::secrets_ui::parse(crate::secrets_ui::tests::listed()).unwrap();
    requests.requests.push(hidden);
    sender
        .send(Read {
            secrets: Some(requests),
            contributions: Some(json!({"version": 1, "contributions": [
                {"plugin": "dashboard", "id": "overview", "slot": "nav", "label": "Overview",
                    "home": true, "on": {"page": "overview"}},
            ]})),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    settled(&mut screen);
    let shown = draw(&screen, 140, 40);
    assert!(shown.contains("4 secret requests"), "{shown}");
    assert!(!shown.contains("Sandbox builder"), "{shown}");
    // The notice is the last tab: it lists every asking agent's request.
    press(&mut screen, KeyCode::BackTab);
    assert!(screen.shows_requests());
    assert_eq!(*screen.wanted.lock().unwrap(), None);
    let shown = draw(&screen, 140, 40);
    for words in [
        "Secret requests",
        "First worker",
        "Second worker",
        "Sandbox builder",
    ] {
        assert!(shown.contains(words), "{words}: {shown}");
    }
    screen.view.as_mut().unwrap().focus = Some("request:c:sandbox".into());
    assert!(draw(&screen, 140, 40).contains("2 Deny"));
    press(&mut screen, KeyCode::Char('2'));
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r9", "allow": false})
    );
    // Its cards stand for agents: their pane and actions are the Overview's.
    press(&mut screen, KeyCode::Char('a'));
    assert!(screen.menu.is_none());
    // The notice counts what is left.
    until(&mut screen, |screen| !screen.decided.is_empty());
    assert!(draw(&screen, 140, 40).contains("3 secret requests"));
}

#[test]
fn what_waits_in_the_workers_settings_is_listed_read_whole_and_confirmed() {
    let (mut screen, sender, log) = screen();
    let others = json!([{"request": "00112233aabbccdd.r-own", "name": "box"}]);
    sender
        .send(Read {
            secrets: Some(asked(vec![crate::secrets_ui::tests::raised(others)])),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    settled(&mut screen);
    assert!(draw(&screen, 140, 40).contains("1 secret request"));
    screen.show(LOCAL, "requests");
    draw(&screen, 140, 40);
    screen.view.as_mut().unwrap().focus = Some("request:worker:r-own".into());
    let shown = draw(&screen, 140, 40);
    for words in [
        "mac and box",
        "Ask you to confirm settings from the coordinator",
        "waits until you decide",
        "1 Read and confirm…",
        "2 Deny",
    ] {
        assert!(shown.contains(words), "{words}: {shown}");
    }
    press(&mut screen, KeyCode::Char('1'));
    let shown = draw(&screen, 140, 40);
    assert!(
        shown.contains("Confirm settings from the coordinator?")
            && shown.contains("mac and box")
            && shown.contains("--one"),
        "{shown}"
    );
    // One that comes while it is read is not in the yes.
    let others = json!([{"request": "00112233aabbccdd.r-own", "name": "box"},
        {"request": "44112233aabbccdd.r-own", "name": "vm"}]);
    sender
        .send(Read {
            secrets: Some(asked(vec![crate::secrets_ui::tests::raised(others)])),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        wait(&log, "secret_decide"),
        json!({"request": "r-own", "allow": true, "scope": "once",
            "also": ["00112233aabbccdd.r-own"]})
    );
}

#[test]
fn a_silent_workers_card_stays_and_the_list_names_the_worker() {
    const STUDIO: &str = "00112233aabbccdd";
    let (mut screen, sender, _log) = screen();
    let mut read = |answer: Value| {
        let secrets = Some(crate::secrets_ui::parse(answer).unwrap());
        let read = Read {
            secrets,
            ..Read::default()
        };
        sender.send(read).unwrap();
        screen.poll();
        settled(&mut screen);
        let count = draw(&screen, 140, 40);
        screen.show(LOCAL, "requests");
        (count, draw(&screen, 140, 40))
    };
    let mut asked = request_from("c:one");
    asked.id = vendetta_protocol::worker_prompt(STUDIO, &asked.id);
    asked.expires_ms = vendetta_protocol::now_ms() + 60_000;
    read(json!({"requests": [asked]}));
    let silent = json!([{"id": STUDIO, "name": "studio", "why": "Did not answer: too slow"}]);
    let (count, list) = read(json!({"requests": [], "unanswered": silent}));
    assert!(count.contains("1 secret request"), "{count}");
    assert!(list.contains("First worker"), "{list}");
    assert!(list.contains("studio did not answer"), "{list}");
    let (count, list) = read(json!({"requests": []}));
    assert!(!count.contains("secret request"), "{count}");
    assert!(!list.contains("studio"), "{list}");
}

#[test]
fn t_flips_top_level_and_space_opens_a_managers_team() {
    let (mut screen, sender, _log) = screen();
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "dashboard".into(),
                    page: "overview".into(),
                },
                Ok(Some(crate::plugin_page::tests::teams_page())),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    let shown = draw(&screen, 140, 30).replace('\u{a0}', " ");
    assert!(shown.contains("Member A"), "{shown}");
    assert!(shown.contains("t switch"), "{shown}");
    // In All agents trees do not show, so Space offers none.
    assert!(!shown.contains("Space team"), "{shown}");
    press(&mut screen, KeyCode::Char('t'));
    let shown = draw(&screen, 140, 30).replace('\u{a0}', " ");
    assert!(!shown.contains("Member A"), "{shown}");
    assert_eq!(
        screen.view.as_ref().unwrap().filter.facets["level"],
        ["top"]
    );
    // The manager's card is selected; Space opens its team, and again closes it.
    assert_eq!(screen.focus().as_deref(), Some("agent:lead"));
    assert!(shown.contains("Space team"), "{shown}");
    press(&mut screen, KeyCode::Char(' '));
    let shown = draw(&screen, 140, 30).replace('\u{a0}', " ");
    assert!(
        shown.contains("Member A") && shown.contains("▾ 3 members"),
        "{shown}"
    );
    assert!(shown.contains("Space close team"), "{shown}");
    press(&mut screen, KeyCode::Down);
    assert_eq!(screen.focus().as_deref(), Some("team:lead:sub"));
    press(&mut screen, KeyCode::Up);
    press(&mut screen, KeyCode::Char(' '));
    assert!(!draw(&screen, 140, 30).contains("Member A"));
    // A card without a team says so.
    screen.view.as_mut().unwrap().focus = Some("agent:solo".into());
    press(&mut screen, KeyCode::Char(' '));
    assert_eq!(
        screen.status,
        Some(("This card has no team to show.".into(), true))
    );
    // Back to all agents.
    press(&mut screen, KeyCode::Char('t'));
    assert!(draw(&screen, 140, 30).contains("Member A"));
}

/// The Apps page shown, its worker knowing the app endpoint's address and the
/// coach's agent by its conversation.
fn show_apps() -> (Screen, Log) {
    let (sender, results) = mpsc::sync_channel(8);
    let (refresh, _requests) = mpsc::sync_channel(8);
    let log: Log = Arc::default();
    let mut agents = agents();
    agents["agents"][1]["conversation_key"] = json!("c:coach");
    agents["agents"][1]["pane"] = json!("%coach");
    agents["agents"][1]["provider"] = json!("claude");
    agents["app_address"] = json!({"url": "wss://desk.example:8743/v1", "port": 8743});
    let mut screen = Screen::with(results, refresh, Worker::Log(log.clone(), agents), false);
    screen.open_page("apps", "apps");
    sender
        .send(Read {
            page: Some((
                Shown {
                    plugin: "apps".into(),
                    page: "apps".into(),
                },
                Ok(Some(crate::plugin_page::tests::apps_page())),
            )),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    (screen, log)
}

#[test]
fn an_app_in_use_opens_its_page_s_web_link_and_o_its_chat() {
    let (mut screen, log) = show_apps();
    screen.view.as_mut().unwrap().focus = Some("u:gym-log-3f9a1c".into());
    let drawn = draw(&screen, 200, 30).replace('\u{a0}', " ");
    assert!(
        drawn.contains("o chat"),
        "the hint names the chat's key\n{drawn}"
    );
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        wait(&log, "open"),
        json!("https://desk.example:8743/?page=gym-log-3f9a1c")
    );
    until(&mut screen, |screen| {
        screen
            .status
            .as_ref()
            .is_some_and(|(said, _)| said.starts_with("Opened"))
    });
    assert_eq!(
        screen.status.as_ref().unwrap().0,
        "Opened Gym log in the browser; o opens its chat"
    );
    // o: the conversation's agent, in its pane.
    press(&mut screen, KeyCode::Char('o'));
    let mut opened = None;
    for _ in 0..200 {
        if let Some(outcome) = screen.poll() {
            opened = Some(outcome);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(
        opened,
        Some(Outcome::Open(Entry::Agent { pane, exited: false, .. })) if pane == "%coach"
    ));
    // Its menu's Open chat goes there too; a tile names no chat.
    screen.view.as_mut().unwrap().focus = Some("a:vendetta/table".into());
    press(&mut screen, KeyCode::Char('o'));
    assert_eq!(screen.status.as_ref().unwrap().0, "This names no chat.");
}

#[test]
fn an_ask_s_fields_are_typed_and_sent_with_the_choice() {
    let (mut screen, log) = show_apps();
    screen.view.as_mut().unwrap().focus = Some("add".into());
    press(&mut screen, KeyCode::Enter);
    assert!(
        screen
            .asking
            .as_ref()
            .is_some_and(|asking| asking.typing == Some(0))
    );
    // Letters that are keys elsewhere type here.
    for ch in "lee".chars() {
        press(&mut screen, KeyCode::Char(ch));
    }
    press(&mut screen, KeyCode::Tab);
    for ch in "https://lee.example/i.json".chars() {
        press(&mut screen, KeyCode::Char(ch));
    }
    let drawn = draw(&screen, 120, 30);
    assert!(
        drawn.contains("Name") && drawn.contains("lee") && drawn.contains("Index URL"),
        "{drawn}"
    );
    // The switch: off; letters do nothing, Space flips it, and the hints say so.
    press(&mut screen, KeyCode::Tab);
    assert!(draw(&screen, 120, 30).contains("○ Off Review each app before agents use it"));
    press(&mut screen, KeyCode::Char('x'));
    press(&mut screen, KeyCode::Char(' '));
    let drawn = draw(&screen, 120, 30);
    assert!(drawn.contains("● On  Review each app"), "{drawn:?}");
    assert!(drawn.contains("Space\u{a0}flip"), "{drawn:?}");
    press(&mut screen, KeyCode::Char(' '));
    press(&mut screen, KeyCode::Char(' '));
    press(&mut screen, KeyCode::Enter);
    assert!(
        screen
            .asking
            .as_ref()
            .is_some_and(|asking| asking.typing.is_none())
    );
    press(&mut screen, KeyCode::Enter);
    let call = wait(&log, "ui_call");
    assert_eq!(call["node"], "add");
    assert_eq!(
        call["context"],
        json!({"fields": {"name": "lee", "url": "https://lee.example/i.json", "review": "true"}})
    );
}

#[test]
fn an_ask_s_multiline_field_is_written_in_the_editor_and_sent_with_its_lines() {
    let (mut screen, log) = show_apps();
    screen.view.as_mut().unwrap().focus = Some("add".into());
    press(&mut screen, KeyCode::Enter);
    let ask = crate::plugin_page::Ask::of(
        &json!({"text": "What to skip", "choices": [{"label": "Save", "on": {"action": "source_add"}}],
            "fields": [{"id": "skip", "label": "Skipped", "kind": "multiline",
                "value": "node_modules\ntarget"}]}),
        "Skip",
    )
    .unwrap();
    screen.asking.as_mut().unwrap().ask = ask;
    let drawn = draw(&screen, 120, 30);
    assert!(
        drawn.contains("node_modules") && drawn.contains("target"),
        "{drawn}"
    );
    // Letters do not type here; Enter hands the text to the editor, once.
    press(&mut screen, KeyCode::Char('x'));
    assert_eq!(screen.take_edit(), None);
    press(&mut screen, KeyCode::Enter);
    assert_eq!(screen.take_edit().as_deref(), Some("node_modules\ntarget"));
    assert_eq!(screen.take_edit(), None);
    let field = |screen: &Screen| screen.asking.as_ref().unwrap().ask.fields[0].value.clone();
    // Too long, or an editor that failed, leaves it as it was.
    screen.edited(Ok(Some("x".repeat(vendetta_kit::ui::MULTILINE_MAX + 1))));
    assert_eq!(field(&screen), "node_modules\ntarget");
    screen.edited(Ok(None));
    assert_eq!(field(&screen), "node_modules\ntarget");
    let lines: Vec<String> = (1..=9).map(|n| format!("path-{n}")).collect();
    screen.edited(Ok(Some(lines.join("\r\n"))));
    assert_eq!(field(&screen), lines.join("\n"));
    let drawn = draw(&screen, 120, 30);
    assert!(
        drawn.contains("path-6") && !drawn.contains("path-7"),
        "{drawn}"
    );
    assert!(drawn.contains("… 3 more lines"), "{drawn}");
    // Tab moves on to the choices; Enter sends the lines.
    press(&mut screen, KeyCode::Tab);
    press(&mut screen, KeyCode::Enter);
    let call = wait(&log, "ui_call");
    assert_eq!(
        call["context"],
        json!({"fields": {"skip": lines.join("\n")}})
    );
}

#[test]
fn a_nav_status_shows_in_its_tab_and_a_plugin_page_route_opens_that_tab() {
    let (mut screen, sender, _log) = screen();
    let path = format!(
        "{}/../../tests/fixtures/resources-nav.json",
        std::env::var("CARGO_MANIFEST_DIR").unwrap()
    );
    let mut resources: Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    resources["plugin"] = json!("resources");
    resources["badge"] = json!(3);
    sender
        .send(Read {
            contributions: Some(json!({"version": 1, "contributions": [
                {"plugin": "dashboard", "id": "overview", "slot": "nav", "label": "Overview",
                    "home": true, "on": {"page": "overview"}},
                resources,
            ]})),
            ..Read::default()
        })
        .unwrap();
    screen.poll();
    let shown = draw(&screen, 140, 30);
    // The status takes the badge's place, its tone's dot before it.
    assert!(shown.contains("Resources ● 88%"), "{shown}");
    assert!(!shown.contains("Resources 3"), "{shown}");
    // The Overview's Hosts row opens the plugin's page as its tab does.
    let route = crate::plugin_page::on(
        &json!({"navigate": {"plugin_page": {"plugin": "resources", "page": "resources"}}}),
    )
    .unwrap();
    screen.follow("dashboard", route, "strip:resources", None);
    assert_eq!(
        *screen.wanted.lock().unwrap(),
        Some(Shown {
            plugin: "resources".into(),
            page: "resources".into()
        })
    );
    // Esc comes back to the Overview.
    assert!(screen.go_back());
    assert_eq!(screen.shown.as_ref().unwrap().page, "overview");
}

#[test]
fn g_then_a_plugin_pages_letter_opens_it_on_the_overview_as_in_chats() {
    let (mut screen, sender, _log) = screen();
    sender
        .send(Read {
            contributions: Some(json!({"version": 1, "contributions": [
                {"plugin": "dashboard", "id": "overview", "slot": "nav", "label": "Overview",
                    "home": true, "on": {"page": "overview"}},
                {"plugin": "diff", "id": "diff", "slot": "nav", "label": "Diff", "letter": "g", "on": {"page": "changes"}},
                {"plugin": "resources", "id": "res", "slot": "nav", "label": "Resources", "key": "F", "letter": "f",
                    "on": {"page": "resources"}},
            ]})),
            ..Read::default()
        })
        .unwrap();
    until(&mut screen, |screen| screen.contributions.len() == 3);
    let letters = screen.nav_letters();
    assert_eq!(letters.len(), 2, "{letters:?}");
    let resources = letters.iter().find(|n| n.plugin == "resources").unwrap();
    // The worker's letter.
    assert_eq!(resources.letter, 'f');
    press(&mut screen, KeyCode::Char('g'));
    press(&mut screen, KeyCode::Char(resources.letter));
    assert_eq!(
        *screen.wanted.lock().unwrap(),
        Some(Shown {
            plugin: "resources".into(),
            page: "resources".into()
        })
    );
    // A letter no page has says so, and does nothing else.
    let free = ('a'..='z')
        .find(|c| letters.iter().all(|n| n.letter != *c))
        .unwrap();
    press(&mut screen, KeyCode::Char('g'));
    press(&mut screen, KeyCode::Char(free));
    assert!(
        screen
            .status
            .as_ref()
            .is_some_and(|(text, _)| text.contains("No plugin page")),
        "{:?}",
        screen.status
    );
    press(&mut screen, KeyCode::Char('?'));
    let shown = draw(&screen, 200, 60);
    let help = format!("g {}", resources.letter);
    assert!(
        shown.contains(&help) && shown.contains("Resources"),
        "{shown}"
    );
}

#[test]
fn a_page_is_read_while_the_colours_are_not_answered_yet() {
    let folder = tempfile::tempdir().unwrap();
    let socket = folder.path().join("tmux");
    let worker = crate::server::fake::Worker::serve(&socket);
    let page = crate::plugin_page::tests::dashboard();
    worker.reply("ui_page", serde_json::to_value(page).unwrap());
    let (answer, held) = mpsc::channel::<()>();
    worker.answer("project_colors", move |_| {
        let _ = held.recv();
        Ok(json!({}))
    });
    let (sender, results) = mpsc::sync_channel(8);
    let (_refresh, requests) = mpsc::sync_channel(1);
    let wanted = Mutex::new(Some(Shown {
        plugin: "dashboard".into(),
        page: "overview".into(),
    }));
    let stop = AtomicBool::new(false);
    let read = std::thread::scope(|scope| {
        let (socket, sender, wanted, stop) = (&socket, &sender, &wanted, &stop);
        scope.spawn(move || watch(socket, sender, &requests, wanted, stop, None));
        let read = results.recv_timeout(Duration::from_secs(5));
        stop.store(true, Ordering::Release);
        drop(answer);
        read
    });
    assert!(read.is_ok_and(|read| matches!(read.page, Some((_, Ok(Some(_)))))));
}
