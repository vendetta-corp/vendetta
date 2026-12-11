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
    static ASKS: std::sync::LazyLock<HashMap<String, crate::secrets_ui::Ask>> =
        std::sync::LazyLock::new(HashMap::new);
    Look {
        icons,
        now: Utc::now(),
        teams,
        colors,
        answers: None,
        answered,
        asks: &ASKS,
    }
}

fn screen(view: &View, width: u16, height: u16) -> String {
    let icons = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    let (teams, colors, answered) = (team::Roster::default(), HashMap::new(), HashSet::new());
    crate::test_support::screen(width, height, |frame| {
        view.draw(
            frame,
            frame.area(),
            &look(&icons, &teams, &colors, &answered),
        )
    })
}

fn step(view: &mut View, direction: Direction) {
    let icons = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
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
        shown.contains("Update Vendetta to see this page."),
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
            On::Navigate(Route::NewAgent {
                project: None,
                draft: None
            }),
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
fn a_worker_on_a_replaced_build_shows_first_with_nothing_to_select() {
    let mut page = dashboard();
    page.nodes.insert(
        "notice:worker".into(),
        json!({"kind": "notice", "kicker": "Restart the worker", "tone": "alarm",
            "text": "It still runs the old build"}),
    );
    page.nodes.get_mut("notices").unwrap()["children"] = json!(["notice:worker", "notice:a"]);
    for lane in ["lane:needs", "lane:working"] {
        page.nodes.get_mut(lane).unwrap()["children"] = json!([]);
    }
    let mut view = View::new(page, Filter::default());
    let shown = screen(&view, 140, 30);
    let at = |text: &str| {
        shown
            .find(text)
            .unwrap_or_else(|| panic!("{text}\n{shown}"))
    };
    assert!(
        at("Restart the worker") < at("nightly did not run"),
        "{shown}"
    );
    assert!(shown.contains("It still runs the old build"));
    // It opens nothing, so the selection passes over it.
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

/// A page shaped as a change's: a header, the views, a file tree in two
/// parts, a file with two hunks and threads, a folded lockfile, and a
/// lazy file. Its root names the agent's chat.
pub(crate) fn change() -> Page {
    let lock: Vec<Value> = (0..60)
        .map(|n| json!(["+", format!("lock line {n}")]))
        .collect();
    let labels = json!(["new 40", "old 41", "new 41", "new 42", "new 43"]);
    let nodes = json!({
        "top": {"kind": "stack", "axis": "column", "chat_key": "c:one",
            "children": ["head", "views", "tree", "files"]},
        "head": {"kind": "header", "title": "Retry logins", "subtitle": "r2 · 3 files"},
        "views": {"kind": "segmented", "label": "View", "options": [
            {"label": "Branch vs base", "count": 3, "selected": true},
            {"label": "Commits", "count": 2, "on": {"page": "change-1-commits"}},
            {"label": "Uncommitted", "on": {"page": "change-1-work"}}]},
        "tree": {"kind": "file_tree", "parts": ["tree:2"], "entries": [
            {"path": "src/auth.rs", "status": "modified", "add": 2, "del": 1, "node": "f:0"},
            {"path": "Cargo.lock", "status": "modified", "add": 60, "del": 0, "node": "f:1"}]},
        "tree:2": {"kind": "file_tree", "entries": [
            {"path": "src/big.rs", "status": "added", "add": 900, "del": 0, "node": "f:2"}]},
        "files": {"kind": "stack", "axis": "column", "children": ["f:0", "f:1", "f:2"]},
        "f:0": {"kind": "diff_file", "path": "src/auth.rs", "status": "modified", "add": 2, "del": 1,
            "children": ["h:0:0", "h:0:1", "t:1", "t:2"], "mark": {"item": "change 1 r2 · src/auth.rs"}},
        "h:0:0": {"kind": "diff_hunk", "header": "@@ -40,4 +40,5 @@ fn retry()", "old_start": 40,
            "new_start": 40, "lines": [[" ", "fn retry() {"], ["-", "    let n = 2;"], ["+", "\tlet n = 3;"],
            ["+", "    loop {"], [" ", "}"]],
            "mark": {"item": "change 1 r2 · src/auth.rs", "labels": labels}},
        "h:0:1": {"kind": "diff_hunk", "lines": [[" ", "// the end"]],
            "mark": {"item": "change 1 r2 · src/auth.rs", "labels": ["new 45"]}},
        "t:1": {"kind": "thread", "anchor": {"node": "h:0:0", "line": 2}, "number": 1, "state": "open",
            "items": [{"who": "owner", "text": "Why three?"}, {"who": "agent", "text": "It matches the config."}]},
        "t:2": {"kind": "thread", "anchor": {"node": "f:0"}, "number": 2, "state": "outdated",
            "kicker": "on r1", "items": [{"who": "owner", "text": "Split this file"}]},
        "f:1": {"kind": "diff_file", "path": "Cargo.lock", "status": "modified", "add": 60, "del": 0,
            "collapsed": true, "reason": "lockfile", "children": ["h:1:0"]},
        "h:1:0": {"kind": "diff_hunk", "header": "@@ -1,0 +1,60 @@", "old_start": 1, "new_start": 1,
            "lines": lock},
        "f:2": {"kind": "diff_file", "path": "src/big.rs", "status": "added", "add": 900, "del": 0,
            "lazy": true, "children": [], "actions": [{"label": "Load", "on": {"action": "load"}}],
            "mark": {"item": "change 1 r2 · src/big.rs"}},
    });
    Page {
        rev: 1,
        title: "Retry logins".into(),
        root: "top".into(),
        nodes: serde_json::from_value(nodes).unwrap(),
    }
}

fn spot(view: &View) -> (Option<&str>, Option<usize>) {
    (view.focus.as_deref(), view.cursor)
}

#[test]
fn a_change_draws_as_a_document_of_its_views_tree_files_lines_and_threads() {
    let view = View::new(change(), Filter::default());
    let shown = screen(&view, 120, 60);
    for expected in [
        "Retry logins",
        "Branch vs base 3",
        " Commits 2 ",
        "▾ src/",
        "M auth.rs  +2 −1",
        "A big.rs  +900 −0",
        "▾ M src/auth.rs",
        "@@ -40,4 +40,5 @@ fn retry()",
        " 40  40   fn retry() {",
        " 41     − ",
        "     41 +     let n = 3;",
        "Why three?",
        "Agent",
        "It matches the config.",
        "Outdated on r1",
        "Split this file",
        " 43  44   // the end",
        "▸ M Cargo.lock  Lockfile  +60 −0",
        "▾ A src/big.rs",
        "Its lines load when you open it.",
    ] {
        assert!(shown.contains(expected), "{expected}\n{shown}");
    }
    assert!(
        !shown.contains("lock line"),
        "a folded file shows no lines\n{shown}"
    );
    // The thread sits under its line, and the continued hunk's numbers go on.
    let lines: Vec<&str> = shown.lines().collect();
    let at = |text: &str| lines.iter().position(|line| line.contains(text)).unwrap();
    assert!(at("let n = 3;") < at("Why three?") && at("Why three?") < at("loop {"));
    // The lazy file in view wants its lines.
    assert_eq!(*view.wanted.borrow(), ["f:2"]);
}

#[test]
fn the_focus_walks_rows_and_lines_folds_files_and_follows_the_tree() {
    let mut view = View::new(change(), Filter::default());
    screen(&view, 120, 20);
    view.settle();
    assert_eq!(
        spot(&view),
        (Some("f:0"), None),
        "it opens on the first file"
    );
    view.focus = None;
    // The control's options, then the tree's files, then the files.
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("views"), Some(1)));
    step(&mut view, Direction::Right);
    assert_eq!(spot(&view), (Some("views"), Some(2)));
    assert!(matches!(
        view.activate(),
        Some(Act::Follow(On::Page(page), _, None)) if page == "change-1-work"
    ));
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("tree"), Some(0)));
    // big.rs is under src/, before Cargo.lock.
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("tree"), Some(2)));
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("tree"), Some(1)));
    // Enter on the lockfile opens it on top.
    assert_eq!(view.activate(), None);
    assert_eq!(spot(&view), (Some("f:1"), None));
    view.settle_top();
    let shown = screen(&view, 120, 20);
    view.settle_top();
    let shown = if shown
        .lines()
        .next()
        .unwrap_or_default()
        .contains("Cargo.lock")
    {
        shown
    } else {
        screen(&view, 120, 20)
    };
    assert!(
        shown.lines().next().unwrap().contains("▾ M Cargo.lock"),
        "{shown}"
    );
    assert!(shown.contains("lock line 0"), "{shown}");
    // Down walks its lines; Left from a line goes to its header, and folds it.
    step(&mut view, Direction::Down);
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("h:1:0"), Some(1)));
    step(&mut view, Direction::Left);
    assert_eq!(spot(&view), (Some("f:1"), None));
    step(&mut view, Direction::Left);
    assert!(!screen(&view, 120, 20).contains("lock line 0"));
    step(&mut view, Direction::Right);
    assert!(screen(&view, 120, 20).contains("lock line 0"));
    // The next and previous file.
    view.next_file(true);
    assert_eq!(spot(&view), (Some("f:2"), None));
    view.next_file(false);
    assert_eq!(spot(&view), (Some("f:1"), None));
}

