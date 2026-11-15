use super::*;
use ratatui::{Terminal, backend::TestBackend};
use serde_json::json;

/// A page shaped as the dashboard's: a header with search and a button,
/// a filter bar, a notice, three lanes of cards, and a strip.
pub(crate) fn dashboard() -> Page {
    let agent = |key: &str, project: &str, state: &str, title: &str| {
        json!({"kind": "agent", "facets": {"project": [project]},
            "search": [title, project],
            "agent": {"title": title, "project": project, "provider": "claude", "state": state,
                "detail": format!("{title} detail"), "updated_ms": 0, "pane": format!("%{key}"),
                "pid": 100, "process_key": format!("p:{key}"), "conversation_key": format!("c:{key}")}})
    };
    let nodes = json!({
        "top": {"kind": "stack", "children": ["head", "filters", "notices", "lanes", "strip", "mystery"]},
        "head": {"kind": "header", "title": "Overview", "subtitle": "1 agent needs you", "search": true,
            "trailing": ["new"]},
        "new": {"kind": "button", "label": "New agent", "icon": {"symbol": "plus"}, "style": "primary",
            "on": {"navigate": {"new_agent": {}}}},
        "filters": {"kind": "filter_bar", "facets": [{"id": "project", "label": "Project", "style": "chips",
            "options": [{"value": "web", "label": "web"}, {"value": "api", "label": "api"}]}]},
        "notices": {"kind": "list", "style": "notices", "children": ["notice:a"]},
        "notice:a": {"kind": "notice", "kicker": "Failed", "text": "nightly did not run", "tone": "alarm",
            "on": {"navigate": {"schedule": {"id": "nightly"}}}},
        "lanes": {"kind": "lanes", "open": "lane:working", "children": ["lane:needs", "lane:working", "lane:ready"]},
        "lane:needs": {"kind": "lane", "id": "needs", "title": "Needs you", "state": "question", "tone": "ask",
            "count": "visible", "empty": "Nothing needs you", "children": ["agent:ask"]},
        "lane:working": {"kind": "lane", "id": "working", "title": "Working", "state": "running",
            "count": "visible", "empty": "Nothing running", "children": ["agent:one", "agent:two"]},
        "lane:ready": {"kind": "lane", "id": "ready", "title": "Ready", "state": "idle",
            "count": "visible", "empty": "Nothing ready", "children": []},
        "agent:ask": agent("ask", "web", "question", "Ask me"),
        "agent:one": agent("one", "web", "running", "First worker"),
        "agent:two": agent("two", "api", "running", "Second worker"),
        "strip": {"kind": "stack", "axis": "row", "style": "strip", "children": ["strip:next"]},
        "strip:next": {"kind": "row", "kicker": "Next", "title": "build",
            "spans": [{"time": 0, "style": "run"}], "on": {"navigate": {"schedules": {}}}},
        "mystery": {"kind": "hologram", "text": "never drawn"},
    });
    let mut page = Page {
        rev: 1,
        title: "Overview".into(),
        root: "top".into(),
        nodes: serde_json::from_value(nodes).unwrap(),
    };
    page.nodes.get_mut("agent:ask").unwrap()["answers"] = json!(true);
    page
}

fn look<'a>(
    icons: &'a IconSet,
    teams: &'a team::Roster,
    colors: &'a HashMap<(String, Option<String>), u8>,
    answered: &'a HashSet<String>,
) -> Look<'a> {
    Look {
        icons,
        now: Utc::now(),
        teams,
        colors,
        answers: None,
        answered,
    }
}

fn screen(view: &View, width: u16, height: u16) -> String {
    let icons = IconSet::detect(muxscope_ui_common::icons::Icons::Text);
    let (teams, colors, answered) = (team::Roster::default(), HashMap::new(), HashSet::new());
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| {
            view.draw(
                frame,
                frame.area(),
                &look(&icons, &teams, &colors, &answered),
            )
        })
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

fn step(view: &mut View, direction: Direction) {
    let icons = IconSet::detect(muxscope_ui_common::icons::Icons::Text);
    let (teams, colors, answered) = (team::Roster::default(), HashMap::new(), HashSet::new());
    view.step(direction, &look(&icons, &teams, &colors, &answered));
}

