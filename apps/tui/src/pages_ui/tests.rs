use super::*;
use ratatui::{Terminal, backend::TestBackend};

type Log = Arc<Mutex<Vec<(String, Value)>>>;

fn agents() -> Value {
    json!({"agents": [
        {"id": "a1", "process_key": "p:ask", "pid": 100, "state": "input"},
        {"id": "a2", "process_key": "p:one", "pid": 100, "state": "running"},
    ]})
}

/// A screen fed by hand, its calls recorded, on the dashboard-shaped page.
fn screen() -> (Screen, mpsc::SyncSender<Read>, Log) {
    let (sender, results) = mpsc::sync_channel(8);
    let (refresh, _requests) = mpsc::sync_channel(8);
    let log: Log = Arc::default();
    let mut screen = Screen::with(results, refresh, Worker::Log(log.clone(), agents()), false);
    sender
        .send(Read {
            contributions: Some(json!({"version": 1, "contributions": [
                {"plugin": "dashboard", "id": "overview", "slot": "nav", "label": "Overview",
                    "badge": 1, "home": true, "modes": ["advanced"], "on": {"page": "overview"}},
                {"plugin": "diff", "id": "diff", "slot": "nav", "label": "Diff", "on": {"page": "changes"}},
                {"plugin": "simple", "id": "s", "slot": "nav", "label": "Simple only",
                    "modes": ["simple"], "on": {"page": "s"}},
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
    IconSet::detect(muxscope_ui_common::icons::Icons::Text)
}

fn draw(screen: &Screen, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| screen.draw(frame, &Keys::default(), &icons(), None))
        .unwrap();
    let buffer = terminal.backend().buffer().clone();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol().to_owned())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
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
    // Advanced mode's nav entries, the home one first, with its badge.
    assert!(
        shown.contains("Overview 1") && shown.contains("Diff"),
        "{shown}"
    );
    assert!(!shown.contains("Simple only"), "{shown}");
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
        Outcome::NewAgent(None)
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
}