/// A change's Branch view at its latest of three revisions, as the plugin
/// sends it: the views with a short label, then the revision picker.
fn revisions() -> Page {
    let nodes = json!({
        "top": {"kind": "stack", "axis": "column", "children": ["head", "views", "revisions", "tree"]},
        "head": {"kind": "header", "title": "Retry logins", "subtitle": "retry → main · Open"},
        "views": {"kind": "segmented", "label": "Views", "options": [
            {"label": "Branch vs main", "short": "Branch", "selected": true},
            {"label": "Commits", "count": 3, "on": {"page": "commits-1-r3"}},
            {"label": "Uncommitted", "count": 2, "on": {"page": "work-1"}}]},
        "revisions": {"kind": "picker", "label": "Revision", "options": [
            {"label": "Revision 3 · latest", "selected": true,
                "spans": [{"text": "3 commits", "faint": true}, {"text": "+9 −2", "mono": true}]},
            {"label": "Revision 2", "spans": [{"text": "2 commits", "faint": true}], "on": {"page": "change-1-r2"}},
            {"label": "Revision 1", "spans": [{"text": "1 commit", "faint": true}], "on": {"page": "change-1-r1"}}]},
        "tree": {"kind": "file_tree", "entries": [
            {"path": "src/auth.rs", "status": "modified", "add": 2, "del": 1}]},
    });
    Page {
        rev: 1,
        title: "Retry logins".into(),
        root: "top".into(),
        nodes: serde_json::from_value(nodes).unwrap(),
    }
}

#[test]
fn the_views_read_short_where_their_full_labels_do_not_fit() {
    let view = View::new(revisions(), Filter::default());
    let wide = screen(&view, 120, 20);
    assert!(
        wide.contains(" Branch vs main │ Commits 3 │ Uncommitted 2 "),
        "{wide}"
    );
    let narrow = screen(&view, 44, 20);
    assert!(
        narrow.contains(" Branch │ Commits 3 │ Uncommitted 2 "),
        "{narrow}"
    );
    assert!(!narrow.contains("Branch vs"), "{narrow}");
}

#[test]
fn a_picker_opens_its_options_and_enter_picks_one_in_the_page_s_place() {
    let mut view = View::new(revisions(), Filter::default());
    let closed = screen(&view, 120, 20);
    assert!(
        closed.contains("Revision  Revision 3 · latest ▾"),
        "{closed}"
    );
    assert!(
        !closed.contains("Revision 2"),
        "closed, it shows only the chosen one\n{closed}"
    );
    view.focus = None;
    // The views' options, then the picker.
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("views"), Some(1)));
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("revisions"), None));
    // Enter opens it on the chosen one; each option is a row with its spans.
    assert_eq!(view.activate(), None);
    assert_eq!(spot(&view), (Some("revisions"), Some(0)));
    let open = screen(&view, 120, 20);
    for expected in [
        "Revision 3 · latest ▴",
        "✓ Revision 3 · latest  3 commits +9 −2",
        "  Revision 2  2 commits",
        "  Revision 1  1 commit",
    ] {
        assert!(open.contains(expected), "{expected}\n{open}");
    }
    let lines: Vec<&str> = open.lines().collect();
    let at = |text: &str| lines.iter().position(|line| line.contains(text)).unwrap();
    assert!(at("✓ Revision 3") < at("Revision 2") && at("Revision 2") < at("Revision 1  1"));
    // Down to Revision 2; Enter opens its page in this one's place.
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("revisions"), Some(1)));
    assert_eq!(view.activate(), Some(Act::Swap("change-1-r2".into())));
    assert_eq!(spot(&view), (Some("revisions"), None));
    assert!(screen(&view, 120, 20).contains("Revision 3 · latest ▾"));
    // Enter on the chosen one only closes the list.
    view.activate();
    screen(&view, 120, 20);
    assert_eq!(spot(&view), (Some("revisions"), Some(0)));
    assert_eq!(view.activate(), None);
    assert!(!screen(&view, 120, 20).contains("Revision 2"));
}

#[test]
fn a_way_back_is_left_out_since_esc_goes_back() {
    let mut page = revisions();
    let nodes = &mut page.nodes;
    nodes.insert(
        "back".into(),
        json!({"kind": "button", "label": "Back to commits", "style": "ghost", "back": true,
            "on": {"page": "commits-1"}}),
    );
    nodes.insert(
        "other".into(),
        json!({"kind": "button", "label": "Show more", "on": {"action": "more"}}),
    );
    nodes.get_mut("top").unwrap()["children"] = json!(["head", "back", "other", "tree"]);
    let shown = screen(&View::new(page, Filter::default()), 120, 20);
    assert!(!shown.contains("Back to commits"), "{shown}");
    assert!(shown.contains("Show more"), "{shown}");
}

#[test]
fn a_long_page_scrolls_with_its_file_header_on_top() {
    let mut view = View::new(change(), Filter::default());
    view.opened.insert("f:1".into(), true);
    screen(&view, 120, 12);
    view.focus = Some("h:1:0".into());
    view.cursor = Some(30);
    view.follow.set(true);
    let shown = screen(&view, 120, 12);
    let lines: Vec<&str> = shown.lines().collect();
    assert!(
        lines[0].contains("Cargo.lock"),
        "the file's header stays on top\n{shown}"
    );
    assert!(shown.contains("lock line 30"), "{shown}");
    assert!(!shown.contains("Retry logins"));
    // Page up and down move a screenful, the focus to what is in view.
    view.page(false, &test_look());
    let shown = screen(&view, 120, 12);
    assert!(!shown.contains("lock line 30"), "{shown}");
    view.end(false, &test_look());
    assert!(screen(&view, 120, 12).contains("Retry logins"));
    view.end(true, &test_look());
    assert!(screen(&view, 120, 12).contains("big.rs"));
}

#[test]
fn a_line_starts_a_mark_and_a_lazy_file_asks_for_its_lines() {
    let mut view = View::new(change(), Filter::default());
    screen(&view, 120, 60);
    view.focus = Some("h:0:0".into());
    view.cursor = Some(1);
    assert_eq!(view.activate(), Some(Act::Mark));
    // A pick across lines shows; a draft shows its number on its first line.
    view.marking = Some(("h:0:0".into(), 1));
    view.cursor = Some(3);
    view.drafts.push(vendetta_kit::diffs::Draft {
        node: "h:0:1".into(),
        line: Some(0),
        end_line: None,
        note: "end it".into(),
    });
    view.changed();
    let shown = screen(&view, 120, 60);
    assert!(shown.contains(" 1 43  44   // the end"), "{shown}");
    assert_eq!(view.load("f:2"), Some(On::Action));
    assert!(screen(&view, 120, 60).contains("Loading…"));
    // Its lines come by patch: it loads no longer.
    let mut page = view.page.clone();
    page.nodes.get_mut("f:2").unwrap()["children"] = json!(["h:2:0"]);
    page.nodes.insert(
        "h:2:0".into(),
        json!({"kind": "diff_hunk", "old_start": 0, "new_start": 1, "lines": [["+", "big"]]}),
    );
    view.set_page(page);
    assert!(view.loading.is_empty());
    assert!(screen(&view, 120, 60).contains("+ big"));
}