#[test]
fn a_wide_page_draws_its_layouts_and_skips_what_it_does_not_know() {
    let view = View::new(dashboard(), Filter::default());
    let shown = screen(&view, 140, 30);
    for expected in [
        "Overview",
        "1 agent needs you",
        "+ New agent",
        "Project: all",
        "Failed nightly did not run",
        "Needs you 1",
        "Working 2",
        "Ready 0",
        "Nothing ready",
        "Ask me",
        "First worker",
        "Second worker",
        "Next build",
    ] {
        assert!(shown.contains(expected), "{expected}\n{shown}");
    }
    assert!(!shown.contains("never drawn"), "{shown}");
    // Every card, the button, the notice, and the strip's part take the focus.
    let focusable: Vec<String> = view.focusable().into_iter().map(|(key, _)| key).collect();
    for key in [
        "new",
        "notice:a",
        "agent:ask",
        "agent:one",
        "agent:two",
        "strip:next",
    ] {
        assert!(
            focusable.iter().any(|known| known == key),
            "{key}: {focusable:?}"
        );
    }
}

#[test]
fn a_required_node_it_cannot_draw_asks_for_an_update() {
    let mut page = dashboard();
    page.nodes.get_mut("mystery").unwrap()["required"] = json!(true);
    let shown = screen(&View::new(page, Filter::default()), 100, 10);
    assert!(
        shown.contains("Update Muxscope to see this page."),
        "{shown}"
    );
}

#[test]
fn filters_and_search_narrow_the_lanes_and_their_counts() {
    let mut view = View::new(dashboard(), Filter::default());
    view.pick(&[("project".to_owned(), vec!["api".to_owned()])].into());
    let shown = screen(&view, 140, 30);
    assert!(
        shown.contains("Working 1") && shown.contains("Needs you 0"),
        "{shown}"
    );
    assert!(
        shown.contains("Second worker") && !shown.contains("First worker"),
        "{shown}"
    );
    assert!(shown.contains("Project: api"), "{shown}");
    view.set_filter(Filter {
        query: "first".into(),
        ..Filter::default()
    });
    let shown = screen(&view, 140, 30);
    assert!(
        shown.contains("First worker") && !shown.contains("Second worker"),
        "{shown}"
    );
    assert!(shown.contains("/ first"), "{shown}");
}

#[test]
fn arrows_move_along_a_lane_and_between_lanes_as_the_apps_do() {
    let mut view = View::new(dashboard(), Filter::default());
    screen(&view, 140, 30);
    // The first card takes the focus.
    step(&mut view, Direction::Down);
    assert_eq!(view.focus.as_deref(), Some("agent:ask"));
    step(&mut view, Direction::Right);
    assert_eq!(view.focus.as_deref(), Some("agent:one"));
    step(&mut view, Direction::Down);
    assert_eq!(view.focus.as_deref(), Some("agent:two"));
    // Ready has no card: Right skips past it to nothing, so the focus
    // goes to the nearest node that way, if any.
    step(&mut view, Direction::Left);
    assert_eq!(
        view.focus.as_deref(),
        Some("agent:ask"),
        "the same index or the last"
    );
    // Up from a lane's first card goes to what lies above it.
    step(&mut view, Direction::Up);
    assert_eq!(view.focus.as_deref(), Some("notice:a"));
    assert_eq!(
        view.activate(),
        Some(Act::Follow(
            On::Navigate(Route::Schedule("nightly".into())),
            "notice:a".into(),
            None
        ))
    );
}

#[test]
fn a_narrow_page_shows_one_lane_under_tabs_and_left_and_right_switch_it() {
    let mut view = View::new(dashboard(), Filter::default());
    let shown = screen(&view, 60, 30);
    // It opens on the lane the page names, with each lane's count.
    assert!(
        shown.contains("Needs you 1") && shown.contains("Working 2"),
        "{shown}"
    );
    assert!(
        shown.contains("First worker") && !shown.contains("Ask me"),
        "{shown}"
    );
    // Its filter bar is a key's, and the button shows wide only when asked.
    assert!(!shown.contains("Project: all"), "{shown}");
    step(&mut view, Direction::Down);
    assert_eq!(view.focus.as_deref(), Some("agent:one"));
    step(&mut view, Direction::Left);
    let shown = screen(&view, 60, 30);
    assert_eq!(view.focus.as_deref(), Some("agent:ask"));
    assert!(
        shown.contains("Ask me") && !shown.contains("First worker"),
        "{shown}"
    );
    step(&mut view, Direction::Right);
    step(&mut view, Direction::Right);
    let shown = screen(&view, 60, 30);
    assert!(shown.contains("Nothing ready"), "{shown}");
}