fn test_look() -> Look<'static> {
    use std::sync::OnceLock;
    static ICONS: OnceLock<IconSet> = OnceLock::new();
    static TEAMS: OnceLock<team::Roster> = OnceLock::new();
    static COLORS: OnceLock<HashMap<(String, Option<String>), u8>> = OnceLock::new();
    static ANSWERED: OnceLock<HashSet<String>> = OnceLock::new();
    look(
        ICONS.get_or_init(|| IconSet::detect(vendetta_ui_common::icons::Icons::Text)),
        TEAMS.get_or_init(team::Roster::default),
        COLORS.get_or_init(HashMap::new),
        ANSWERED.get_or_init(HashSet::new),
    )
}

#[test]
fn a_long_notice_wraps_under_its_kicker_in_a_document() {
    let mut page = change();
    page.nodes.insert(
        "note".into(),
        json!({"kind": "notice", "kicker": "Not committed yet", "tone": "ask",
            "text": "Staged, unstaged, and untracked changes in the work tree. They are never part of a revision."}),
    );
    page.nodes.get_mut("top").unwrap()["children"] = json!(["head", "note", "files"]);
    let view = View::new(page, Filter::default());
    let shown = screen(&view, 60, 30);
    let lines: Vec<&str> = shown.lines().collect();
    let at = lines
        .iter()
        .position(|line| line.contains("Not committed yet"))
        .unwrap();
    assert!(lines[at].contains("Staged, unstaged"), "{shown}");
    assert!(
        lines[at + 1].starts_with(&" ".repeat(" Not committed yet ".len())),
        "its next line sits under the text\n{shown}"
    );
    assert!(shown.contains("revision."), "nothing is cut\n{shown}");
}

/// The worker's Secrets page as docs/dev/plugin-ui-secrets.md lists it: a
/// config change waiting, a provider, vault switches (one config's), YOLO
/// asking first, an allow entry of each kind, a grant, and the activity.
pub(crate) fn secrets_page() -> Page {
    let revoke = json!({"label": "Revoke", "on": {"action": "revoke", "args": {"grant": "g1"}},
        "ask": {"title": "Revoke this grant?",
            "text": "Release can no longer read GitHub PAT without asking you.",
            "choices": [{"label": "Revoke", "style": "destructive",
                "on": {"action": "revoke", "args": {"grant": "g1"}}}]}});
    // A grant ends at 18:30 today, local time.
    let until = Local::now()
        .date_naive()
        .and_hms_opt(18, 30, 0)
        .and_then(|at| at.and_local_timezone(Local).single())
        .map_or(0, |at| at.timestamp_millis());
    let nodes = json!({
        "top": {"kind": "stack", "children": ["head", "confirm", "providers", "vaults", "free",
            "grants", "approvals", "activity"]},
        "head": {"kind": "header", "title": "Secrets", "subtitle": "Config changes wait for you"},
        "confirm": {"kind": "section", "title": "Waiting for you",
            "children": ["confirm:note", "confirm:0", "confirm:button"]},
        "confirm:note": {"kind": "text", "style": "caption",
            "text": "config.toml changed what agents and plugins may read. It applies once you confirm."},
        "confirm:0": {"kind": "toggle_row", "title": "telegram · token",
            "detail": "pass://Vendetta/Telegram bot"},
        "confirm:button": {"kind": "button", "label": "Confirm", "style": "primary",
            "on": {"action": "confirm", "args": {"hash": "h1"}},
            "ask": {"text": "Plugins read these items, and agents get what the policy allows.",
                "choices": [{"label": "Confirm", "on": {"action": "confirm", "args": {"hash": "h1"}}}]}},
        "providers": {"kind": "section", "title": "Password managers", "children": ["provider:pass"]},
        "provider:pass": {"kind": "toggle_row", "title": "Proton Pass", "detail": "owner@example.test · pass://",
            "status": "Ready", "tone": "ok"},
        "vaults": {"kind": "section", "title": "Vaults agents see", "children": ["vault:pass:v1", "vault:pass:v2"]},
        "vault:pass:v1": {"kind": "toggle_row", "title": "Agents", "detail": "Proton Pass", "value": true,
            "locked": true, "status": "in config",
            "on": {"action": "agents_see", "args": {"scheme": "pass", "vault": "v1", "on": false}}},
        "vault:pass:v2": {"kind": "toggle_row", "title": "Deploys", "detail": "Proton Pass · read only",
            "value": false, "on": {"action": "agents_see", "args": {"scheme": "pass", "vault": "v2", "on": true}}},
        "free": {"kind": "section", "title": "Without asking", "children": ["yolo", "allow:a1"]},
        "yolo": {"kind": "toggle_row", "title": "YOLO",
            "detail": "Every read and save agents ask for in the vaults they see, without asking you. Still audited.",
            "value": false, "on": {"action": "yolo", "args": {"on": true}},
            "ask": {"text": "Agents get every item they ask for in the vaults they see.",
                "choices": [{"label": "Turn on YOLO", "style": "destructive",
                    "on": {"action": "yolo", "args": {"on": true}}}]}},
        "allow:a1": {"kind": "toggle_row", "title": "GitHub PAT",
            "detail": "pass://Agents/GitHub PAT · vendetta",
            "actions": [{"label": "Remove", "on": {"action": "allow_remove",
                "args": {"item": "pass://Agents/GitHub PAT", "projects": ["vendetta"]}}}]},
        "grants": {"kind": "section", "title": "Grants", "children": ["grant:g1"]},
        "grant:g1": {"kind": "toggle_row", "title": "GitHub PAT · password",
            "detail": "Release · this session",
            "spans": [{"text": "until"}, {"time": until, "style": "run"}], "actions": [revoke]},
        "approvals": {"kind": "section", "title": "Approve from", "children": ["approval:telegram"]},
        "approval:telegram": {"kind": "toggle_row", "title": "Telegram", "value": true,
            "on": {"action": "approvals", "args": {"platform": "telegram", "on": false}}},
        "activity": {"kind": "section", "title": "Activity", "children": ["activity:list"]},
        "activity:list": {"kind": "list", "empty": "Nothing yet", "children": ["audit:2", "audit:1"]},
        "audit:2": {"kind": "row", "title": "Read GitHub PAT", "project": {"name": "vendetta"},
            "spans": [{"text": "“Release”"}, {"text": "session"}, {"text": "gh"},
                {"text": "“publish v1.2”", "faint": true}, {"time": until, "style": "age"}]},
        "audit:1": {"kind": "row", "title": "Denied npm", "tone": "alarm",
            "spans": [{"text": "You"}, {"text": "secrets_denied"}]},
    });
    Page {
        rev: 1,
        title: "Secrets".into(),
        root: "top".into(),
        nodes: serde_json::from_value(nodes).unwrap(),
    }
}

#[test]
fn a_settings_page_draws_its_switches_rows_and_actions() {
    let mut view = View::new(secrets_page(), Filter::default());
    let shown = screen(&view, 100, 60);
    for expected in [
        "Secrets  Config changes wait for you",
        "Waiting for you",
        "telegram · token",
        "pass://Vendetta/Telegram bot",
        " Confirm ",
        "Proton Pass",
        "Ready",
        "in config ● On",
        "○ Off",
        "YOLO",
        "Still audited.",
        "[Remove]",
        "until 18:30 [Revoke]",
        "Approve from",
        "“Release” Read GitHub PAT session gh “publish v1.2”",
        "You Denied npm secrets_denied",
    ] {
        assert!(shown.contains(expected), "{expected}\n{shown}");
    }
    // A plain row without actions takes no focus; switches, rows with
    // actions, and the button do.
    view.settle();
    let mut walked = Vec::new();
    for _ in 0..12 {
        screen(&view, 100, 60);
        walked.extend(view.focus.clone());
        step(&mut view, Direction::Down);
    }
    for key in [
        "confirm:button",
        "vault:pass:v1",
        "vault:pass:v2",
        "yolo",
        "allow:a1",
        "grant:g1",
    ] {
        assert!(walked.iter().any(|at| at == key), "{key}: {walked:?}");
    }
    for key in ["confirm:0", "provider:pass"] {
        assert!(!walked.iter().any(|at| at == key), "{key}: {walked:?}");
    }
}

#[test]
fn enter_on_a_setting_flips_it_asks_first_or_says_why_not() {
    let mut view = View::new(secrets_page(), Filter::default());
    screen(&view, 100, 60);
    let at = |view: &mut View, key: &str| {
        view.focus = Some(key.into());
        view.cursor = None;
        view.activate()
    };
    assert_eq!(
        at(&mut view, "vault:pass:v2"),
        Some(Act::Follow(On::Action, "vault:pass:v2".into(), None))
    );
    assert_eq!(
        at(&mut view, "vault:pass:v1"),
        Some(Act::Say("Agents can't change here: in config.".into()))
    );
    let Some(Act::Ask(key, None, ask)) = at(&mut view, "yolo") else {
        panic!("YOLO asks first");
    };
    assert_eq!(key, "yolo");
    assert_eq!(ask.title, "YOLO");
    assert_eq!(ask.choices[0].label, "Turn on YOLO");
    assert!(ask.choices[0].destructive);
    assert_eq!(ask.choices[0].call, Some(Some(0)));
    // A row's one action: Remove follows, Revoke asks first.
    assert_eq!(
        at(&mut view, "allow:a1"),
        Some(Act::Follow(On::Action, "allow:a1".into(), Some(0)))
    );
    let Some(Act::Ask(_, Some(0), ask)) = at(&mut view, "grant:g1") else {
        panic!("Revoke asks first");
    };
    assert_eq!(ask.title, "Revoke this grant?");
    assert!(matches!(
        at(&mut view, "confirm:button"),
        Some(Act::Ask(_, None, _))
    ));
    // On its way, a switch shows busy and takes no second flip.
    view.busy.insert("vault:pass:v2".into());
    view.changed();
    assert!(screen(&view, 100, 60).contains("Deploys"));
    assert_eq!(
        at(&mut view, "vault:pass:v2"),
        Some(Act::Say("Deploys is still changing.".into()))
    );
}

#[test]
fn a_switch_that_confirms_off_asks_before_turning_off() {
    let mut page = secrets_page();
    let node = page.nodes.get_mut("vault:pass:v2").unwrap();
    node["value"] = json!(true);
    node["confirm_off"] = json!("Agents no longer see Deploys.");
    let mut view = View::new(page, Filter::default());
    screen(&view, 100, 60);
    view.focus = Some("vault:pass:v2".into());
    let Some(Act::Ask(_, None, ask)) = view.activate() else {
        panic!("turning off asks");
    };
    assert_eq!(ask.title, "Turn off Deploys?");
    assert_eq!(ask.text, "Agents no longer see Deploys.");
    assert_eq!(ask.choices[0].call, Some(None));
}

/// The Overview with a level switch and a team: Lead (idle, its tree
/// working) manages Sub, a sub-manager, and A; Sub manages B. Top level shows
/// Lead's card alone in Working, its team as trees.
pub(crate) fn teams_page() -> Page {
    let agent = |key: &str, state: &str, title: &str, level: bool| {
        let level: Vec<&str> = if level { vec!["top"] } else { vec![] };
        json!({"kind": "agent", "facets": {"level": level}, "search": [title],
            "agent": {"title": title, "project": "web", "provider": "claude", "state": state,
                "detail": "", "updated_ms": 0, "pane": format!("%{key}"), "pid": 100,
                "process_key": format!("p:{key}"), "conversation_key": format!("c:{key}")}})
    };
    let member = |key: &str, state: &str, title: &str, team: &[&str]| {
        let mut node = agent(key, state, title, true);
        node["only"] = json!({"level": ["top"]});
        if !team.is_empty() {
            node["team"] = json!(team);
        }
        node
    };
    let mut lead = agent("lead", "team_working", "Lead", true);
    lead["team"] = json!(["team:lead:sub", "team:lead:a"]);
    let mut sub = agent("sub", "team_working", "Sub", false);
    sub["team"] = json!(["team:sub:b"]);
    let nodes = json!({
        "top": {"kind": "stack", "children": ["filters", "lanes"]},
        "filters": {"kind": "filter_bar", "facets": [
            {"id": "level", "label": "All agents", "style": "toggle",
                "options": [{"value": "top", "label": "Top level"}]}]},
        "lanes": {"kind": "lanes", "children": ["lane:working", "lane:ready"]},
        "lane:working": {"kind": "lane", "title": "Working", "state": "running", "count": "visible",
            "children": ["agent:lead", "agent:sub", "agent:a", "agent:b"]},
        "lane:ready": {"kind": "lane", "title": "Ready", "state": "idle", "count": "visible",
            "children": ["agent:solo"]},
        "agent:lead": lead,
        "agent:sub": sub,
        "agent:a": agent("a", "running", "Member A", false),
        "agent:b": agent("b", "running", "Member B", false),
        "agent:solo": agent("solo", "idle", "Solo", true),
        "team:lead:sub": member("sub", "team_working", "Sub", &["team:sub:b"]),
        "team:lead:a": member("a", "running", "Member A", &[]),
        "team:sub:b": member("b", "running", "Member B", &[]),
    });
    Page {
        rev: 1,
        title: "Overview".into(),
        root: "top".into(),
        nodes: serde_json::from_value(nodes).unwrap(),
    }
}

fn top_level() -> Filter {
    Filter {
        facets: [("level".to_owned(), vec!["top".to_owned()])].into(),
        query: String::new(),
    }
}

fn toggle_tree(view: &mut View) -> bool {
    let icons = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    let (teams, colors, answered) = (team::Roster::default(), HashMap::new(), HashSet::new());
    view.toggle_tree(&look(&icons, &teams, &colors, &answered))
}

#[test]
fn the_level_switch_flips_between_all_agents_and_top_level() {
    let mut view = View::new(teams_page(), Filter::default());
    let shown = screen(&view, 140, 30);
    // A two-way switch, not chips.
    assert!(shown.contains(" All agents  Top level "), "{shown}");
    assert!(!shown.contains("All agents: all"), "{shown}");
    assert!(shown.contains("Member A"), "{shown}");
    let on = view.switched().unwrap();
    assert_eq!(on, top_level());
    view.set_filter(on);
    let shown = screen(&view, 140, 30);
    // Members leave the lane; the manager's card stays, its team closed.
    assert!(!shown.contains("Member A"), "{shown}");
    assert!(shown.contains("Lead") && shown.contains("Solo"), "{shown}");
    assert!(shown.contains("▸ 3 members · 3 working"), "{shown}");
    assert_eq!(view.switched().unwrap(), Filter::default());
}

#[test]
fn an_idle_manager_whose_tree_works_shows_team_working() {
    let view = View::new(teams_page(), top_level());
    let shown = screen(&view, 140, 30);
    let line = shown.lines().find(|line| line.contains("Lead")).unwrap();
    // The team glyph, not the idle one.
    assert!(line.contains("⚑ Lead"), "{line}");
    assert_eq!(state("team_working"), Some(Shown::TeamWorking));
    assert_eq!(state_color(state("team_working")), GREEN);
}