#[test]
fn a_lane_scrolls_to_keep_the_focus_in_view() {
    let mut page = dashboard();
    let mut children = Vec::new();
    for index in 0..12 {
        let key = format!("agent:many{index}");
        let mut card = page.nodes["agent:one"].clone();
        card["agent"]["title"] = json!(format!("Card {index:02}"));
        page.nodes.insert(key.clone(), card);
        children.push(key);
    }
    page.nodes.get_mut("lane:working").unwrap()["children"] = json!(children);
    let mut view = View::new(page, Filter::default());
    let shown = screen(&view, 140, 24);
    assert!(
        shown.contains("Card 00") && !shown.contains("Card 11"),
        "{shown}"
    );
    assert!(shown.contains("more"), "{shown}");
    view.focus = Some("agent:many11".into());
    let shown = screen(&view, 140, 24);
    assert!(
        shown.contains("Card 11") && !shown.contains("Card 00"),
        "{shown}"
    );
    assert!(shown.contains("↑"), "{shown}");
}

#[test]
fn what_enter_does_follows_the_node() {
    let mut page = dashboard();
    page.nodes.insert(
        "danger".into(),
        json!({"kind": "button", "label": "Reset", "confirm": "Reset everything?",
            "on": {"action": "reset"}}),
    );
    let mut view = View::new(page, Filter::default());
    view.focus = Some("new".into());
    assert_eq!(
        view.activate(),
        Some(Act::Follow(
            On::Navigate(Route::NewAgent(None)),
            "new".into(),
            None
        ))
    );
    view.focus = Some("danger".into());
    assert_eq!(
        view.activate(),
        Some(Act::Confirm(
            "Reset everything?".into(),
            On::Action,
            "danger".into()
        ))
    );
    view.focus = Some("agent:one".into());
    assert_eq!(view.activate(), Some(Act::Open("agent:one".into())));
}

#[test]
fn ons_and_routes_read_as_the_chooser_follows_them() {
    assert_eq!(on(&json!({"page": "diff"})), Some(On::Page("diff".into())));
    assert_eq!(on(&json!({"action": "x", "args": {}})), Some(On::Action));
    assert_eq!(
        on(&json!({"navigate": {"project": {"name": "web", "person": "ana"}}})),
        Some(On::Navigate(Route::Project {
            name: "web".into(),
            person: Some("ana".into())
        }))
    );
    assert_eq!(
        on(&json!({"filter": {"team": ["k"]}})),
        Some(On::Filter(
            [("team".to_owned(), vec!["k".to_owned()])].into()
        ))
    );
    // A chat or its terminal is its agent's pane here.
    assert_eq!(
        on(&json!({"navigate": {"chat": {"topic": "t"}}})),
        Some(On::Navigate(Route::Chat("t".into())))
    );
    assert_eq!(
        on(&json!({"navigate": {"settings": {}}})),
        Some(On::Navigate(Route::Settings))
    );
    assert_eq!(
        on(&json!({"url": "https://git.example/pr/1"})),
        Some(On::Url("https://git.example/pr/1".into()))
    );
    assert_eq!(on(&json!({"url": "http://git.example"})), None);
    // An app page the chooser has not: the node is skipped.
    assert_eq!(on(&json!({"navigate": {"people": {}}})), None);
    assert!(!drawable(
        &json!({"kind": "row", "on": {"navigate": {"people": {}}}})
    ));
    assert!(drawable(&json!({"kind": "row"})));
    assert!(!drawable(&json!({"kind": "carousel"})));
}

#[test]
fn times_are_worded_as_the_chooser_words_them() {
    let now = Utc::now();
    let ms = now.timestamp_millis();
    assert_eq!(ago(ms - 5 * 60_000, now), "5m");
    assert_eq!(ago(0, now), "");
    assert_eq!(
        when(ms, false, now),
        DateTime::from_timestamp_millis(ms)
            .unwrap()
            .with_timezone(&Local)
            .format("%H:%M")
            .to_string()
    );
    assert_eq!(when(ms, true, now), "today");
}

#[test]
fn with_no_cards_a_notice_is_selected_before_a_button() {
    let mut page = dashboard();
    for lane in ["lane:needs", "lane:working"] {
        page.nodes.get_mut(lane).unwrap()["children"] = json!([]);
    }
    let mut view = View::new(page, Filter::default());
    screen(&view, 140, 30);
    step(&mut view, Direction::Down);
    assert_eq!(view.focus.as_deref(), Some("notice:a"));
}

#[test]
fn a_drawn_page_opens_on_its_first_card_and_keeps_a_selection() {
    let mut view = View::new(dashboard(), Filter::default());
    view.settle();
    assert_eq!(view.focus, None, "nothing is drawn yet");
    screen(&view, 140, 30);
    view.settle();
    assert_eq!(view.focus.as_deref(), Some("agent:ask"));
    view.focus = Some("agent:two".into());
    view.settle();
    assert_eq!(view.focus.as_deref(), Some("agent:two"));
}