#[test]
fn a_managers_tree_opens_beneath_its_card_and_arrows_reach_its_cards() {
    let mut view = View::new(teams_page(), top_level());
    screen(&view, 140, 30);
    step(&mut view, Direction::Down);
    assert_eq!(view.focus.as_deref(), Some("agent:lead"));
    assert!(toggle_tree(&mut view));
    let shown = screen(&view, 140, 30);
    assert!(shown.contains("▾ 3 members · 3 working"), "{shown}");
    let indent = |title: &str| {
        let line = shown
            .lines()
            .find(|line| line.contains(&format!(" {title}")))
            .unwrap_or_else(|| panic!("{title}\n{shown}"));
        line[..line.find(title).unwrap()].chars().count()
    };
    // Each member a level in, the sub-manager's own team closed.
    assert_eq!(indent("Sub"), indent("Lead") + 2);
    assert_eq!(indent("Member A"), indent("Lead") + 2);
    assert!(!shown.contains("Member B"), "{shown}");
    step(&mut view, Direction::Down);
    assert_eq!(view.focus.as_deref(), Some("team:lead:sub"));
    assert!(toggle_tree(&mut view));
    let shown = screen(&view, 140, 40);
    let line = |title: &str| {
        let line = shown
            .lines()
            .find(|line| line.contains(&format!(" {title}")))
            .unwrap();
        line[..line.find(title).unwrap()].chars().count()
    };
    assert_eq!(line("Member B"), line("Sub") + 2);
    step(&mut view, Direction::Down);
    assert_eq!(view.focus.as_deref(), Some("team:sub:b"));
    step(&mut view, Direction::Down);
    assert_eq!(view.focus.as_deref(), Some("team:lead:a"));
    // A card without a team has no tree to open.
    assert!(!toggle_tree(&mut view));
    assert_eq!(
        view.open_trees,
        ["agent:lead", "team:lead:sub"]
            .map(str::to_owned)
            .into_iter()
            .collect()
    );
    // Closed, the arrows go past it again.
    view.focus = Some("agent:lead".into());
    assert!(toggle_tree(&mut view));
    screen(&view, 140, 30);
    step(&mut view, Direction::Down);
    assert_ne!(view.focus.as_deref(), Some("team:lead:sub"));
}

/// The Apps page as the apps plugin publishes it: an app in use whose chat is a
/// conversation, the marketplace's tiles with their previews, a folded section,
/// and a button asking for fields.
pub(crate) fn apps_page() -> Page {
    let nodes = json!({
        "top": {"kind": "stack", "axis": "column", "children": ["head", "filters", "body"]},
        "head": {"kind": "header", "title": "Apps", "subtitle": "1 in use · 2 in the marketplace", "search": true},
        "filters": {"kind": "filter_bar", "facets": [{"id": "source", "label": "Source", "style": "chips",
            "options": [{"value": "vendetta", "label": "Vendetta"}]}]},
        "body": {"kind": "sections", "children": ["in-use", "market", "notes", "sources"]},
        "in-use": {"kind": "section", "title": "In use", "children": ["used"]},
        "used": {"kind": "list", "children": ["u:gym-log-3f9a1c"]},
        "u:gym-log-3f9a1c": {"kind": "row", "title": "Gym log", "icon": {"symbol": "list"},
            "text": "Push day · Coach · gym", "chat_key": "c:coach",
            "on": {"navigate": {"page_view": {"page": "gym-log-3f9a1c"}}},
            "actions": [{"label": "Open chat", "on": {"navigate": {"chat": {}}}},
                {"label": "Close", "on": {"action": "close"}}]},
        "market": {"kind": "section", "title": "Marketplace", "children": ["grid"]},
        "grid": {"kind": "grid", "min_width": 36, "children": ["a:vendetta/gym-log", "a:vendetta/table"]},
        "a:vendetta/gym-log": {"kind": "row", "title": "Gym log", "icon": {"symbol": "list"},
            "spans": [{"text": "1.1.0", "faint": true}], "media": "p:gym",
            "text": "Log a session set by set.", "on": {"page": "app-vendetta_gym-log"},
            "facets": {"source": ["vendetta"]}, "search": ["Gym log"]},
        "p:gym": {"kind": "page_preview", "page": "preview-vendetta-gym-log", "aspect": 1.33},
        "a:vendetta/table": {"kind": "row", "title": "Table", "icon": {"symbol": "table"},
            "spans": [{"text": "1.1.1", "faint": true}], "text": "Rows to sort and tick.",
            "on": {"page": "app-vendetta_table"}, "facets": {"source": ["vendetta"]}, "search": ["Table"]},
        "notes": {"kind": "section", "title": "Notes for the agent", "collapsed": true, "children": ["n:0"]},
        "n:0": {"kind": "text", "text": "Folded words"},
        "sources": {"kind": "section", "title": "Sources", "children": ["overview", "add"]},
        "overview": {"kind": "stack", "axis": "row", "style": "media", "children": ["shot", "about"]},
        "shot": {"kind": "page_preview", "page": "preview-vendetta-gym-log"},
        "about": {"kind": "text", "text": "What the app does", "style": "body"},
        "add": {"kind": "button", "label": "Add source", "on": {"action": "source_add"},
            "ask": {"title": "Add a source", "text": "A public index of apps.",
                "fields": [{"id": "name", "label": "Name", "placeholder": "ana"},
                    {"id": "url", "label": "Index URL"},
                    {"id": "review", "label": "Review each app before agents use it", "kind": "toggle"}],
                "choices": [{"label": "Add", "on": {"action": "source_add"}}]}},
    });
    Page {
        rev: 1,
        title: "Apps".into(),
        root: "top".into(),
        nodes: serde_json::from_value(nodes).unwrap(),
    }
}

#[test]
fn the_apps_page_reads_as_a_list_its_rows_text_beneath_and_its_previews_left_out() {
    let mut view = View::new(apps_page(), Filter::default());
    let shown = screen(&view, 100, 40);
    let lines: Vec<&str> = shown.lines().collect();
    let at = |text: &str| {
        lines
            .iter()
            .position(|line| line.contains(text))
            .unwrap_or_else(|| panic!("{text}\n{shown}"))
    };
    // A row with an icon leads with its name; its text is the line beneath.
    assert!(
        lines[at("Gym log 1.1.0")].contains("Gym log 1.1.0"),
        "{shown}"
    );
    assert_eq!(
        at("Log a session set by set."),
        at("Gym log 1.1.0") + 1,
        "{shown}"
    );
    assert_eq!(
        at("Table 1.1.1"),
        at("Log a session set by set.") + 1,
        "tiles are a list\n{shown}"
    );
    assert_eq!(at("Push day · Coach · gym"), at("Gym log  ") + 1, "{shown}");
    // Previews draw nothing, and leave no gap: the text beside one stands alone.
    assert_eq!(at("What the app does"), at("Sources") + 1, "{shown}");
    assert!(!shown.contains("preview-vendetta"), "{shown}");
    // A folded section shows only its title until opened.
    assert!(
        shown.contains("▸ Notes for the agent") && !shown.contains("Folded words"),
        "{shown}"
    );
    view.focus = Some("notes".into());
    assert_eq!(view.activate(), None);
    assert!(screen(&view, 100, 40).contains("▾ Notes for the agent"));
    assert!(screen(&view, 100, 40).contains("Folded words"));
    assert!(view.toggle_section(), "Space closes it again");
    assert!(!screen(&view, 100, 40).contains("Folded words"));
    // The focus walks every tile, the app in use first.
    view.focus = None;
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("u:gym-log-3f9a1c"), None));
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("a:vendetta/gym-log"), None));
    step(&mut view, Direction::Down);
    assert_eq!(spot(&view), (Some("a:vendetta/table"), None));
}

#[test]
fn a_page_view_and_a_chat_named_by_the_node_read_as_routes() {
    assert_eq!(
        on(&json!({"navigate": {"page_view": {"page": "gym-log-3f9a1c", "topic": "t"}}})),
        Some(On::Navigate(Route::PageView {
            page: "gym-log-3f9a1c".into(),
            preview: false
        }))
    );
    assert_eq!(
        on(
            &json!({"navigate": {"page_view": {"page": "preview-vendetta-gym-log", "preview": true}}})
        ),
        Some(On::Navigate(Route::PageView {
            page: "preview-vendetta-gym-log".into(),
            preview: true
        }))
    );
    assert_eq!(
        on(&json!({"navigate": {"page_view": {"page": "../x"}}})),
        None
    );
    assert_eq!(
        on(&json!({"navigate": {"chat": {}}})),
        Some(On::Navigate(Route::NodeChat))
    );
    let mut view = View::new(apps_page(), Filter::default());
    screen(&view, 100, 40);
    view.focus = Some("u:gym-log-3f9a1c".into());
    assert!(matches!(
        view.activate(),
        Some(Act::Follow(On::Navigate(Route::PageView { .. }), key, None)) if key == "u:gym-log-3f9a1c"
    ));
}

#[test]
fn an_ask_s_fields_go_with_the_call_as_typed() {
    let ask = Ask::of(&apps_page().nodes["add"]["ask"], "Add source").unwrap();
    assert_eq!(
        ask.fields
            .iter()
            .map(|f| f.label.as_str())
            .collect::<Vec<_>>(),
        ["Name", "Index URL", "Review each app before agents use it"]
    );
    // A switch starts off unless its value says on, and flips between "true" and "false".
    assert!(ask.fields[2].toggle && !ask.fields[2].on() && !ask.fields[0].toggle);
    let mut typed = ask.clone();
    typed.fields[0].value = "lee".into();
    typed.fields[1].value = "https://lee.example/apps/index.json".into();
    assert_eq!(
        call_params("apps", Some("apps"), "add", None, Some(0), typed.context()),
        json!({"plugin": "apps", "page": "apps", "node": "add", "choice": 0,
            "context": {"fields": {"name": "lee", "url": "https://lee.example/apps/index.json",
                "review": "false"}}})
    );
    typed.fields[2].flip();
    typed.fields[0].flip();
    assert_eq!(typed.context().unwrap()["fields"]["review"], "true");
    assert_eq!(typed.fields[0].value, "lee", "a text field does not flip");
    let on = Ask::of(
        &json!({"text": "x", "choices": [], "fields": [{"id": "r", "label": "R", "kind": "toggle", "value": true}]}),
        "x",
    )
    .unwrap();
    assert!(on.fields[0].on());
    let plain = Ask::of(
        &json!({"text": "Sure?", "choices": [{"label": "Yes"}]}),
        "x",
    )
    .unwrap();
    assert_eq!(plain.context(), None);
    // A field of a kind the chooser does not know: no fields and no choice, so nothing is sent.
    let unknown = Ask::of(
        &json!({"text": "Pick a day", "choices": [{"label": "Save", "on": {"action": "save"}}],
            "fields": [{"id": "name", "label": "Name"}, {"id": "day", "label": "Day", "kind": "date"}]}),
        "x",
    )
    .unwrap();
    assert!(unknown.unknown && unknown.fields.is_empty() && unknown.choices.is_empty());
    let multiline = Ask::of(
        &json!({"text": "x", "choices": [], "fields": [{"id": "skip", "label": "Skip",
            "kind": "multiline", "value": "a\nb"}]}),
        "x",
    )
    .unwrap();
    assert!(multiline.fields[0].multiline && !multiline.unknown);
    assert_eq!(multiline.context().unwrap()["fields"]["skip"], "a\nb");
}

#[test]
fn a_row_s_text_takes_two_lines_at_most_ending_in_an_ellipsis() {
    let mut page = apps_page();
    page.nodes.get_mut("a:vendetta/table").unwrap()["text"] =
        json!("One two three four five six seven eight nine ten eleven twelve thirteen fourteen");
    let shown = screen(&View::new(page, Filter::default()), 30, 40);
    let lines: Vec<&str> = shown.lines().collect();
    let at = lines
        .iter()
        .position(|line| line.contains("Table 1.1.1"))
        .unwrap();
    assert!(lines[at + 2].trim_end().ends_with('…'), "{shown}");
    assert!(!lines[at + 3].contains("fourteen"), "{shown}");
}

/// The worker's MCP gateway pages as its builder wrote them (src/tools/page.rs, the
/// apps' mocks' samples): the chooser draws them with its own pieces, every state's words.
#[test]
fn the_mcp_gateway_pages_draw_in_a_terminal() {
    let sample: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../web/mock/fixtures/tools/ready.json"
    ))
    .unwrap();
    let page = |id: &str| {
        let raw = &sample["pages"][id];
        Page {
            rev: 1,
            title: raw["title"].as_str().unwrap().into(),
            root: raw["root"].as_str().unwrap().into(),
            nodes: serde_json::from_value(raw["nodes"].clone()).unwrap(),
        }
    };
    let gateway = screen(&View::new(page("mcp-gateway"), Filter::default()), 120, 70);
    for expected in [
        "MCP gateway",
        "7 servers · 11 tools",
        "github",
        "Ready",
        "Needs sign-in",
        "Waiting for its token",
        "Add a server",
        "Other workers",
        "Offline",
        "Who gets what",
    ] {
        assert!(gateway.contains(expected), "{expected}\n{gateway}");
    }
    let picker = screen(&View::new(page("tools-ana"), Filter::default()), 120, 60);
    for expected in [
        "Tools for Ana",
        "7 of 15 tools",
        "All tools of github",
        "plane_workitem",
        "With all of github",
    ] {
        assert!(picker.contains(expected), "{expected}\n{picker}");
    }
    let searched = screen(
        &View::new(
            page("tools-ana"),
            Filter {
                query: "plane".into(),
                ..Filter::default()
            },
        ),
        120,
        60,
    );
    assert!(
        searched.contains("plane_cycle") && !searched.contains("create_issue"),
        "{searched}"
    );
}

/// A Resources page fixture (docs/dev/plugin-ui-resources.md), as the
/// plugin's page builder makes it.
fn resources(name: &str) -> Page {
    let path = format!(
        "{}/../../tests/fixtures/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut page: Page = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    page.rev = 1;
    page
}

fn lines_of(shown: &str) -> Vec<&str> {
    shown.lines().collect()
}

/// The line holding `words`, and the column (in characters) where they start.
fn find(shown: &str, words: &str) -> (usize, usize) {
    shown
        .lines()
        .enumerate()
        .find_map(|(y, line)| {
            let at = line.find(words)?;
            Some((y, line[..at].chars().count()))
        })
        .unwrap_or_else(|| panic!("{words:?} not drawn\n{shown}"))
}

/// The column (in characters) where `words` end on the line holding `after`.
fn end_on(shown: &str, after: &str, words: &str) -> usize {
    let line = shown
        .lines()
        .find(|line| line.contains(after))
        .unwrap_or_else(|| panic!("{after:?} not drawn\n{shown}"));
    let at = line[line.find(after).unwrap()..].find(words).unwrap() + line.find(after).unwrap();
    line[..at].chars().count() + words.chars().count()
}

fn open(view: &mut View, key: &str) {
    view.focus = Some(key.into());
    assert!(view.toggle_section(), "{key} does not fold");
}

#[test]
fn collapsed_hosts_show_their_title_lines_and_meters_lined_up() {
    let view = View::new(resources("resources-page"), Filter::default());
    let shown = screen(&view, 160, 50);
    for expected in [
        "Resources",
        "4 hosts · 1 needs attention",
        "arch 27.2 GiB free on /",
        "arch Memory 92% used",
        "▸ ● arch       16 cores · up 3 d 4 h · load 18.20",
        "▸   edge       4 cores · up 12 d 2 h · load 0.31",
        "▸   mac        Not supported on macOS yet",
        "  ● studio     Unreachable since 14:02",
        "CPU   91%",
        "RAM   92%",
        "Disk  97%",
        "CPU    8%",
    ] {
        assert!(shown.contains(expected), "{expected}\n{shown}");
    }
    // Nothing inside a host shows until it opens.
    for hidden in ["Processes", "Swap", "Cores", "groceries"] {
        assert!(!shown.contains(hidden), "{hidden}\n{shown}");
    }
    // The meters keep their columns from host to host, at the line's end.
    let (arch, arch_cpu) = find(&shown, "CPU   91%");
    let (edge, edge_cpu) = find(&shown, "CPU    8%");
    assert_eq!(arch_cpu, edge_cpu, "{shown}");
    assert_eq!(
        edge,
        arch + 1,
        "one-line hosts sit one under another\n{shown}"
    );
    assert_eq!(find(&shown, "Disk  97%").1, find(&shown, "Disk  25%").1);
    // The last meter ends a column before the scroll bar's.
    let (arch_line, _) = find(&shown, "arch       16 cores");
    assert_eq!(
        lines_of(&shown)[arch_line].trim_end().chars().count(),
        159,
        "{shown}"
    );
    // Only the hosts with something inside take the focus.
    let focusable: Vec<String> = view.focusable().into_iter().map(|(key, _)| key).collect();
    assert!(focusable.contains(&"host:arch".to_owned()), "{focusable:?}");
    assert!(
        !focusable.contains(&"host:studio".to_owned()),
        "{focusable:?}"
    );
}

#[test]
fn narrow_hosts_put_the_subtitle_and_meters_under_the_title() {
    let view = View::new(resources("resources-page"), Filter::default());
    let shown = screen(&view, 80, 30);
    let lines = lines_of(&shown);
    let (title, _) = find(&shown, "▸ ● arch");
    assert!(!lines[title].contains("16 cores"), "{shown}");
    assert!(
        lines[title + 1].contains("16 cores · up 3 d 4 h"),
        "{shown}"
    );
    assert!(lines[title + 2].contains("CPU   91%"), "{shown}");
    assert!(lines[title + 2].contains("Disk  97%"), "{shown}");
    let (_, arch_ram) = find(&shown, "RAM   92%");
    let (_, edge_ram) = find(&shown, "RAM   40%");
    assert_eq!(arch_ram, edge_ram, "{shown}");
}

#[test]
fn an_opened_host_shows_its_meters_history_cores_and_tables() {
    let mut view = View::new(resources("resources-page"), Filter::default());
    open(&mut view, "host:arch");
    let shown = screen(&view, 160, 80);
    for expected in [
        "▾ ● arch",
        "Memory",
        "56.1 / 61.0 GiB",
        "of 928 GiB · containers",
        "/srv",
        "1.3 TiB free",
        "Download  15 min",
        "1.2 MB/s",
        "Cores",
        "15 of 16 busy",
        "Agents",
        "Project",
        "Fix the login flow",
        "Processes",
        "isim-runtime",
        "Sandboxes",
        "groceries",
        "Disk",
        "▸   edge",
    ] {
        assert!(shown.contains(expected), "{expected}\n{shown}");
    }
    // Four meters to a row at this width: CPU, Memory, Swap, and / side by side.
    let (cpu_row, _) = find(&shown, "load 18.20 17.31 9.87");
    assert_eq!(find(&shown, "of 928 GiB").0, cpu_row, "{shown}");
    // A table's figures end in one column.
    assert_eq!(
        end_on(&shown, "Fix the login flow", "13%"),
        end_on(&shown, "Resources plugin", "6%"),
        "{shown}"
    );
    assert_eq!(
        end_on(&shown, "rustc", "5.0 GiB"),
        end_on(&shown, "88.0 MiB", "88.0 MiB"),
        "{shown}"
    );
    // The children sit in from the title line.
    assert!(
        find(&shown, "Agents").1 > find(&shown, "▾ ● arch").1,
        "{shown}"
    );
}

#[test]
fn narrow_tables_hide_their_wide_only_columns() {
    let mut view = View::new(resources("resources-page"), Filter::default());
    open(&mut view, "host:arch");
    let shown = screen(&view, 80, 120);
    assert!(shown.contains("Fix the login flow"), "{shown}");
    assert!(!shown.contains("Project"), "{shown}");
    assert!(!shown.contains("Fix the login flow   vendetta"), "{shown}");
    // The sandboxes' Disk column goes; its stopped sandbox is still listed.
    assert!(shown.contains("website"), "{shown}");
    assert!(!shown.contains("3.0 GiB"), "{shown}");
    // Two meters to a row at this width.
    assert_eq!(
        find(&shown, "load 18.20 17.31").0,
        find(&shown, "56.1 / 61.0 GiB").0 + 2,
        "{shown}"
    );
}

#[test]
fn an_empty_table_says_so_and_a_title_only_host_opens_to_nothing() {
    let mut view = View::new(resources("resources-page"), Filter::default());
    open(&mut view, "host:edge");
    let shown = screen(&view, 160, 80);
    assert!(shown.contains("No agent in a scope"), "{shown}");
    view.focus = Some("host:studio".into());
    assert!(
        !view.toggle_section(),
        "a host with nothing inside does not open"
    );
    let measuring = View::new(resources("resources-page-measuring"), Filter::default());
    let shown = screen(&measuring, 120, 20);
    assert!(shown.contains("arch       Measuring…"), "{shown}");
    assert!(!shown.contains('▸') && !shown.contains('▾'), "{shown}");
}

#[test]
fn figures_draw_in_eighths_with_gaps_for_missing_points() {
    let bar = figures::lines(
        &json!({"kind": "meter", "title": "CPU", "value": 0.5, "text": "50%"}),
        8,
        false,
    );
    assert_eq!(bar[0].to_string(), "CPU  50%");
    assert_eq!(bar[1].to_string(), "████    ");
    let partial = figures::lines(
        &json!({"kind": "meter", "title": "CPU", "value": 0.0625, "text": ""}),
        8,
        false,
    );
    assert_eq!(partial[1].to_string(), "▌       ");
    let line = figures::lines(
        &json!({"kind": "sparkline", "title": "Net", "points": [24, null, 12], "max": 24}),
        3,
        false,
    );
    assert_eq!(line.len(), 4);
    assert_eq!(line[1].to_string(), "█  ");
    assert_eq!(line[3].to_string(), "█ █");
    let bars = figures::lines(
        &json!({"kind": "sparkline", "style": "bars", "title": "Cores", "points": [100, 0, 50], "max": 100}),
        40,
        false,
    );
    assert_eq!(bars[1].to_string(), "█    ");
    assert_eq!(bars[2].to_string(), "█   █");
}

#[test]
fn a_plugin_page_route_reads_as_the_plugin_and_its_page() {
    assert_eq!(
        on(&json!({"navigate": {"plugin_page": {"plugin": "resources", "page": "resources"}}})),
        Some(On::Navigate(Route::PluginPage {
            plugin: "resources".into(),
            page: "resources".into()
        }))
    );
    assert_eq!(
        on(&json!({"navigate": {"plugin_page": {"plugin": "resources"}}})),
        None
    );
}

/// Writes the Resources page at 160×50 and 80×30, folded and opened, as
/// text and as ANSI, to `VENDETTA_TUI_SHOTS`.
#[test]
#[ignore = "writes captures for a person to look at"]
fn resources_shots() {
    let Ok(folder) = std::env::var("VENDETTA_TUI_SHOTS") else {
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    let icons = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    let (teams, colors, answered) = (team::Roster::default(), HashMap::new(), HashSet::new());
    let shoot = |name: &str, view: &View, width: u16, height: u16| {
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
        let (mut plain, mut ansi) = (String::new(), String::new());
        for y in 0..height {
            for x in 0..width {
                let cell = &buffer[(x, y)];
                plain.push_str(cell.symbol());
                let rgb = |color: Color| match color {
                    Color::Rgb(r, g, b) => Some(format!("{r};{g};{b}")),
                    _ => None,
                };
                ansi.push_str("\x1b[0");
                if let Some(fg) = rgb(cell.fg) {
                    ansi.push_str(&format!(";38;2;{fg}"));
                }
                if let Some(bg) = rgb(cell.bg) {
                    ansi.push_str(&format!(";48;2;{bg}"));
                }
                if cell.modifier.contains(Modifier::BOLD) {
                    ansi.push_str(";1");
                }
                ansi.push('m');
                ansi.push_str(cell.symbol());
            }
            plain.push('\n');
            ansi.push_str("\x1b[0m\n");
        }
        std::fs::write(format!("{folder}/{name}.txt"), plain).unwrap();
        std::fs::write(format!("{folder}/{name}.ansi"), ansi).unwrap();
    };
    for (width, height) in [(160, 50), (80, 30)] {
        let mut view = View::new(resources("resources-page"), Filter::default());
        view.settle();
        shoot(&format!("resources-{width}x{height}"), &view, width, height);
        view.settle();
        shoot(&format!("resources-{width}x{height}"), &view, width, height);
        open(&mut view, "host:arch");
        shoot(
            &format!("resources-arch-{width}x{height}"),
            &view,
            width,
            height,
        );
        shoot(&format!("resources-arch-{width}x150"), &view, width, 150);
        let mut edge = View::new(resources("resources-page"), Filter::default());
        open(&mut edge, "host:edge");
        open(&mut edge, "host:mac");
        shoot(&format!("resources-edge-mac-{width}x80"), &edge, width, 80);
        let measuring = View::new(resources("resources-page-measuring"), Filter::default());
        shoot(
            &format!("resources-measuring-{width}x{height}"),
            &measuring,
            width,
            height,
        );
    }
}

#[test]
fn figures_that_update_leave_everything_beside_them_in_place() {
    let mut view = View::new(resources("resources-page"), Filter::default());
    open(&mut view, "host:arch");
    let before = screen(&view, 160, 80);
    // The next sample: other figures, wider and narrower, and a point more.
    let mut page = resources("resources-page");
    for (key, node) in page.nodes.iter_mut() {
        match node["kind"].as_str() {
            Some("meter") if key.starts_with("g:") => node["text"] = json!("100%"),
            Some("meter") => node["text"] = json!("1 GiB"),
            Some("sparkline") => {
                node["text"] = json!("9%");
                node["points"].as_array_mut().unwrap().push(json!(50));
            }
            _ => {}
        }
    }
    view.set_page(page);
    let after = screen(&view, 160, 80);
    for words in [
        "▾ ● arch",
        "Swap",
        "Download  15 min",
        "Agents",
        "Fix the login flow",
        "▸   edge",
    ] {
        assert_eq!(
            find(&before, words),
            find(&after, words),
            "{words}\n{after}"
        );
    }
    // The trailing meters keep their columns: titles and bars stay put.
    assert_eq!(
        find(&before, "RAM   92%").1,
        find(&after, "RAM  100%").1,
        "{after}"
    );
    assert_eq!(
        find(&before, "Disk  97%").1,
        find(&after, "Disk 100%").1,
        "{after}"
    );
}

#[test]
fn up_and_down_in_a_document_keep_the_column() {
    let nodes = json!({
        "top": {"kind": "stack", "children": ["head", "buttons", "files"]},
        "head": {"kind": "header", "title": "Tracker"},
        "buttons": {"kind": "stack", "axis": "row", "children": ["allow", "preview"]},
        "allow": {"kind": "button", "label": "Allow", "confirm": "Allow it?",
            "on": {"action": "allow"}},
        "preview": {"kind": "button", "label": "Preview", "on": {"action": "preview"}},
        "files": {"kind": "section", "title": "Files", "collapsed": true, "children": ["list"]},
        "list": {"kind": "list", "children": ["f"]},
        "f": {"kind": "row", "title": "app.js"},
    });
    let page = Page {
        rev: 1,
        title: "Tracker".into(),
        root: "top".into(),
        nodes: serde_json::from_value(nodes).unwrap(),
    };
    let mut view = View::new(page, Filter::default());
    screen(&view, 120, 30);
    view.settle();
    assert_eq!(view.focus.as_deref(), Some("files"));
    // From the full-width section, Up reaches the row's first button.
    step(&mut view, Direction::Up);
    assert_eq!(view.focus.as_deref(), Some("allow"));
    step(&mut view, Direction::Right);
    assert_eq!(view.focus.as_deref(), Some("preview"));
    step(&mut view, Direction::Down);
    assert_eq!(view.focus.as_deref(), Some("files"));
    step(&mut view, Direction::Up);
    assert_eq!(view.focus.as_deref(), Some("allow"));
}

#[test]
fn a_running_agents_card_counts_from_its_turn_start() {
    // Republished mid-turn with a later state time: the worker's turn start still.
    let running = json!({"state": "running", "updated_ms": 9_000, "turn_started_ms": 4_000});
    assert_eq!(agent_since(&running), 4_000);
    // From an older worker, or in any other state: its state's last change.
    assert_eq!(
        agent_since(&json!({"state": "running", "updated_ms": 9_000})),
        9_000
    );
    let idle = json!({"state": "idle", "updated_ms": 9_000, "turn_started_ms": 4_000});
    assert_eq!(agent_since(&idle), 9_000);
}

/// Shared settings: a row of each source, with the actions the worker adds.
#[test]
fn a_settings_row_says_where_its_value_comes_from_and_offers_its_actions() {
    use vendetta_app_wire::{OVERRIDE_HERE, RESET_TO_SHARED};
    let flip = |key: &str| json!({"action": "set", "args": {"key": key, "on": false}});
    let nodes = json!({
        "top": {"kind": "stack", "children": ["default", "shared", "own", "odd"]},
        "default": {"kind": "toggle_row", "title": "Telegram", "value": true,
            "source": "default", "on": flip("plugins.telegram.enabled")},
        "shared": {"kind": "toggle_row", "title": "ntfy", "value": true, "status": "Ready",
            "source": "coordinator", "on": flip("plugins.ntfy.enabled"),
            "actions": [{"label": "Override here", "on": {"action": OVERRIDE_HERE,
                "args": {"key": "plugins.ntfy.enabled"}}}]},
        "own": {"kind": "toggle_row", "title": "Discord", "value": true,
            "source": "here", "on": flip("plugins.discord.enabled"),
            "actions": [{"label": "Reset to shared", "on": {"action": RESET_TO_SHARED,
                "args": {"key": "plugins.discord.enabled"}}}]},
        "odd": {"kind": "toggle_row", "title": "HUD", "value": false,
            "source": "elsewhere", "on": flip("plugins.hud.enabled")},
    });
    let page = Page {
        rev: 1,
        title: "Settings".into(),
        root: "top".into(),
        nodes: serde_json::from_value(nodes).unwrap(),
    };
    let mut view = View::new(page, Filter::default());
    let shown = screen(&view, 100, 20);
    let line = |title: &str| {
        shown
            .lines()
            .find(|line| line.contains(title))
            .unwrap_or_default()
            .to_owned()
    };
    // After its status; nothing for the default or a source this chooser does not know.
    assert!(
        line("ntfy").contains("Ready From coordinator [Override here] ● On"),
        "{shown}"
    );
    assert!(
        line("Discord").contains("Set here [Reset to shared] ● On"),
        "{shown}"
    );
    for title in ["Telegram", "HUD"] {
        let row = line(title);
        assert!(
            !row.contains("From") && !row.contains("Set here"),
            "{shown}"
        );
    }
    // Enter still flips; the actions are the row's like any.
    view.focus = Some("shared".into());
    assert_eq!(
        view.activate(),
        Some(Act::Follow(On::Action, "shared".into(), None))
    );
    assert_eq!(
        view.action_act("shared", 0),
        Some(Act::Follow(On::Action, "shared".into(), Some(0)))
    );
    assert_eq!(
        view.action_act("own", 0),
        Some(Act::Follow(On::Action, "own".into(), Some(0)))
    );
}

/// Settings → Plugins on a joined worker, as the worker builds it (the apps'
/// fixture, `src/plugins/install/page.rs`): the fleet's installs with each
/// worker's state and their Install ask, this worker's Waiting for you and
/// Failed with Retry, and installed plugins' sources.
#[test]
fn the_plugins_page_draws_fleet_installs_waits_and_sources() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../web/mock/fixtures/plugins-page.json"
    ))
    .unwrap();
    let page = Page {
        rev: 1,
        title: fixture["title"].as_str().unwrap().into(),
        root: fixture["root"].as_str().unwrap().into(),
        nodes: serde_json::from_value(fixture["nodes"].clone()).unwrap(),
    };
    let mut view = View::new(page, Filter::default());
    let shown = screen(&view, 120, 80);
    let line = |text: &str| -> String {
        shown
            .lines()
            .filter(|line| line.contains(text))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(shown.contains("For all your workers"), "{shown}");
    assert!(
        shown.contains("a: installs it · b: installs it · mac: can't: no macOS build"),
        "{shown}"
    );
    assert!(shown.contains("a: installed · b: installing"), "{shown}");
    assert!(shown.contains("mac: no macOS build"), "{shown}");
    assert!(line("[Retry]").contains("Failed"), "{shown}");
    assert!(
        line("notes").contains("From coordinator") && shown.contains("[Override here]"),
        "{shown}"
    );
    assert!(
        line("pager").contains("Set here") && shown.contains("[Reset to shared]"),
        "{shown}"
    );
    // The fleet's Install asks for every worker before it confirms.
    let Some(Act::Ask(key, Some(0), ask)) = view.action_act("fleet:4", 0) else {
        panic!("Install asks first");
    };
    assert_eq!(key, "fleet:4");
    assert_eq!(ask.title, "Install alert-log on a, b, and mac?");
    // Retry runs at once.
    assert_eq!(
        view.action_act("want:radio", 0),
        Some(Act::Follow(On::Action, "want:radio".into(), Some(0)))
    );
}
