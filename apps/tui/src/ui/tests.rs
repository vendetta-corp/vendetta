//! Tests for chooser UI tree building, filtering, and row ordering.

/// The tree layout: every project's agents in one list.
pub(super) fn tree() -> Config {
    Config {
        layout: crate::chooser_layout::Layout::tree(),
        ..Config::default()
    }
}

fn hint(index: usize, count: usize) -> String {
    crate::keys::Keys::default().hint(index, count)
}
use super::*;
use crossterm::event::KeyModifiers;

/// A manager in a tab beside a shell, a member in another tab of its
/// project, and a member in another project.
pub(super) fn team_fixture() -> App {
    let mut app = App::new(Config {
        view: View::All,
        icons: vendetta_ui_common::icons::Icons::Text,
        ..tree()
    });
    app.icons = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    let agent = |pid: u32, title: &str| vendetta_protocol::agent::Agent {
        provider: "omp".parse().unwrap(),
        title: title.into(),
        pid,
        session_id: format!("s-{pid}"),
        state: State::Idle,
        question_pending: false,
        detail: String::new(),
        updated_ms: 0,
        source: String::new(),
        cwd: "/tmp/project".into(),
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    };
    let mut fixture = panes();
    let mut other = fixture[2].clone();
    other.session = "$2".into();
    other.session_name = "other".into();
    other.window = "@5".into();
    other.id = "%9".into();
    other.pid = 300;
    other.window_index = 0;
    other.window_active = true;
    other.active = true;
    fixture.push(other);
    fixture[0].agents.push(agent(200, "Lead"));
    fixture[2].agents.push(agent(201, "Fix A"));
    fixture[3].agents.push(agent(202, "Fix B"));
    app.panes = fixture;
    let listed = |pid: u32, title: &str, manager: bool, managed_by: Option<&str>| {
        serde_json::json!({"provider": "omp", "pid": pid, "title": title,
                "conversation_key": format!("k-{pid}"), "manager": manager,
                "managers": managed_by.into_iter().collect::<Vec<_>>()})
    };
    app.teams = Teams::listed(
        &[
            listed(200, "Lead", true, None),
            listed(201, "Fix A", false, Some("k-200")),
            listed(202, "Fix B", false, Some("k-200")),
        ],
        &[],
    );
    app.rebuild();
    app
}

#[test]
fn an_idle_manager_whose_team_works_shows_team_working() {
    let mut app = team_fixture();
    app.panes[2].agents[0].state = State::Running;
    let listed = |pid: u32, title: &str, manager: bool, managed_by: Option<&str>| {
        serde_json::json!({"provider": "omp", "pid": pid, "title": title,
                "conversation_key": format!("k-{pid}"), "manager": manager,
                "team_working": manager,
                "managers": managed_by.into_iter().collect::<Vec<_>>()})
    };
    app.teams = Teams::listed(
        &[
            listed(200, "Lead", true, None),
            listed(201, "Fix A", false, Some("k-200")),
            listed(202, "Fix B", false, Some("k-200")),
        ],
        &[],
    );
    app.rebuild();
    let lead = row_of(&app, "Lead");
    let badges = summary(
        &app.rows[lead],
        &app.panes,
        &app.unplaced,
        &app.teams,
        &app.icons,
        &LargeIcons::new(),
    );
    // The team glyph in the running colour, never the idle one.
    let team = app.icons.get(Icon::Manager);
    let span = badges
        .spans
        .iter()
        .find(|span| span.content.starts_with(team))
        .unwrap_or_else(|| panic!("no team glyph: {badges}"));
    assert_eq!(span.style.fg, Some(GREEN));
    assert!(!badges.to_string().contains(app.icons.state(State::Idle)));
    assert_eq!(app.teams.shown(&app.panes[0].agents[0]), Shown::TeamWorking);
    assert_eq!(Shown::TeamWorking.label(), "TEAM WORKING");
    // Its own state stays idle; a member's never reads Team working.
    assert_eq!(app.panes[0].agents[0].state, State::Idle);
    assert_eq!(app.teams.shown(&app.panes[3].agents[0]), Shown::Idle);
    // Only an idle manager is: a running one shows running.
    app.panes[0].agents[0].state = State::Running;
    assert_eq!(app.teams.shown(&app.panes[0].agents[0]), Shown::Running);
}

pub(super) fn row_of(app: &App, label: &str) -> usize {
    app.rows
        .iter()
        .position(|row| row.label.contains(label))
        .unwrap_or_else(|| panic!("no row {label}"))
}

#[test]
fn space_on_a_manager_folds_its_team_and_shows_what_it_hides() {
    let mut app = team_fixture();
    app.panes[2].agents[0].state = State::Approval;
    app.rebuild();
    app.selected = row_of(&app, "Lead");
    let lead = app.rows[app.selected].key.clone();
    assert_eq!(app.row_team(app.selected).as_deref(), Some("k-200"));
    // Members are not teams: Space there does what it did.
    assert!(app.row_team(row_of(&app, "Fix A")).is_none());
    app.selected = row_of(&app, "Lead");
    app.toggle_team("k-200".into());
    let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
    // Folded, the members stay out of their own places too; one in another
    // project than its manager stays in its own.
    assert_eq!(labels, ["other", "0: Fix B *", "project", "0: Lead *"]);
    assert_eq!(app.rows[app.selected].key, lead);
    let screen = rendered(&mut app, 120, 30);
    let row = screen
        .lines()
        .find(|line| line.contains("Lead") && !line.contains("other") && !line.contains("Fix B"))
        .unwrap_or_else(|| panic!("{screen}"))
        .to_owned();
    // How many it hides, and the approval among them.
    assert!(
        row.contains(&format!("{}2", app.icons.get(Icon::Collapsed))),
        "{row}"
    );
    assert!(row.contains(app.icons.state(State::Approval)), "{row}");
    app.toggle_team("k-200".into());
    assert!(app.rows.iter().any(|row| row.label.contains("Fix A")));
}

#[test]
fn members_nest_beneath_their_manager_and_leave_their_own_place() {
    let mut app = team_fixture();
    let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
    // The folded tab shows only the manager besides a shell, so it is the
    // manager's row; members follow it in the tree's order, the other
    // project's named. A member in another project than its manager stays
    // in its own too.
    assert_eq!(
        labels,
        [
            "other",
            "0: Fix B *",
            "project",
            "0: Lead *",
            "other / Fix B",
            "Fix A"
        ]
    );
    let tab = app.rows[3].key.clone();
    for member in [4, 5] {
        assert_eq!(app.rows[member].parent.as_ref(), Some(&tab));
        assert_eq!(app.rows[member].kind, Kind::Pane);
    }
    // A member sharing its manager's project leaves its own tab, and
    // opening a member's row opens its pane.
    assert!(!labels.iter().any(|label| label.starts_with("1:")));
    for (row, pane) in [(5, 2), (4, 3)] {
        app.selected = row;
        assert_eq!(app.selected_target(), Some(app.panes[pane].location()));
        assert_eq!(
            app.selected_pane().map(|pane| pane.id.as_str()),
            Some(app.panes[pane].id.as_str())
        );
    }
    // Project headers still show each agent running in them.
    assert_eq!(app.rows[2].members.len(), 3);
    assert!(app.rows[0].members.contains(&3));
    // One level deeper than the manager's row, with its mark.
    let screen = rendered(&mut app, 120, 30);
    let line = |text: &str| {
        screen
            .lines()
            .find(|line| line.contains(text))
            .unwrap_or_else(|| panic!("{text} not drawn:\n{screen}"))
            .to_owned()
    };
    let indent = |line: String| {
        line.chars()
            .position(|c| matches!(c, '▸' | '└' | '▾'))
            .unwrap()
    };
    // The preview's header names the selected member's manager; the tree does not.
    assert_eq!(indent(line("Fix A")), indent(line("[Manager] Lead")) + 2);
    assert!(!line("Fix A").contains("[Manager]"));
    // Beneath their manager, members carry no member tag.
    assert!(!line("Fix A").contains('↳'), "{}", line("Fix A"));
    assert!(
        !line("other / Fix B").contains('↳'),
        "{}",
        line("other / Fix B")
    );
    // Compact, one column a level.
    let compact = rendered(&mut app, 60, 20);
    let compact_line = |text: &str| {
        compact
            .lines()
            .find(|line| line.contains(text))
            .unwrap_or_else(|| panic!("{text} not drawn compact:\n{compact}"))
            .to_owned()
    };
    assert_eq!(
        indent(compact_line("other / Fix B")),
        indent(compact_line("Lead")) + 1
    );
    // Unfolded, the manager's pane is its row; its members go beneath it.
    app.expanded.insert(tab.clone(), true);
    app.rebuild();
    let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "other",
            "0: Fix B *",
            "project",
            "0: tab 0 *",
            "Lead *",
            "other / Fix B",
            "Fix A",
            "1 %1  fish"
        ]
    );
    assert_eq!(app.rows[6].parent, Some(app.rows[4].key.clone()));
    let screen = rendered(&mut app, 120, 30);
    let line = |text: &str| {
        screen
            .lines()
            .find(|line| line.contains(text))
            .unwrap()
            .to_owned()
    };
    assert_eq!(indent(line("Fix A")), indent(line("[Manager] Lead *")) + 2);
    // Released, members are back in their own tabs.
    app.teams.managed_by.clear();
    app.teams.managers.clear();
    app.rebuild();
    let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "other",
            "0: Fix B *",
            "project",
            "0: tab 0 *",
            "Lead *",
            "1 %1  fish",
            "1: Fix A"
        ]
    );
}

/// The team fixture with Fix A managing Deep, in another tab of the
/// other project: three levels.
fn nested_fixture() -> App {
    let mut app = team_fixture();
    let mut deep = app.panes[3].clone();
    deep.window = "@6".into();
    deep.id = "%10".into();
    deep.pid = 301;
    deep.window_index = 1;
    deep.window_active = false;
    deep.agents[0].pid = 204;
    deep.agents[0].title = "Deep".into();
    app.panes.push(deep);
    let listed = |pid: u32, title: &str, manager: bool, managed_by: Option<&str>| {
        serde_json::json!({"provider": "omp", "pid": pid, "title": title,
                "conversation_key": format!("k-{pid}"), "manager": manager,
                "managers": managed_by.into_iter().collect::<Vec<_>>()})
    };
    app.teams = Teams::listed(
        &[
            listed(200, "Lead", true, None),
            listed(201, "Fix A", true, Some("k-200")),
            listed(202, "Fix B", false, Some("k-200")),
            listed(204, "Deep", false, Some("k-201")),
        ],
        &[],
    );
    app.rebuild();
    app
}

#[test]
fn teams_nest_three_levels_beneath_their_managers() {
    let mut app = nested_fixture();
    let shown: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(
        shown,
        [
            "other",
            "0: Fix B *",
            "1: Deep",
            "project",
            "0: Lead *",
            "other / Fix B",
            "Fix A",
            "other / Deep"
        ]
    );
    let fix_a = row_of(&app, "Fix A");
    let deep = row_of(&app, "other / Deep");
    assert_eq!(app.rows[deep].parent, Some(app.rows[fix_a].key.clone()));
    app.selected = deep;
    assert_eq!(app.selected_target(), Some(app.panes[4].location()));
    // The preview names the selected agent; select one no row matches.
    app.selected = row_of(&app, "other / Fix B");
    let screen = rendered(&mut app, 120, 30);
    let line = |text: &str| {
        screen
            .lines()
            .find(|line| line.contains(text))
            .unwrap_or_else(|| panic!("{text} not drawn:\n{screen}"))
            .to_owned()
    };
    let indent = |line: String| {
        line.chars()
            .position(|c| matches!(c, '▸' | '└' | '▾' | '├'))
            .unwrap_or_else(|| panic!("no branch in {line}"))
    };
    assert_eq!(
        indent(line("[Manager] Fix A")),
        indent(line("[Manager] Lead *")) + 2
    );
    assert_eq!(
        indent(line("other / Deep")),
        indent(line("[Manager] Fix A")) + 2
    );
    assert!(
        !line("other / Deep").contains('↳'),
        "{}",
        line("other / Deep")
    );
    // The projects view lists the whole tree in the top manager's project.
    app.config.layout = crate::chooser_layout::Layout::default();
    app.rebuild();
    app.selected = row_of(&app, "project");
    assert_eq!(
        labels(&app, app.agent_rows()),
        ["0: Lead *", "other / Fix B", "Fix A", "other / Deep"]
    );
    // A sub-manager released leaves its manager and keeps its team.
    app.config.layout = crate::chooser_layout::Layout::tree();
    app.rebuild();
    app.selected = row_of(&app, "Fix A");
    app.release_mode();
    let screen = rendered(&mut app, 120, 30);
    assert!(
        screen.contains("Release 1 agent from every team?"),
        "{screen}"
    );
    assert!(
        screen.contains("leaves Lead's team and keeps its own"),
        "{screen}"
    );
    app.mode = Mode::Normal;
    app.teams.managed_by.remove("k-201");
    app.rebuild();
    let shown: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(
        shown,
        [
            "other",
            "0: Fix B *",
            "1: Deep",
            "project",
            "0: Lead *",
            "other / Fix B",
            "1: Fix A",
            "other / Deep"
        ]
    );
    assert_eq!(
        app.rows[row_of(&app, "other / Deep")].parent,
        Some(app.rows[row_of(&app, "1: Fix A")].key.clone())
    );
}

#[test]
fn a_member_of_two_managers_shows_beneath_each_with_a_mark() {
    let mut app = nested_fixture();
    let listed = |pid: u32, title: &str, manager: bool, managers: &[&str]| {
        serde_json::json!({"provider": "omp", "pid": pid, "title": title,
                "conversation_key": format!("k-{pid}"), "manager": manager,
                "managers": managers})
    };
    app.teams = Teams::listed(
        &[
            listed(200, "Lead", true, &[]),
            listed(201, "Fix A", true, &["k-200"]),
            listed(202, "Fix B", false, &["k-200", "k-201"]),
            listed(204, "Deep", false, &["k-201"]),
        ],
        &[],
    );
    app.rebuild();
    let shown: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(
        shown,
        [
            "other",
            "0: Fix B *",
            "1: Deep",
            "project",
            "0: Lead *",
            "other / Fix B",
            "Fix A",
            "other / Fix B",
            "other / Deep"
        ]
    );
    // Each copy is a row of its own beneath its manager, opening the same pane.
    let (own, first, copy) = (1, 5, 7);
    assert_ne!(app.rows[first].key, app.rows[copy].key);
    assert_ne!(app.rows[own].key, app.rows[first].key);
    assert_eq!(app.rows[copy].parent, Some(app.rows[6].key.clone()));
    // In its own project, it names both managers.
    assert_eq!(
        app.row_member_tag(&app.rows[own]).as_deref(),
        Some("↳ Lead, Fix A")
    );
    for row in [first, copy] {
        app.selected = row;
        assert_eq!(app.selected_target(), Some(app.panes[3].location()));
    }
    // Beneath one manager, its mark names the other.
    assert_eq!(
        app.row_member_tag(&app.rows[first]).as_deref(),
        Some("↳ also Fix A")
    );
    assert_eq!(
        app.row_member_tag(&app.rows[copy]).as_deref(),
        Some("↳ also Lead")
    );
    assert_eq!(
        app.teams.member_tag("k-202").as_deref(),
        Some("↳ Lead, Fix A")
    );
    assert_eq!(app.teams.members("k-201"), 2);
}

#[test]
fn a_team_that_loops_nests_nowhere() {
    let listed = |pid: u32, managed_by: &str| {
        serde_json::json!({"provider": "omp", "pid": pid, "title": "A",
                "conversation_key": format!("k-{pid}"), "manager": true,
                "managers": [managed_by]})
    };
    let teams = Teams::listed(&[listed(1, "k-2"), listed(2, "k-1")], &[]);
    assert!(teams.managed_by.is_empty());
    let mut app = nested_fixture();
    app.teams
        .managed_by
        .insert("k-200".into(), vec!["k-204".into()]);
    let looping = Teams::listed(
        &app.teams
            .managed_by
            .iter()
            .map(|(key, managers)| {
                serde_json::json!({"conversation_key": key,
                    "manager": true, "managers": managers})
            })
            .collect::<Vec<_>>(),
        &[],
    );
    assert!(!looping.managed_by.contains_key("k-200"));
    assert!(!looping.under("k-204", "k-200"));
}

#[test]
fn the_projects_view_lists_members_beneath_their_manager_in_its_project() {
    let mut app = team_fixture();
    app.config.layout = crate::chooser_layout::Layout::default();
    app.rebuild();
    assert_eq!(labels(&app, app.project_rows()), ["other", "project"]);
    app.selected = row_of(&app, "project");
    assert_eq!(
        labels(&app, app.agent_rows()),
        ["0: Lead *", "other / Fix B", "Fix A"]
    );
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("other / Fix B"), "{screen}");
    // Its own project lists it too, naming its manager in the other.
    app.selected = 0;
    assert_eq!(labels(&app, app.agent_rows()), ["0: Fix B *"]);
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("Fix B ↳ Lead"), "{screen}");
}

#[test]
fn a_member_in_another_project_than_its_manager_shows_in_both_and_jumps_between() {
    let mut app = team_fixture();
    let own = row_of(&app, "0: Fix B");
    let beneath = row_of(&app, "other / Fix B");
    // Two rows, each with a key of its own, both opening its pane.
    assert!(!app.rows[own].key.contains(rebuild::BENEATH));
    assert!(app.rows[beneath].key.contains(rebuild::BENEATH));
    assert_eq!(app.rows[own].parent, Some(app.rows[0].key.clone()));
    app.selected = beneath;
    assert_eq!(app.selected_target(), Some(app.panes[3].location()));
    // Its own row names its manager; beneath it, the row names its project.
    assert_eq!(
        app.row_member_tag(&app.rows[own]).as_deref(),
        Some("↳ Lead")
    );
    assert_eq!(app.row_member_tag(&app.rows[beneath]), None);
    // ' goes from its own row to its manager, and from beneath it back.
    let key = crossterm::event::KeyEvent::new(KeyCode::Char('\''), KeyModifiers::empty());
    assert_eq!(app.config.keys.action(key), Some(Action::OtherPlace));
    app.selected = own;
    assert_eq!(app.other_place(), Some(("k-200".to_owned(), "manager")));
    let footer = rendered(&mut app, 200, 50).replace('\u{a0}', " ");
    assert!(footer.contains("' manager"), "{footer}");
    app.go_other_place();
    assert_eq!(app.rows[app.selected].label, "0: Lead *");
    app.selected = row_of(&app, "other / Fix B");
    assert_eq!(app.other_place(), Some(("k-202".to_owned(), "its project")));
    let footer = rendered(&mut app, 200, 50).replace('\u{a0}', " ");
    assert!(footer.contains("' its project"), "{footer}");
    app.go_other_place();
    assert_eq!(app.selected, own);
    // A member sharing its manager's project has one place: no jump, no hint.
    app.selected = row_of(&app, "Fix A");
    assert_eq!(app.other_place(), None);
    let footer = rendered(&mut app, 200, 50).replace('\u{a0}', " ");
    assert!(!footer.contains("' manager"), "{footer}");
    // The projects view: from the member's project into its manager's agents.
    app.config.layout = crate::chooser_layout::Layout::default();
    app.rebuild();
    app.selected = row_of(&app, "other");
    assert_eq!(labels(&app, app.agent_rows()), ["0: Fix B *"]);
    app.selected = row_of(&app, "0: Fix B");
    app.go_other_place();
    assert_eq!(app.rows[app.selected].label, "0: Lead *");
    assert_eq!(app.list_panel(), Panel::Agents);
    assert_eq!(
        labels(&app, app.agent_rows()),
        ["0: Lead *", "other / Fix B", "Fix A"]
    );
    // The manager's project folded, the jump unfolds it.
    app.config.layout = crate::chooser_layout::Layout::tree();
    let project = app.rows[row_of(&app, "project")].key.clone();
    app.expanded.insert(project, false);
    app.rebuild();
    app.selected = row_of(&app, "0: Fix B");
    app.go_other_place();
    assert_eq!(app.rows[app.selected].label, "0: Lead *");
}

#[test]
fn a_member_sharing_a_project_with_any_manager_keeps_one_place() {
    // Deep, in "other", is managed by Fix A ("project") and Fix B ("other").
    let mut app = nested_fixture();
    let listed = |pid: u32, title: &str, manager: bool, managers: &[&str]| {
        serde_json::json!({"provider": "omp", "pid": pid, "title": title,
                "conversation_key": format!("k-{pid}"), "manager": manager,
                "managers": managers})
    };
    app.teams = Teams::listed(
        &[
            listed(200, "Lead", true, &[]),
            listed(201, "Fix A", true, &["k-200"]),
            listed(202, "Fix B", true, &["k-200"]),
            listed(204, "Deep", false, &["k-201", "k-202"]),
        ],
        &[],
    );
    app.rebuild();
    let shown: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
    // Fix B heads its own project with Deep beneath it; beneath Lead, the
    // copy of Fix B has its copy of Deep, and Fix A its own.
    assert_eq!(
        shown,
        [
            "other",
            "0: Fix B *",
            "Deep",
            "project",
            "0: Lead *",
            "other / Fix B",
            "other / Deep",
            "Fix A",
            "other / Deep"
        ]
    );
    assert!(!shown.contains(&"1: Deep"));
    let keys: HashSet<_> = app.rows.iter().map(|row| row.key.as_str()).collect();
    assert_eq!(keys.len(), app.rows.len(), "every row's key is its own");
    for row in 0..app.rows.len() {
        if app.rows[row].label.contains("Deep") {
            app.selected = row;
            assert_eq!(app.other_place(), None);
        }
    }
    // A member whose only manager exited stays where it is and jumps to its
    // manager's archive.
    let mut app = team_fixture();
    let mut lead = archived(&app.panes[0]);
    lead.title = "Lead".into();
    let manager = lead.conversation();
    app.panes[0].agents.clear();
    app.update_history(vec![lead]);
    app.teams = Teams::listed(
        &[
            serde_json::json!({"provider": "omp", "pid": 202, "title": "Fix B",
            "conversation_key": "k-202", "managers": [manager]}),
        ],
        &[
            serde_json::json!({"conversation_key": manager, "manager": true,
            "title": "Lead"}),
        ],
    );
    app.rebuild();
    let own = row_of(&app, "0: Fix B");
    assert!(
        !app.rows
            .iter()
            .any(|row| row.label.contains("other / Fix B"))
    );
    assert_eq!(
        app.row_member_tag(&app.rows[own]).as_deref(),
        Some("↳ Lead")
    );
    app.selected = own;
    assert_eq!(app.other_place(), Some((manager.clone(), "manager")));
    app.go_other_place();
    let entry = app
        .selected_entry()
        .expect("the manager's entry is selected");
    assert_eq!(app.conversation(entry), manager);
}

#[test]
fn a_member_away_from_its_manager_names_it_and_the_name_gives_way_first() {
    let mut app = team_fixture();
    // The manager's project folded, its members stay in their own tabs,
    // each naming its manager; Fix A's project is folded with it.
    let project = app.rows[row_of(&app, "project")].key.clone();
    app.expanded.insert(project, false);
    app.rebuild();
    let screen = rendered(&mut app, 120, 30);
    let line = |screen: &str, text: &str| {
        screen
            .lines()
            .find(|line| line.contains(text))
            .unwrap_or_else(|| panic!("{text} not drawn:\n{screen}"))
            .to_owned()
    };
    assert!(line(&screen, "Fix B").contains("Fix B ↳ Lead"), "{screen}");
    // Narrow, the name shortens and the tag stays whole.
    app.teams
        .names
        .insert("k-200".into(), "Lead the release".into());
    app.teams
        .names
        .insert("k-202".into(), "Fix the flaky parser test".into());
    for pane in &mut app.panes {
        for agent in &mut pane.agents {
            if agent.pid == 202 {
                agent.title = "Fix the flaky parser test".into();
            }
        }
    }
    app.rebuild();
    let narrow = rendered(&mut app, 40, 20);
    let row = line(&narrow, "↳");
    assert!(row.contains("↳ Lead the release"), "{narrow}");
    assert!(row.contains("Fix t…"), "{narrow}");
    assert!(!row.contains("Fix the flaky parser test"), "{narrow}");
    // A manager the chooser does not list gives no tag.
    app.teams.names.remove("k-200");
    let screen = rendered(&mut app, 120, 30);
    assert!(!screen.contains('↳'), "{screen}");
}

#[test]
fn history_tags_managers_and_names_every_members_manager() {
    let mut app = team_fixture();
    let lead = app.panes[0].clone();
    let member = app.panes[2].clone();
    let mut entries = [
        activity(&lead, State::Idle, 2),
        activity(&member, State::Running, 1),
    ];
    entries[0].pid = 200;
    entries[0].title = "Lead".into();
    entries[1].pid = 201;
    entries[1].title = "Fix A".into();
    for entry in &mut entries {
        entry.provider = "omp".into();
        entry.session_id = format!("s-{}", entry.pid);
    }
    let (lead_key, member_key) = (entries[0].conversation(), entries[1].conversation());
    app.teams.managers.insert(lead_key.clone());
    app.teams.names.insert(lead_key.clone(), "Lead".into());
    app.teams.managed_by.insert(member_key, vec![lead_key]);
    app.history = entries.to_vec();
    app.rebuild_history();
    let screen = rendered(&mut app, 160, 30);
    let history: Vec<&str> = screen
        .lines()
        .filter(|line| line.contains("project / "))
        .collect();
    assert!(
        history.iter().any(|line| line.contains("[Manager] Lead")),
        "{screen}"
    );
    assert!(
        history.iter().any(|line| line.contains("Fix A ↳ Lead")),
        "{screen}"
    );
}

#[test]
fn muted_agents_show_the_glyph_and_the_mute_key_toggles_them() {
    let mut app = team_fixture();
    let glyph = app.icons.get(Icon::Muted);
    // Nothing muted: the key mutes the selection; tagged, the tagged agents.
    app.selected = row_of(&app, "Fix A");
    assert_eq!(
        app.mark_targets(Mark::Mute, true),
        Ok((vec!["k-201".to_owned()], true))
    );
    app.tags.insert(app.rows[row_of(&app, "Lead")].key.clone());
    app.tags.insert(app.rows[row_of(&app, "Fix B")].key.clone());
    assert_eq!(
        app.mark_targets(Mark::Mute, true),
        Ok((vec!["k-202".to_owned(), "k-200".to_owned()], true))
    );
    // An overview card's key takes its agent alone.
    assert_eq!(
        app.mark_targets(Mark::Mute, false),
        Ok((vec!["k-201".to_owned()], true))
    );
    app.tags.clear();
    // Muted, every view marks it beside its status, and the key unmutes.
    app.teams.muted.insert("k-201".into());
    assert_eq!(
        app.mark_targets(Mark::Mute, true),
        Ok((vec!["k-201".to_owned()], false))
    );
    // The list's column, left of the panels beside it.
    let mark = |screen: &str, title: &str| {
        screen
            .lines()
            .map(|line| line.chars().take(90).collect::<String>())
            .find(|line| line.contains(title))
            .unwrap_or_else(|| panic!("{title} not drawn:\n{screen}"))
            .contains(glyph)
    };
    let tree = rendered(&mut app, 160, 40);
    assert!(mark(&tree, "Fix A") && !mark(&tree, "Lead"), "{tree}");
    assert_eq!(app.mute_hint(), "unmute");
    app.config.layout = crate::chooser_layout::Layout::default();
    app.rebuild();
    app.selected = row_of(&app, "Fix A");
    let projects = rendered(&mut app, 200, 50);
    assert!(
        mark(&projects, "Fix A") && !mark(&projects, "Lead"),
        "{projects}"
    );
    // History rows too.
    let mut entry = activity(&app.panes[2], State::Idle, 1);
    entry.title = "Fix A".into();
    entry.session_id = "s-201".into();
    app.update_history(vec![entry.clone()]);
    app.teams.muted = HashSet::from([entry.conversation()]);
    app.focus = Focus::History;
    let history = rendered(&mut app, 200, 50);
    let line = history
        .lines()
        .find(|line| line.contains("Activity history"))
        .map(|_| history.split("Activity history").nth(1).unwrap().to_owned())
        .unwrap();
    assert!(
        line.lines()
            .any(|row| row.contains("Fix A") && row.contains(glyph)),
        "{history}"
    );
    // A row with no mark keeps its age and title in line with a marked one.
    let mut other = activity(&app.panes[0], State::Idle, 2);
    other.title = "Unmarked".into();
    other.session_id = "s-209".into();
    app.update_history(vec![entry.clone(), other]);
    let history = rendered(&mut app, 200, 50);
    let column = |title: &str| {
        history
            .lines()
            .filter_map(|line| line.char_indices().nth(100).map(|(at, _)| &line[at..]))
            .find_map(|row| row.find(title).map(|at| row[..at].chars().count()))
            .unwrap_or_else(|| panic!("{title} not in history:\n{history}"))
    };
    assert_eq!(column("Fix A"), column("Unmarked"), "{history}");
    // Nothing to mute on a project's header.
    app.focus = Focus::Tree;
    app.selected = 0;
    assert!(app.mark_targets(Mark::Mute, true).is_err());
}

#[test]
fn history_lists_muted_agents_below_the_rest_and_the_jump_dialog_ranks_them_last() {
    let mut app = team_fixture();
    let entry = |pane: usize, title: &str, session: &str, time: i64| {
        let mut entry = activity(&app.panes[pane], State::Idle, time);
        entry.title = title.into();
        entry.session_id = session.into();
        entry
    };
    let (muted, plain, other) = (
        entry(2, "Fix muted", "s-301", 3),
        entry(0, "Fix plain", "s-302", 2),
        entry(1, "Fix other", "s-303", 1),
    );
    app.teams.muted = HashSet::from([muted.conversation()]);
    app.update_history(vec![muted.clone(), plain.clone(), other.clone()]);
    let titles = |app: &App| {
        app.history_rows
            .iter()
            .map(|i| app.history[*i].title.clone())
            .collect::<Vec<_>>()
    };
    // The muted one first in the history's order goes below; the rest keep theirs.
    assert_eq!(titles(&app), ["Fix plain", "Fix other", "Fix muted"]);
    // A Muted line parts them; a click on it picks nothing, one below it the muted row.
    let screen = rendered(&mut app, 160, 40);
    assert!(screen.contains(" Muted ─"), "{screen}");
    assert_eq!(app.history_muted_line(), Some(2));
    assert_eq!(app.history_row_at(1), Some(1));
    assert_eq!(app.history_row_at(2), None);
    assert_eq!(app.history_row_at(3), Some(2));
    // A panel too short for all three scrolls the muted row into view below the line.
    app.history_height = 3;
    app.history_selected = 2;
    app.keep_visible();
    assert_eq!(app.history_offset, 1);
    assert_eq!(app.history_row_at(2), Some(2));
    // A filter keeps the split.
    app.query = "fix".into();
    app.rebuild();
    assert_eq!(titles(&app), ["Fix plain", "Fix other", "Fix muted"]);
    // Unmuted, it takes its place again.
    app.teams.muted.clear();
    app.rebuild();
    assert_eq!(titles(&app), ["Fix muted", "Fix plain", "Fix other"]);
    // The jump dialog: a muted name after the unmuted ones it outranks.
    app.teams.muted = HashSet::from([muted.conversation()]);
    let shown: Vec<String> = app
        .switcher_shown("fix")
        .into_iter()
        .map(|entry| entry.title)
        .collect();
    assert_eq!(
        shown.last().map(String::as_str),
        Some("Fix muted"),
        "{shown:?}"
    );
}

#[test]
fn the_workers_first_history_takes_its_own_order_keeping_the_selected_agent() {
    let mut app = team_fixture();
    let entry = |pane: usize, title: &str, session: &str| {
        let mut entry = activity(&app.panes[pane], State::Idle, 1);
        entry.title = title.into();
        entry.session_id = session.into();
        entry
    };
    let (older, newer) = (entry(0, "Older", "s-older"), entry(2, "Newer", "s-newer"));
    let titles = |app: &App| -> Vec<String> {
        app.history_rows
            .iter()
            .map(|i| app.history[*i].title.clone())
            .collect()
    };
    // The snapshot's order, the owner on its second row.
    app.refresh_history(vec![older.clone(), newer.clone()], true);
    app.focus = Focus::History;
    app.history_selected = 1;
    // The worker lists them newest first: its first listing reorders.
    app.refresh_history(vec![newer.clone(), older.clone()], false);
    assert_eq!(titles(&app), ["Newer", "Older"]);
    assert_eq!(app.selected_history().unwrap().title, "Newer");
    // Later listings keep this chooser's order.
    app.refresh_history(vec![older.clone(), newer.clone()], true);
    assert_eq!(titles(&app), ["Newer", "Older"]);
    // A selection on the snapshot's top row stays on the listing's.
    app.history_selected = 0;
    app.refresh_history(vec![older.clone(), newer.clone()], false);
    assert_eq!(app.selected_history().unwrap().title, "Older");
    app.refresh_history(vec![newer, older], false);
    assert_eq!(app.history_selected, 0);
    assert_eq!(app.selected_history().unwrap().title, "Newer");
}

#[test]
fn a_live_agent_whose_status_went_stale_says_for_how_long_in_history() {
    let mut app = team_fixture();
    let mut entry = activity(&app.panes[2], State::Unknown, 1);
    entry.title = "Gone quiet".into();
    entry.session_id = "s-quiet".into();
    app.update_history(vec![entry.clone()]);
    let now = chrono::Utc::now().timestamp_millis();
    app.teams
        .stale
        .insert(entry.conversation(), now - 3 * 3_600_000 - 60_000);
    app.focus = Focus::History;
    let row = |app: &mut App| {
        let screen = rendered(app, 200, 50);
        screen
            .split("Activity history")
            .nth(1)
            .and_then(|panel| panel.lines().find(|row| row.contains("Gone quiet")))
            .map(str::to_owned)
            .unwrap_or_else(|| panic!("no history row:\n{screen}"))
    };
    assert!(row(&mut app).contains("status stale for 3h"));
    // Exited, it has no status to go stale.
    entry.exited = true;
    app.update_history(vec![entry]);
    assert!(!row(&mut app).contains("stale"));
}

#[test]
fn kept_conversations_show_the_pin_and_the_keep_key_toggles_them() {
    let mut app = team_fixture();
    let glyph = app.icons.get(Icon::Kept);
    app.selected = row_of(&app, "Fix A");
    assert_eq!(
        app.mark_targets(Mark::Keep, true),
        Ok((vec!["k-201".to_owned()], true))
    );
    assert_eq!(app.keep_hint(), "keep");
    app.tags.insert(app.rows[row_of(&app, "Lead")].key.clone());
    app.tags.insert(app.rows[row_of(&app, "Fix B")].key.clone());
    assert_eq!(
        app.mark_targets(Mark::Keep, true),
        Ok((vec!["k-202".to_owned(), "k-200".to_owned()], true))
    );
    assert_eq!(
        app.mark_targets(Mark::Keep, false),
        Ok((vec!["k-201".to_owned()], true))
    );
    app.tags.clear();
    app.teams.kept.insert("k-201".into());
    assert_eq!(
        app.mark_targets(Mark::Keep, true),
        Ok((vec!["k-201".to_owned()], false))
    );
    assert_eq!(app.keep_hint(), "unkeep");
    let mark = |screen: &str, title: &str| {
        screen
            .lines()
            .map(|line| line.chars().take(90).collect::<String>())
            .find(|line| line.contains(title))
            .unwrap_or_else(|| panic!("{title} not drawn:\n{screen}"))
            .contains(glyph)
    };
    let tree = rendered(&mut app, 160, 40);
    assert!(mark(&tree, "Fix A") && !mark(&tree, "Lead"), "{tree}");
    assert!(
        tree.contains("unkeep"),
        "the footer names the key's effect:\n{tree}"
    );
    // An exited conversation shows when auto-delete deletes it, and the bookmark once kept.
    let mut entry = activity(&app.panes[2], State::Idle, 1);
    entry.title = "Gone soon".into();
    entry.session_id = "s-gone".into();
    entry.exited = true;
    app.update_history(vec![entry.clone()]);
    let key = entry.conversation();
    let now = chrono::Utc::now().timestamp_millis();
    app.teams
        .deletes
        .insert(key.clone(), now + 2 * 86_400_000 + 60_000);
    app.focus = Focus::History;
    let history = rendered(&mut app, 200, 50);
    let row = |screen: &str| {
        screen
            .split("Activity history")
            .nth(1)
            .and_then(|panel| panel.lines().find(|row| row.contains("Gone soon")))
            .map(str::to_owned)
            .unwrap_or_else(|| panic!("no history row:\n{screen}"))
    };
    assert!(row(&history).contains("deletes in 2d"), "{history}");
    assert!(!row(&history).contains(glyph), "{history}");
    app.teams.deletes.clear();
    app.teams.kept.insert(key);
    let history = rendered(&mut app, 200, 50);
    assert!(
        row(&history).contains(glyph) && !row(&history).contains("deletes"),
        "{history}"
    );
    assert_eq!(
        app.mark_targets(Mark::Keep, false),
        Ok((vec![entry.conversation()], false))
    );
    app.focus = Focus::Tree;
    app.selected = 0;
    assert!(app.mark_targets(Mark::Keep, true).is_err());
}

#[test]
fn ephemeral_conversations_show_the_hourglass_live_and_exited() {
    let mut app = team_fixture();
    let glyph = app.icons.get(Icon::Ephemeral);
    let mark = |screen: &str, title: &str| {
        screen
            .lines()
            .map(|line| line.chars().take(90).collect::<String>())
            .find(|line| line.contains(title))
            .unwrap_or_else(|| panic!("{title} not drawn:\n{screen}"))
            .contains(glyph)
    };
    let tree = rendered(&mut app, 160, 40);
    assert!(!mark(&tree, "Fix A"), "{tree}");
    app.teams.ephemeral.insert("k-201".into());
    let tree = rendered(&mut app, 160, 40);
    assert!(mark(&tree, "Fix A") && !mark(&tree, "Lead"), "{tree}");
    // An exited one shows it with when it goes.
    let mut entry = activity(&app.panes[2], State::Idle, 1);
    entry.title = "Gone soon".into();
    entry.session_id = "s-gone".into();
    entry.exited = true;
    app.update_history(vec![entry.clone()]);
    let key = entry.conversation();
    app.teams.ephemeral.insert(key.clone());
    app.teams
        .deletes
        .insert(key, chrono::Utc::now().timestamp_millis() + 20 * 60_000);
    app.focus = Focus::History;
    let history = rendered(&mut app, 200, 50);
    let row = history
        .split("Activity history")
        .nth(1)
        .and_then(|panel| panel.lines().find(|row| row.contains("Gone soon")))
        .unwrap_or_else(|| panic!("no history row:\n{history}"));
    assert!(
        row.contains(glyph) && row.contains("deletes in"),
        "{history}"
    );
}

#[test]
fn deletion_times_count_down_rounded_down_as_the_apps_do() {
    // As the apps count down: rounded down.
    let hour = 3_600_000;
    assert_eq!(deletes_in(72 * hour, 0), "deletes in 3d");
    assert_eq!(deletes_in(71 * hour, 0), "deletes in 2d");
    assert_eq!(deletes_in(24 * hour, 0), "deletes in 1d");
    assert_eq!(deletes_in(23 * hour + 54 * 60_000, 0), "deletes in 23h");
    assert_eq!(deletes_in(hour, 0), "deletes in 1h");
    assert_eq!(deletes_in(59 * 60_000, 0), "deletes in 59m");
    assert_eq!(deletes_in(30_000, 0), "deletes soon");
    assert_eq!(deletes_in(0, hour), "deletes soon");
}

#[test]
fn members_stay_in_place_when_their_manager_is_not_shown() {
    // Searched away.
    let mut app = team_fixture();
    app.query = "fix".into();
    app.rebuild();
    assert!(app.rows.iter().any(|row| row.label == "1: Fix A"));
    assert!(app.rows.iter().all(|row| row.label != "Fix A"));
    // Its project folded.
    let mut app = team_fixture();
    app.expanded
        .insert(app.rows[row_of(&app, "project")].key.clone(), false);
    app.rebuild();
    let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(labels, ["other", "0: Fix B *", "project"]);
    // Its folded tab shows another agent that is not its member.
    let mut app = team_fixture();
    let stranger = vendetta_protocol::agent::Agent {
        pid: 203,
        title: "Stranger".into(),
        ..app.panes[0].agents[0].clone()
    };
    app.panes[1].agents.push(stranger);
    app.rebuild();
    assert!(app.rows.iter().any(|row| row.label == "1: Fix A"));
    assert!(app.rows.iter().all(|row| !row.label.contains(" / Fix B")));
}

#[test]
fn team_actions_refuse_what_the_worker_would() {
    let mut app = team_fixture();
    let lead = row_of(&app, "Lead");
    // Nothing tagged.
    app.selected = lead;
    app.absorb_mode();
    assert!(app.error.starts_with("Tag the agents"), "{}", app.error);
    // Teams nest: a member may manage, and a manager may join a team,
    // but never one it leads at any depth.
    let fix_a = app.rows[row_of(&app, "Fix A")].key.clone();
    app.tags.insert(fix_a.clone());
    app.selected = row_of(&app, "Fix B");
    app.absorb_mode();
    assert!(
        matches!(&app.mode, Mode::Absorb { manager, .. } if manager.key == "k-202"),
        "{}",
        app.error
    );
    app.mode = Mode::Normal;
    app.tags.clear();
    app.tags.insert(app.rows[lead].key.clone());
    app.selected = row_of(&app, "Fix A");
    app.absorb_mode();
    assert_eq!(
        app.error,
        "Lead leads Fix A's team, so it cannot join it; untag it."
    );
    app.error.clear();
    app.tags.insert(fix_a.clone());
    app.release_mode();
    assert!(matches!(&app.mode, Mode::Release(agents) if agents.len() == 2));
    app.mode = Mode::Normal;
    assert_eq!(app.team_refusal(&app.tagged_team_agents()), None);
    // The selected manager takes the tagged agents.
    app.tags.clear();
    app.tags.insert(fix_a);
    app.selected = lead;
    app.absorb_mode();
    let Mode::Absorb { manager, members } = &app.mode else {
        panic!("no confirmation: {}", app.error);
    };
    assert_eq!(manager.key, "k-200");
    assert_eq!(
        members.iter().map(|m| m.key.as_str()).collect::<Vec<_>>(),
        ["k-201"]
    );
    let screen = rendered(&mut app, 120, 30);
    assert!(
        screen.contains("Make Lead the manager of 1 tagged agent?"),
        "{screen}"
    );
    assert!(screen.contains("already its member"), "{screen}");
    // Releasing a manager dissolves its team.
    app.mode = Mode::Normal;
    app.tags.clear();
    app.release_mode();
    let screen = rendered(&mut app, 120, 30);
    assert!(screen.contains("Dissolve 1 team?"), "{screen}");
    assert!(
        screen.contains("its 2 members go on without it"),
        "{screen}"
    );
    // The Master never manages.
    app.mode = Mode::Normal;
    app.teams.masters.insert("k-202".into());
    app.teams.managers.clear();
    app.teams.managed_by.clear();
    app.rebuild();
    app.tags.insert(app.rows[row_of(&app, "Fix A")].key.clone());
    app.selected = row_of(&app, "Fix B");
    app.absorb_mode();
    assert!(
        app.error.contains("The Master leads every agent"),
        "{}",
        app.error
    );
}

#[test]
fn the_team_choice_key_opens_on_a_manager_only() {
    let mut app = team_fixture();
    app.selected = row_of(&app, "Fix A");
    let refusal = app.team_choice_manager().unwrap_err();
    assert_eq!(
        refusal,
        "E sets a manager's team model and effort; select a manager."
    );
    let offered = |screen: String| {
        screen
            .replace('\u{a0}', " ")
            .contains("E team model & effort")
    };
    assert!(!offered(rendered(&mut app, 220, 40)));
    app.selected = row_of(&app, "Lead");
    let manager = app.team_choice_manager().unwrap();
    assert_eq!(
        (manager.key.as_str(), manager.name.as_str()),
        ("k-200", "Lead")
    );
    // The footer offers it on a manager.
    assert!(offered(rendered(&mut app, 220, 40)));
    app.team_dialog = Some(crate::launch_ui::TeamDialog::new(
        manager.key,
        manager.name,
        manager.project,
    ));
    let screen = rendered(&mut app, 120, 30);
    assert!(screen.contains("Team model & effort"), "{screen}");
    assert!(screen.contains("Manager"), "{screen}");
    assert!(screen.contains("Lead"), "{screen}");
    // With no save under way, the Master key closes it.
    app.focus_master();
    assert!(app.team_dialog.is_none());
}

#[test]
fn renaming_a_row_with_one_agent_names_its_conversation() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    let agent = |pid: u32, session: &str, title: &str| vendetta_protocol::agent::Agent {
        provider: "claude".parse().unwrap(),
        title: title.into(),
        pid,
        session_id: session.into(),
        state: vendetta_protocol::State::Idle,
        question_pending: false,
        detail: String::new(),
        updated_ms: 0,
        source: String::new(),
        cwd: "/tmp/project".into(),
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    };
    let mut fixture = panes();
    fixture[0].agents.push(agent(200, "s-0", "Fix it"));
    fixture[2].agents.push(agent(201, "s-1", "One"));
    fixture[2].agents.push(agent(202, "s-2", "Two"));
    app.panes = fixture;
    app.rebuild();
    let row = |app: &App, kind: Kind, pane: usize| {
        app.rows
            .iter()
            .position(|row| row.kind == kind && row.members.contains(&pane))
            .unwrap()
    };
    app.selected = row(&app, Kind::Pane, 0);
    assert_eq!(
        app.name_subject(),
        Some((crate::ui::live_key("claude", 200, "s-0"), "Fix it".into()))
    );
    // A tab with two agents, a pane without one, and a session rename
    // in tmux as before.
    for (kind, pane) in [(Kind::Window, 2), (Kind::Pane, 1), (Kind::Session, 0)] {
        app.selected = row(&app, kind, pane);
        assert_eq!(app.name_subject(), None);
        assert!(app.rename_subject().is_some());
    }
}

#[test]
fn searching_selects_the_row_named_like_the_query() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.selected = 0;
    app.query = "tab 1".into();
    app.rebuild();
    app.select_search_match();
    assert!(
        app.rows[app.selected].label.contains("tab 1"),
        "{}",
        app.rows[app.selected].label
    );
    // A query that matches only what rows hold, not their names, keeps
    // the selection the rebuild left.
    app.query = "terminal".into();
    app.rebuild();
    let kept = app.selected;
    app.select_search_match();
    assert_eq!(app.selected, kept);
}

#[test]
fn private_numeric_ids_do_not_merge_or_expand_deletion_scope() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    let public = panes().remove(0);
    let mut private = public.clone();
    private.server = "private,2".into();
    private.managed_project = Some(public.project().to_owned());
    app.panes = vec![public, private];
    app.rebuild();
    assert_eq!(
        app.rows
            .iter()
            .filter(|row| row.kind == Kind::Window)
            .count(),
        2
    );
    assert_eq!(
        app.rows
            .iter()
            .map(|row| &row.key)
            .collect::<HashSet<_>>()
            .len(),
        app.rows.len()
    );
    app.selected = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Pane && row.pane == Some(1))
        .unwrap();
    assert_eq!(app.selected_target(), Some(app.panes[1].location()));
    app.kill_mode(false);
    let Mode::Kill { deletion, .. } = &app.mode else {
        panic!("missing exact confirmation")
    };
    assert!(vendetta_protocol_rt::deletion::validate_members(deletion, &app.panes).is_ok());
    assert!(Deletion::contains(&deletion.targets, &app.panes[1]));
    assert!(!Deletion::contains(&deletion.targets, &app.panes[0]));
    let mut changed = app.panes.clone();
    changed[1].server = "private,3".into();
    assert!(vendetta_protocol_rt::deletion::validate_members(deletion, &changed).is_err());
}

#[test]
fn deletion_scope_enumerates_all_descendants_without_prefix_matches() {
    let mut all = panes();
    let mut unrelated = all[0].clone();
    unrelated.session = "$10".into();
    unrelated.window = "@10".into();
    unrelated.id = "%10".into();
    all.push(unrelated);
    let session = vec![(
        Kind::Session,
        TerminalRef::new("test,1".into(), "$1".into()),
    )];
    assert_eq!(
        all.iter()
            .filter(|pane| Deletion::contains(&session, pane))
            .map(|pane| pane.id.as_str())
            .collect::<Vec<_>>(),
        vec!["%0", "%1", "%2"]
    );
    let window = vec![(
        Kind::Window,
        TerminalRef::new("test,1".into(), "$1:@0".into()),
    )];
    assert_eq!(
        all.iter()
            .filter(|pane| Deletion::contains(&window, pane))
            .map(|pane| pane.id.as_str())
            .collect::<Vec<_>>(),
        vec!["%0", "%1"]
    );
    let tagged = vec![
        (
            Kind::Pane,
            TerminalRef::new("test,1".into(), "$1:@0.%1".into()),
        ),
        (
            Kind::Pane,
            TerminalRef::new("test,1".into(), "$1:@1.%2".into()),
        ),
    ];
    assert_eq!(
        all.iter()
            .filter(|pane| Deletion::contains(&tagged, pane))
            .map(|pane| pane.id.as_str())
            .collect::<Vec<_>>(),
        vec!["%1", "%2"]
    );
}
use crate::terminal::tests::panes;

/// Makes pane `index` of `app` the Master's: in Chats, in the Master's
/// folder, its agent listed `master: true`; then rebuilds.
fn make_master(app: &mut App, index: usize) {
    let folder = vendetta_protocol_rt::master_directory()
        .to_string_lossy()
        .into_owned();
    let pane = &mut app.panes[index];
    pane.session_name = vendetta_protocol::CHATS.into();
    pane.cwd = folder.clone();
    let agent = pane
        .agents
        .last_mut()
        .expect("the Master's pane has an agent");
    agent.cwd = folder;
    let key = format!("master-{}", agent.pid);
    app.teams
        .live
        .insert((agent.provider.to_string(), agent.pid), key.clone());
    app.teams.masters.insert(key);
    app.rebuild();
}

/// Four projects, each its own session: alpha, beta, Chats with a chat, and
/// Chats with the Master (pane 3).
fn master_fixture(sort: Sort, reverse: bool) -> App {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Sessions,
        sort,
        ..tree()
    });
    let mut fixture = tracked_panes();
    let mut master = fixture[2].clone();
    master.id = "%9".into();
    master.window = "@9".into();
    master.window_index = 3;
    master.pid = 900;
    master.agents[0].pid = 900;
    fixture.push(master);
    app.panes = fixture;
    for (i, name) in ["alpha", "beta", vendetta_protocol::CHATS]
        .into_iter()
        .enumerate()
    {
        app.panes[i].session = format!("${i}");
        app.panes[i].session_name = name.into();
        app.panes[i].activity = i as u64;
        app.panes[i].window = format!("@{i}");
    }
    // The Master's pane is a tab of the Chats session.
    app.panes[3].session = "$2".into();
    app.panes[3].activity = 2;
    app.panes[0].agents[0].state = State::Running;
    app.panes[1].agents[0].state = State::Input;
    app.reverse = reverse;
    make_master(&mut app, 3);
    app
}

#[test]
fn the_master_then_chats_first_in_every_sort_preserves_navigation() {
    for sort in [Sort::Steady, Sort::Name, Sort::Activity, Sort::Status] {
        for reverse in [false, true] {
            let mut app = master_fixture(sort, reverse);
            let headers: Vec<_> = app.rows.iter().map(|row| row.label.clone()).collect();
            assert_eq!(headers[..2], [MASTER_LABEL, vendetta_protocol::CHATS]);
            let mut ordinary = vec!["alpha", "beta"];
            // Activity puts beta (1) ahead of alpha (0); Status the one needing
            // you; Steady, with nothing created, the name.
            if !matches!(sort, Sort::Name | Sort::Steady) != reverse {
                ordinary.reverse();
            }
            assert_eq!(headers[2..], ordinary, "reverse {reverse}");
            // The Master's header holds the Master alone, Chats the chat.
            assert_eq!(app.rows[0].key, MASTER_GROUP);
            assert_eq!(app.rows[0].members, [3]);
            assert_eq!(app.rows[1].members, [2]);
            app.selected = row_of(&app, "beta");
            app.rebuild();
            assert_eq!(app.rows[app.selected].label, "beta");
            app.focus_master();
            // The Master's agent row, not its header.
            let master = &app.rows[app.selected];
            assert!(master.kind != Kind::Session && master.members == [3]);
            assert!(app.error.is_empty(), "{}", app.error);
            app.move_project(1);
            assert_eq!(
                app.rows[app.selected].label,
                vendetta_protocol::CHATS,
                "the next project is Chats"
            );
            let navigated = app.rows[app.selected].key.clone();
            app.rebuild();
            assert_eq!(app.rows[app.selected].key, navigated);
        }
    }
}

#[test]
fn a_chat_in_chats_is_not_the_master() {
    let mut app = master_fixture(Sort::Name, false);
    // The chat runs in Chats too, in a chat's folder, listed without `master`.
    let chat = vendetta_protocol_rt::chats_directory()
        .join("2026-11-25-plan")
        .to_string_lossy()
        .into_owned();
    app.panes[2].cwd = chat.clone();
    app.panes[2].agents[0].cwd = chat;
    app.rebuild();
    let chats = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Session && row.label == vendetta_protocol::CHATS)
        .unwrap();
    assert_eq!(app.rows[chats].members, [2]);
    assert!(!app.master_pane(&app.panes[2]));
    assert!(app.master_pane(&app.panes[3]));
    let agent = app.team_agent(&app.panes[2].agents[0], vendetta_protocol::CHATS, "/");
    assert!(agent.is_none_or(|agent| !agent.master));
    // With no Master listed, nothing is the Master's, whatever its folder.
    app.teams.masters.clear();
    app.rebuild();
    assert!(!app.rows.iter().any(|row| row.key == MASTER_GROUP));
    let chats = app
        .rows
        .iter()
        .position(|row| row.label == vendetta_protocol::CHATS)
        .unwrap();
    assert_eq!(chats, 0);
    let mut members = app.rows[chats].members.clone();
    members.sort();
    assert_eq!(members, [2, 3]);
}

#[test]
fn the_master_header_acts_on_the_master_not_the_chats_session() {
    let mut app = master_fixture(Sort::Name, false);
    let header = &app.rows[0];
    assert_eq!(header.target(&app.panes), Some(app.panes[3].location()));
    assert!(header.rename_target(&app.panes).is_none());
    app.selected = 0;
    app.kill_mode(false);
    let Mode::Kill { deletion, .. } = &app.mode else {
        panic!("no confirmation: {}", app.error);
    };
    let closed: Vec<_> = deletion
        .targets
        .iter()
        .map(|(_, target)| target.clone())
        .collect();
    assert_eq!(closed, [app.panes[3].location()]);
    // Deleting Chats closes its chats and keeps the Master.
    app.mode = Mode::Normal;
    app.selected = row_of(&app, vendetta_protocol::CHATS);
    app.kill_mode(false);
    let Mode::Kill { deletion, .. } = &app.mode else {
        panic!("no confirmation: {}", app.error);
    };
    let closed: Vec<_> = deletion
        .targets
        .iter()
        .map(|(_, target)| target.clone())
        .collect();
    assert_eq!(closed, [app.panes[2].location()]);
}

#[test]
fn escape_shows_every_project_even_one_with_no_agent() {
    let mut app = App::new(tree());
    app.panes = panes();
    app.query = "x".into();
    app.attention_only = true;
    app.agent_filter = View::Provider("codex".into());
    app.clear_filters();
    assert!(app.query.is_empty() && !app.attention_only);
    assert!(app.agent_filter == View::All);
    // The fixture's project has no agent, so only All lists it.
    assert!(app.rows.iter().any(|row| row.label == "project"));
    app.agent_filter = tree().view;
    app.rebuild();
    assert!(!app.rows.iter().any(|row| row.label == "project"));
    app.clear_filters();
    assert!(app.rows.iter().any(|row| row.label == "project"));
}

#[test]
fn focus_master_cancels_modes_clears_filters_and_reports_absence() {
    let mut app = App::new(tree());
    app.panes = tracked_panes();
    make_master(&mut app, 0);
    for mode in [
        Mode::Normal,
        Mode::Search,
        Mode::Rename("unsubmitted".into()),
        Mode::Help,
    ] {
        app.mode = mode;
        app.focus = Focus::History;
        app.query = "no match".into();
        app.attention_only = true;
        app.agent_filter = View::Provider("codex".into());
        app.focus_master();
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.focus == Focus::Tree);
        assert!(app.rows[app.selected].members.contains(&0));
        assert!(app.query.is_empty());
        assert!(app.agent_filter == View::All);
        assert!(!app.attention_only);
    }
    app.begin_jump("a".into());
    app.focus_master();
    assert!(matches!(app.mode, Mode::Normal));
    // No agent is listed as the Master: the Master key says so and stays put.
    app.teams.masters.clear();
    app.rebuild();
    let selected = app.rows[app.selected].key.clone();
    app.focus_master();
    assert!(app.error.contains("no Master"), "{}", app.error);
    assert_eq!(app.rows[app.selected].key, selected);
    assert!(!app.rows.iter().any(|row| row.key == MASTER_GROUP));
    app.config.master.start = Some(Default::default());
    app.focus_master();
    assert_eq!(app.error, "The Master agent is not running.");
}

#[test]
fn agents_are_found_by_the_state_the_legend_names() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    for (pane, state) in [(1, State::Unknown), (2, State::Input)] {
        app.panes[pane]
            .agents
            .push(vendetta_protocol::agent::Agent {
                question_pending: false,
                provider: "claude".parse().unwrap(),
                title: format!("agent {pane}"),
                pid: 40 + pane as u32,
                session_id: format!("s{pane}"),
                state,
                detail: String::new(),
                updated_ms: 0,
                source: "hook".into(),
                cwd: String::new(),
                bridge_stale_ms: None,
                limit_resets_ms: None,
                auth_failed: None,
                background: None,
                running_jobs: 0,
                turn_started_ms: None,
                permission_mode: None,
                choice_ms: None,
                compacting_ms: None,
                headless: false,
            });
    }
    for (query, found, hidden) in [
        ("unknown", "agent 1", "agent 2"),
        ("waiting", "agent 2", "agent 1"),
    ] {
        app.query = query.into();
        app.rebuild();
        let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
        assert!(
            labels.iter().any(|label| label.contains(found)),
            "{query}: {labels:?}"
        );
        assert!(
            !labels.iter().any(|label| label.contains(hidden)),
            "{query}: {labels:?}"
        );
    }
}

#[test]
fn focus_master_selects_the_master_agent_not_the_selected_terminal() {
    // %0 is the project's selected terminal; the Master agent runs elsewhere.
    for (agent, kind) in [(2, Kind::Window), (1, Kind::Pane)] {
        let mut app = App::new(tree());
        app.panes = panes();
        app.panes[agent]
            .agents
            .push(vendetta_protocol::agent::Agent {
                question_pending: false,
                provider: "claude".parse().unwrap(),
                title: "Master".into(),
                pid: 42,
                session_id: "master".into(),
                state: State::Input,
                detail: String::new(),
                updated_ms: 0,
                source: "hook".into(),
                cwd: String::new(),
                bridge_stale_ms: None,
                limit_resets_ms: None,
                auth_failed: None,
                background: None,
                running_jobs: 0,
                turn_started_ms: None,
                permission_mode: None,
                choice_ms: None,
                compacting_ms: None,
                headless: false,
            });
        make_master(&mut app, agent);
        app.focus_master();
        let row = &app.rows[app.selected];
        assert!(row.kind == kind, "{}", row.label);
        assert!(row.members.contains(&agent));
        assert!(!row.members.contains(&0));
        assert!(app.error.is_empty());
    }
}

#[test]
fn focus_master_preserves_pending_mutations_and_their_receipts() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    for kind in 0..3 {
        let mut app = App::new(Config {
            view: View::All,
            ..tree()
        });
        app.panes = tracked_panes();
        make_master(&mut app, 0);
        app.query = "project".into();
        app.focus = Focus::History;
        app.rebuild();
        match kind {
            0 => {
                let (sender, receiver) = mpsc::channel();
                let mut dialog = crate::session_ui::Dialog::new("/tmp".into());
                dialog.set_pending_for_test(receiver);
                app.session_dialog = Some(dialog);
                app.focus_master();
                let dialog = app
                    .session_dialog
                    .as_mut()
                    .expect("pending session was dismissed");
                sender.send(Err("receipt-kept".into())).unwrap();
                assert_eq!(dialog.outcome().unwrap().unwrap_err(), "receipt-kept");
                assert!(!dialog.key(
                    crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
                    &app.config.keys,
                    terminals,
                ));
                assert!(!dialog.busy(), "uncertain creation was dispatched again");
            }
            1 => {
                let (sender, receiver) = mpsc::channel();
                let mut dialog =
                    crate::launch_ui::Dialog::new("project".into(), "/tmp".into(), vec![]);
                dialog.set_pending_for_test(receiver);
                app.launch_dialog = Some(dialog);
                app.focus_master();
                let dialog = app
                    .launch_dialog
                    .as_mut()
                    .expect("pending launch was dismissed");
                sender.send(Err("receipt-kept".into())).unwrap();
                assert!(matches!(dialog.outcome(), Some(Err(error)) if error == "receipt-kept"));
                assert!(!dialog.key(
                    crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
                    &app.config.keys,
                    terminals,
                ));
                assert!(!dialog.busy(), "uncertain launch was dispatched again");
            }
            _ => {
                app.open_schedules(terminals.socket());
                let (sender, receiver) = mpsc::channel();
                app.schedule_manager
                    .as_mut()
                    .unwrap()
                    .set_pending_for_test(receiver);
                app.focus_master();
                let manager = app
                    .schedule_manager
                    .as_mut()
                    .expect("pending schedule was dismissed");
                sender.send(Err("receipt-kept".into())).unwrap();
                manager.poll();
                assert!(!manager.busy());
            }
        }
        assert_eq!(app.query, "project", "pending shortcut changed filters");
        assert!(app.focus == Focus::History, "pending shortcut moved focus");
        assert!(rendered(&mut app, 160, 44).contains("receipt-kept"));
        // A subsequent, explicit shortcut can dismiss the completed result.
        app.focus_master();
        assert!(app.session_dialog.is_none());
        assert!(app.launch_dialog.is_none());
        assert!(app.schedule_manager.is_none());
        assert!(app.focus == Focus::Tree);
        assert!(app.rows[app.selected].members.contains(&0));
    }
}

pub(super) fn tracked_panes() -> Vec<Pane> {
    panes()
        .into_iter()
        .map(|mut pane| {
            pane.agents.push(vendetta_protocol::agent::Agent {
                question_pending: false,
                provider: "codex".parse().unwrap(),
                title: "Agent task".into(),
                pid: pane.pid,
                session_id: "thread".into(),
                state: State::Input,
                detail: String::new(),
                updated_ms: 1,
                source: "hook".into(),
                cwd: String::new(),
                bridge_stale_ms: None,
                limit_resets_ms: None,
                auth_failed: None,
                background: None,
                running_jobs: 0,
                turn_started_ms: None,
                permission_mode: None,
                choice_ms: None,
                compacting_ms: None,
                headless: false,
            });
            pane
        })
        .collect()
}
/// The projects view with two projects: alpha with two tabs, the first
/// of two panes, and beta with one.
fn projects_fixture() -> App {
    let mut app = App::new(Config {
        view: View::All,
        sort: Sort::Name,
        icons: vendetta_ui_common::icons::Icons::Text,
        ..Config::default()
    });
    let mut panes = tracked_panes();
    for pane in &mut panes {
        pane.session_name = "alpha".into();
    }
    panes[0].agents[0].title = "Alpha one".into();
    panes[2].agents[0].title = "Alpha two".into();
    let mut beta = panes[0].clone();
    beta.session = "$2".into();
    beta.session_name = "beta".into();
    beta.window = "@7".into();
    beta.id = "%7".into();
    beta.pid = 400;
    beta.agents[0].pid = 400;
    beta.agents[0].title = "Beta one".into();
    panes.push(beta);
    app.panes = panes;
    app.rebuild();
    app
}

fn labels(app: &App, rows: Vec<usize>) -> Vec<String> {
    rows.into_iter()
        .map(|index| app.rows[index].label.clone())
        .collect()
}

#[test]
fn a_failed_declared_agent_is_found_by_the_words_of_its_reason_and_by_its_code() {
    use crate::project_file_ui::tests::listing;
    let mut app = App::new(Config {
        view: View::All,
        ..tree()
    });
    app.panes = tracked_panes();
    app.teams.files = crate::project_file_ui::parse(listing(
        "/p/shop",
        "trusted",
        ["running", "running", "failed"],
    ))
    .unwrap();
    for (query, found) in [
        ("start was not confirmed", true),
        ("start_uncertain", true),
        ("never showed", true),
        ("kept exiting", false),
    ] {
        app.query = query.into();
        app.rebuild();
        assert_eq!(
            app.rows.iter().any(|row| row.label == "web"),
            found,
            "{query}"
        );
    }
}

#[test]
fn project_files_show_their_state_and_declared_agents_nest_by_their_manager() {
    use crate::project_file_ui::tests::listing;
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
    // The project shows though nothing of it runs, its file's row first
    // with its agents beneath it, and the member beneath its manager.
    let shop = row_of(&app, "shop");
    let lead = crate::project_file_ui::row_key(&folder, "lead");
    let file = crate::project_file_ui::file_row_key(&folder);
    let rows: Vec<_> = app.rows[shop + 1..]
        .iter()
        .take_while(|row| row.kind != Kind::Session)
        .map(|row| (row.label.clone(), row.parent.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            ("vendetta.toml".to_owned(), Some(app.rows[shop].key.clone())),
            ("Lead".to_owned(), Some(file.clone())),
            ("Backend".to_owned(), Some(lead.clone())),
            ("web".to_owned(), Some(file.clone())),
        ]
    );
    app.selected = shop;
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("shop ⚿"), "{screen}");
    assert!(screen.contains("Waiting for your trust"), "{screen}");
    assert!(
        screen
            .replace('\u{a0}', " ")
            .contains("A trust project file"),
        "{screen}"
    );
    app.selected = row_of(&app, "Backend");
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("Codex ≡ ⚿ Backend"), "{screen}");
    assert!(screen.contains("In Lead's team"), "{screen}");
    // Renaming and closing it are refused with the file's reason.
    assert!(app.named_in_file().unwrap().contains("[agents.backend]"));
    app.kill_mode(false);
    assert!(matches!(app.mode, Mode::Normal) && app.error.contains("not running"));
    // The trust key confirms with what the listing says it starts.
    app.selected = shop;
    app.project_file_mode();
    let Mode::ProjectFile(confirm) = &app.mode else {
        panic!("no confirmation: {}", app.error);
    };
    assert_eq!(confirm.decision, crate::project_file_ui::Decision::Trust);
    assert_eq!(confirm.hash, "h1");
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("Trust shop's vendetta.toml?"), "{screen}");
    assert!(
        screen.contains("Backend (backend) · Codex · in Lead's team, muted"),
        "{screen}"
    );
    assert!(
        screen.contains("nightly · cron 0 3 * * * Europe/Athens · prompts Lead"),
        "{screen}"
    );
    app.mode = Mode::Normal;
    // A listing that did not read back decides nothing.
    app.teams.files_error = Some("did not read back".into());
    app.project_file_mode();
    assert!(matches!(app.mode, Mode::Normal) && app.error == "did not read back");
    app.teams.files_error = None;
    // Trusted: a paused agent shows its state, one awaiting approval is
    // approved alone, and running ones leave no row.
    app.teams.files = crate::project_file_ui::parse(listing(
        &folder,
        "trusted",
        ["running", "paused", "awaiting_approval"],
    ))
    .unwrap();
    let web = app.teams.files[0].agents[2].clone();
    app.teams.files[0].pending = vec![vendetta_protocol::project_file::Pending::agent(web)];
    app.rebuild();
    assert!(app.rows.iter().all(|row| row.label != "Lead"));
    app.selected = row_of(&app, "Backend");
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("Codex ≡ ‖ Backend"), "{screen}");
    assert!(
        screen.replace('\u{a0}', " ").contains("Enter start"),
        "{screen}"
    );
    app.selected = row_of(&app, "web");
    app.project_file_mode();
    let Mode::ProjectFile(confirm) = &app.mode else {
        panic!("no confirmation: {}", app.error);
    };
    assert_eq!(
        confirm.decision,
        crate::project_file_ui::Decision::Approve(vec![("agent".into(), "web".into())])
    );
}

#[test]
fn two_workers_files_in_one_folder_are_told_apart() {
    use crate::project_file_ui::{Decision, tests::listing};
    use serde_json::json;
    let on = |worker: &str, state: &str, agents: [&str; 3]| {
        let mut file = listing("/p/shop", state, agents)["files"][0].take();
        file["worker"] = json!(worker);
        file["hash"] = json!(format!("of-{worker}"));
        file["schedules"][0]["id"] = json!(format!("nightly-{worker}"));
        file
    };
    let files = |files: Vec<serde_json::Value>| {
        crate::project_file_ui::parse(json!({"files": files})).unwrap()
    };
    let mut app = App::new(Config {
        view: View::All,
        sort: Sort::Name,
        icons: vendetta_ui_common::icons::Icons::Text,
        ..tree()
    });
    app.panes = tracked_panes();
    app.teams.files = files(vec![
        on("lab", "untrusted", ["untrusted"; 3]),
        on("mac", "untrusted", ["untrusted"; 3]),
    ]);
    app.schedules = vec![
        serde_json::from_value(json!({
            "schedule": {"id": "nightly-mac", "cron": "0 3 * * *", "at": null, "timezone": null,
                "enabled": true, "provider": "claude", "session_id": null, "reuse": false,
                "cwd": "/p/shop", "tmux_session": "shop", "prompt": "p",
                "source": {"kind": "file", "folder": "/p/shop", "id": "nightly-mac"}},
            "created_minute": 0, "last_claimed_minute": null, "last_outcome": null,
        }))
        .unwrap(),
    ];
    app.rebuild();
    let row = |app: &App, key: String| app.rows.iter().position(|row| row.key == key).unwrap();
    let file_row = |app: &App, worker: &str| {
        row(
            app,
            crate::project_file_ui::file_row_key(&format!("{worker}:/p/shop")),
        )
    };
    let agent_row = |app: &App, worker: &str, id: &str| {
        row(
            app,
            crate::project_file_ui::row_key(&format!("{worker}:/p/shop"), id),
        )
    };
    let confirmed = |app: &mut App| {
        app.project_file_mode();
        let Mode::ProjectFile(confirm) = std::mem::take(&mut app.mode) else {
            panic!("no confirmation: {}", app.error);
        };
        assert!(
            confirm.lines[0]
                .to_string()
                .ends_with(&format!(" on {}", confirm.worker.as_ref().unwrap())),
            "{:?}",
            confirm.lines[0]
        );
        (confirm.worker.unwrap(), confirm.hash, confirm.decision)
    };
    for worker in ["mac", "lab"] {
        let own = (worker.to_owned(), format!("of-{worker}"), Decision::Trust);
        // Its own row, an agent it declares, and a schedule beneath it.
        app.selected = file_row(&app, worker);
        assert_eq!(confirmed(&mut app), own);
        let key = app.rows[app.selected].key.clone();
        app.selected = agent_row(&app, worker, "web");
        assert_eq!(app.rows[app.selected].parent.as_ref(), Some(&key));
        assert_eq!(confirmed(&mut app), own);
        let detail = app.selection_detail().unwrap();
        assert!(detail[2].to_string().ends_with(&format!(" on {worker}")));
        // Its member beneath its own lead.
        let lead = app.rows[agent_row(&app, worker, "lead")].key.clone();
        app.selected = agent_row(&app, worker, "backend");
        assert_eq!(app.rows[app.selected].parent.as_ref(), Some(&lead));
        assert!(
            app.named_in_file()
                .unwrap()
                .contains(&format!(" on {worker}"))
        );
        // Its info, and what the trust key does there.
        app.selected = file_row(&app, worker);
        let terminals = &crate::terminal::tests::terminals("/unused".into());
        assert_eq!(app.open_selected(terminals), None);
        let Mode::FileInfo(place) = &app.mode else {
            panic!("no info");
        };
        let place = place.clone();
        let screen = rendered(&mut app, 200, 50).replace('\u{a0}', " ");
        assert!(
            screen.contains(&format!("Folder   /p/shop on {worker}")),
            "{screen}"
        );
        app.decide_file(&place);
        assert!(matches!(&app.mode, Mode::ProjectFile(confirm)
            if confirm.worker.as_deref() == Some(worker)));
        app.mode = Mode::Normal;
        // The rows say whose each is.
        let screen = rendered(&mut app, 200, 50).replace('\u{a0}', " ");
        assert!(
            screen.contains(&format!("vendetta.toml on {worker}  ⚿ Waiting for trust")),
            "{screen}"
        );
    }
    let schedule = row(&app, "cron:nightly-mac".into());
    let mac = app.rows[file_row(&app, "mac")].key.clone();
    assert_eq!(app.rows[schedule].parent.as_ref(), Some(&mac));
    app.selected = schedule;
    assert_eq!(confirmed(&mut app).0, "mac");
    // One folds alone.
    app.selected = file_row(&app, "mac");
    app.branch(false);
    assert!(
        app.rows
            .iter()
            .any(|row| row.key.ends_with("lab:/p/shop\x1fweb"))
    );
    assert!(
        !app.rows
            .iter()
            .any(|row| row.key.ends_with("mac:/p/shop\x1fweb"))
    );
    // The project's own row speaks for the one that needs the owner, and
    // decides on neither when none does.
    app.teams.files = files(vec![
        on("lab", "trusted", ["running"; 3]),
        on("mac", "untrusted", ["untrusted"; 3]),
    ]);
    app.rebuild();
    app.selected = row_of(&app, "shop");
    assert_eq!(confirmed(&mut app).0, "mac");
    app.teams.files = files(vec![
        on("lab", "trusted", ["running"; 3]),
        on("mac", "trusted", ["paused"; 3]),
    ]);
    app.rebuild();
    app.selected = row_of(&app, "shop");
    app.project_file_mode();
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(
        app.error,
        "Each of lab and mac runs a vendetta.toml for it; select the one to decide on."
    );
    // A chat declared in one is that one's to decide on.
    let listed = std::mem::take(&mut app.teams.files);
    let mut app = team_fixture();
    app.teams.files = listed;
    app.teams.declared.insert(
        "k-200".into(),
        crate::project_file_ui::mark(&json!({"declared": {"folder": "/p/shop",
            "worker": "mac", "id": "lead", "paused": false, "idle_stopped": false}}))
        .unwrap(),
    );
    app.rebuild();
    app.selected = row_of(&app, "Lead");
    let (worker, _, decision) = confirmed(&mut app);
    assert_eq!((worker.as_str(), decision), ("mac", Decision::Untrust));
}

#[test]
fn a_project_files_row_folds_by_folder_and_enter_shows_its_info() {
    use crate::project_file_ui::tests::listing;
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
    let key = crate::project_file_ui::file_row_key(&folder);
    let beneath = |app: &App| {
        let shop = row_of(app, "shop");
        app.rows[shop + 1..]
            .iter()
            .take_while(|row| row.kind != Kind::Session)
            .map(|row| row.label.clone())
            .collect::<Vec<_>>()
    };
    // Open while the file waits for trust, its state on the row.
    app.selected = app.rows.iter().position(|row| row.key == key).unwrap();
    let screen = rendered(&mut app, 200, 50).replace('\u{a0}', " ");
    assert!(
        screen.contains("▾ ≡ vendetta.toml  ⚿ Waiting for trust"),
        "{screen}"
    );
    assert!(screen.contains("Enter info"), "{screen}");
    assert!(screen.contains("A trust project file"), "{screen}");
    assert_eq!(beneath(&app).len(), 4);
    // Folded by the fold key, to one row; the owner's choice is kept by
    // folder, for the loop to save.
    app.branch(false);
    assert_eq!(beneath(&app), ["vendetta.toml"]);
    assert_eq!(app.file_open.get(&folder), Some(&false));
    assert!(app.file_open_changed);
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("▸ ≡ vendetta.toml"), "{screen}");
    // Its trust key still decides from the folded row.
    app.project_file_mode();
    assert!(matches!(&app.mode, Mode::ProjectFile(confirm)
            if confirm.decision == crate::project_file_ui::Decision::Trust));
    app.mode = Mode::Normal;
    app.branch(true);
    assert_eq!(beneath(&app).len(), 4);
    // Trusted with nothing waiting: folded unless the owner opened it,
    // its paused agent inside.
    app.file_open.clear();
    app.teams.files = crate::project_file_ui::parse(listing(
        &folder,
        "trusted",
        ["running", "paused", "running"],
    ))
    .unwrap();
    app.rebuild();
    assert_eq!(beneath(&app), ["vendetta.toml"]);
    app.selected = app.rows.iter().position(|row| row.key == key).unwrap();
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("▸ ≡ vendetta.toml  Trusted"), "{screen}");
    // Enter shows what it declares, its schedule in words, and the action.
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    assert_eq!(app.open_selected(terminals), None);
    assert!(matches!(&app.mode, Mode::FileInfo(shown) if *shown == folder));
    let screen = rendered(&mut app, 200, 50).replace('\u{a0}', " ");
    for shown in [
        "shop's vendetta.toml",
        "Folder   /p/shop",
        "State    Trusted",
        "Lead (lead) · Claude · opus · ⚑ manages a team",
        "Backend (backend) · Codex · in Lead's team, muted",
        "nightly · Daily at 03:00, Europe/Athens (0 3 * * *)",
        "prompts Lead",
        "A untrust project file, after confirming.",
        "Edit the file in its repository",
        "A untrust project file  Esc close",
    ] {
        assert!(screen.contains(shown), "{shown}\n{screen}");
    }
    app.decide_file(&folder);
    assert!(matches!(&app.mode, Mode::ProjectFile(confirm)
            if confirm.decision == crate::project_file_ui::Decision::Untrust));
    // Scrollable on a phone-sized terminal.
    app.mode = Mode::FileInfo(folder.clone());
    rendered(&mut app, 40, 14);
    assert!(app.help_max_scroll > 0);
    // A page's notice for the project, its file waiting for trust: its
    // file's row selected, and its info open.
    app.mode = Mode::Normal;
    app.selected = 0;
    app.teams.files =
        crate::project_file_ui::parse(listing(&folder, "untrusted", ["untrusted"; 3])).unwrap();
    app.rebuild();
    app.open_project_named("shop");
    assert!(matches!(&app.mode, Mode::FileInfo(shown) if *shown == folder));
    assert_eq!(app.rows[app.selected].key, key);
}

#[test]
fn the_projects_view_lists_projects_and_the_selected_ones_agents() {
    let mut app = projects_fixture();
    app.selected = 0;
    let text = rendered(&mut app, 200, 50);
    assert_eq!(app.list_panel(), Panel::Projects);
    assert_eq!(labels(&app, app.project_rows()), ["alpha", "beta"]);
    let agents = labels(&app, app.agent_rows());
    assert_eq!(agents.len(), 2, "{agents:?}");
    assert!(agents[0].starts_with("0: Alpha one") && agents[1].starts_with("1: Alpha two"));
    assert!(
        text.contains("Alpha two") && !text.contains("Beta one"),
        "{text}"
    );
    assert!(text.contains("Projects  1/2") && text.contains("alpha · tabs / panes  0/2"));
    // Moving through the projects shows each one's agents.
    app.move_by(1);
    assert_eq!(app.rows[app.selected].label, "beta");
    let text = rendered(&mut app, 200, 50);
    assert!(
        text.contains("Beta one") && !text.contains("Alpha two"),
        "{text}"
    );
    app.move_by(1);
    assert_eq!(app.rows[app.selected].label, "beta");
    // Right goes into a project's agents, which keep to it; left comes back.
    app.move_by(-1);
    app.branch(true);
    assert_eq!(app.list_panel(), Panel::Agents);
    assert!(app.rows[app.selected].label.starts_with("0: Alpha one"));
    app.move_by(1);
    app.move_by(1);
    assert!(app.rows[app.selected].label.starts_with("1: Alpha two"));
    assert!(rendered(&mut app, 200, 50).contains("alpha · tabs / panes  2/2"));
    app.branch(false);
    assert_eq!(app.rows[app.selected].label, "alpha");
    // Back in, at the agent last selected there.
    app.branch(true);
    assert!(app.rows[app.selected].label.starts_with("1: Alpha two"));
    // A project's agents fold and unfold as in the tree, then left leaves.
    app.move_by(-1);
    app.branch(true);
    assert!(app.is_expanded(&app.rows[app.selected].key));
    assert_eq!(app.agent_rows().len(), 4);
    app.branch(false);
    assert_eq!(app.agent_rows().len(), 2);
    app.branch(false);
    assert_eq!(app.list_panel(), Panel::Projects);
    // Tab selects the next project, from either list.
    app.branch(true);
    app.move_project(1);
    assert_eq!(app.rows[app.selected].label, "beta");
    assert_eq!(app.list_panel(), Panel::Projects);
    // Hints number the focused list's own rows from its selection.
    rendered(&mut app, 200, 50);
    assert_eq!(app.jump_hints().count, 2);
    app.activate_hint(1);
    assert_eq!(app.rows[app.selected].label, "alpha");
    app.branch(true);
    rendered(&mut app, 200, 50);
    assert_eq!(app.jump_hints().count, 2);
    app.activate_hint(1);
    assert!(app.rows[app.selected].label.starts_with("1: Alpha two"));
    // Enter on an agent row opens that tab.
    assert!(!app.opens_agents());
    assert_eq!(
        app.selected_target(),
        Some(TerminalRef::new("test,1".into(), "$1:@1".into()))
    );
    app.branch(false);
    assert_eq!(
        app.selected_target(),
        Some(TerminalRef::new("test,1".into(), "$1".into()))
    );
}

#[test]
fn enter_on_a_project_goes_into_its_agents_and_one_with_none_opens() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let mut app = projects_fixture();
    app.selected = 0;
    assert!(app.opens_agents());
    assert_eq!(app.open_selected(terminals), None);
    assert_eq!(app.list_panel(), Panel::Agents);
    assert!(app.rows[app.selected].label.starts_with("0: Alpha one"));
    // Back out and in again, at the agent last selected there.
    app.move_by(1);
    app.branch(false);
    assert_eq!(app.open_selected(terminals), None);
    assert!(app.rows[app.selected].label.starts_with("1: Alpha two"));
    // A hint that opens at once goes in the same way.
    app.branch(false);
    app.config.confirm_jumps = false;
    rendered(&mut app, 200, 50);
    assert!(app.activate_hint(1));
    assert_eq!(app.rows[app.selected].label, "beta");
    assert_eq!(app.open_selected(terminals), None);
    assert!(app.rows[app.selected].label.starts_with("0: Beta one"));
    // A project with nothing beneath it still opens its session.
    app.panes
        .extend(panes().into_iter().take(1).map(|mut pane| {
            pane.session = "$3".into();
            pane.session_name = "quiet".into();
            pane
        }));
    app.agent_filter = View::Agents;
    app.clear_filters();
    let quiet = app
        .rows
        .iter()
        .position(|row| row.label == "quiet")
        .unwrap();
    app.selected = quiet;
    if app.beneath(quiet).is_empty() {
        assert!(!app.opens_agents());
    }
    // The tree's projects open as before.
    app.config.layout = crate::chooser_layout::Layout::tree();
    app.rebuild();
    app.selected = 0;
    assert!(!app.opens_agents());
}

#[test]
fn projects_count_their_agents_by_state_beside_their_names() {
    let mut app = projects_fixture();
    app.panes[2].agents[0].state = State::Running;
    app.server = "/tmp/vendetta-test,200,2000".into();
    app.update_history(vec![gone(&app.panes[0])]);
    app.rebuild();
    let alpha = app.project_rows()[0];
    let beta = app.project_rows()[1];
    // Approval, input, running, team working, limited, idle, unknown, exited.
    assert_eq!(app.project_counts(alpha), [0, 2, 1, 0, 0, 0, 0, 1]);
    assert_eq!(app.project_counts(beta), [0, 1, 0, 0, 0, 0, 0, 0]);
    app.selected = alpha;
    let text = rendered(&mut app, 200, 50);
    let line = |name: &str| {
        text.lines()
            .find(|line| line.contains(&format!(" {name} ")) && line.contains(" ?"))
            .unwrap_or_else(|| panic!("{name}: {text}"))
            .to_owned()
    };
    let (alpha_line, beta_line) = (line("alpha"), line("beta"));
    // The count, then its state's icon.
    assert!(alpha_line.contains("1 ▶"), "{alpha_line}");
    // Beside the name, only the states a project has.
    assert!(
        alpha_line.contains(" alpha  2 ?  1 ▶  1 × "),
        "{alpha_line}"
    );
    assert!(beta_line.contains(" beta  1 ? "), "{beta_line}");
}

#[test]
fn a_projects_live_agents_then_its_exited_ones_each_most_recent_first() {
    let mut app = projects_fixture();
    // Live tabs 3 and 4, tab 4's agent the more recent; a plain tab 5;
    // conversations that exited in tabs 1 and 2, tab 2's the more recent.
    for pane in &mut app.panes[..3] {
        pane.window_index += 3;
        pane.agents[0].updated_ms = 10;
    }
    app.panes[2].agents[0].updated_ms = 20;
    let mut shell = app.panes[0].clone();
    shell.window = "@5".into();
    shell.window_index = 5;
    shell.window_name = "shell".into();
    shell.id = "%50".into();
    shell.pid = 500;
    shell.agents.clear();
    app.panes.push(shell);
    app.server = "/tmp/vendetta-test,200,2000".into();
    let exited = |tab: &str, title: &str, time: i64, pid: u32| {
        let mut entry = gone(&app.panes[0]);
        entry.tab = tab.into();
        entry.title = title.into();
        entry.updated_ms = time;
        entry.pid = pid;
        entry.session_id = title.into();
        entry
    };
    let entries = vec![
        exited("1: older", "Older", 5, 901),
        exited("2: newer", "Newer", 8, 902),
    ];
    app.update_history(entries);
    app.selected = 0;
    let agents = labels(&app, app.agent_rows());
    assert_eq!(agents.len(), 5, "{agents:?}");
    assert!(agents[0].starts_with("4: Alpha two"), "{agents:?}");
    assert!(agents[1].starts_with("3: Alpha one"), "{agents:?}");
    assert!(agents[2].starts_with("5: shell"), "{agents:?}");
    assert_eq!(agents[3..], ["2: Newer", "1: Older"]);
    // Activity reorders them.
    app.panes[0].agents[0].updated_ms = 30;
    app.rebuild();
    assert!(labels(&app, app.agent_rows())[0].starts_with("3: Alpha one"));
    // The tree keeps tab order, exited conversations at their recorded tabs.
    app.config.layout = crate::chooser_layout::Layout::tree();
    app.rebuild();
    let alpha = app
        .rows
        .iter()
        .position(|row| row.label == "alpha")
        .unwrap();
    assert_eq!(app.rows[alpha + 1].label, "1: Older");
    assert_eq!(app.rows[alpha + 2].label, "2: Newer");
}

#[test]
fn the_projects_view_previews_only_a_live_agent() {
    let mut app = projects_fixture();
    app.selected = 0;
    assert!(!app.previews_selection());
    assert!(!app.preview_visible(200, 50));
    app.branch(true);
    assert!(app.previews_selection() && app.preview_visible(200, 50));
    // History previews its live agents, not its exited ones.
    app.update_history(vec![
        activity(&app.panes[0], State::Input, 2),
        gone(&app.panes[2]),
    ]);
    app.focus = Focus::History;
    for (row, &index) in app.history_rows.clone().iter().enumerate() {
        app.history_selected = row;
        assert_eq!(app.previews_selection(), !app.history[index].exited);
    }
    // The tree previews any pane, as before.
    app.focus = Focus::Tree;
    app.config.layout = crate::chooser_layout::Layout::tree();
    app.rebuild();
    app.selected = 0;
    assert!(app.previews_selection());
}

#[test]
fn the_projects_view_searches_the_list_it_is_in() {
    let mut app = projects_fixture();
    let search = |app: &mut App, query: &str| {
        app.query = query.into();
        app.rebuild();
        app.select_search_match();
    };
    // Among the projects, a search matches their names and stays there.
    app.selected = app.project_rows()[0];
    app.begin_search();
    search(&mut app, "alpha one");
    assert!(
        app.project_rows().is_empty(),
        "an agent's title is no project's name"
    );
    search(&mut app, "bet");
    assert_eq!(labels(&app, app.project_rows()), ["beta"]);
    assert_eq!(app.list_panel(), Panel::Projects);
    assert_eq!(app.rows[app.selected].label, "beta");
    app.clear_filters();
    // In a project's agents, a search begins afresh and filters only them.
    app.selected = app.project_rows()[0];
    app.enter_agents();
    app.begin_search();
    search(&mut app, "two");
    assert_eq!(app.list_panel(), Panel::Agents);
    assert!(app.rows[app.selected].label.contains("Alpha two"));
    assert_eq!(labels(&app, app.project_rows()), ["alpha", "beta"]);
    assert_eq!(labels(&app, app.agent_rows()).len(), 1);
    // With no match the project stays selected, and says so.
    search(&mut app, "nothing");
    assert_eq!(app.rows[app.selected].label, "alpha");
    let text = rendered(&mut app, 200, 50);
    assert!(text.contains("Nothing in this project matches."), "{text}");
    search(&mut app, "two");
    assert!(app.rows[app.selected].label.contains("Alpha two"));
    // Esc in the agents goes back to their project; there it clears.
    assert!(app.leave_agents());
    assert_eq!(app.rows[app.selected].label, "alpha");
    assert!(!app.leave_agents());
}

#[test]
fn escape_in_the_projects_view_shows_every_project() {
    let mut app = projects_fixture();
    app.selected = app.project_rows()[1];
    app.begin_search();
    app.query = "beta".into();
    app.rebuild();
    assert_eq!(labels(&app, app.project_rows()), ["beta"]);
    // A project with no agent is listed once filters are cleared.
    app.panes.extend(panes().into_iter().map(|mut pane| {
        pane.session = "$3".into();
        pane.session_name = "quiet".into();
        pane.server = "test,1".into();
        pane
    }));
    app.agent_filter = View::Agents;
    app.clear_filters();
    assert_eq!(labels(&app, app.project_rows()), ["alpha", "beta", "quiet"]);
    assert_eq!(app.rows[app.selected].label, "beta");
    app.move_project(1);
    assert_eq!(app.rows[app.selected].label, "quiet");
    let text = rendered(&mut app, 200, 50);
    assert!(
        text.contains("tab 0") && !text.contains("No agents"),
        "{text}"
    );
}

#[test]
fn the_default_layout_puts_projects_and_agents_left_and_history_and_preview_right() {
    let mut app = projects_fixture();
    app.selected = 0;
    app.update_history(vec![activity(&app.panes[0], State::Input, 1)]);
    // Over a project, history takes the whole column.
    let text = rendered(&mut app, 200, 50);
    assert!(text.contains("Activity history") && !text.contains("Preview"));
    assert_eq!(app.preview_area, Rect::default());
    assert_eq!(
        app.history_area.height,
        app.projects_area.height + app.tree_area.height + 1
    );
    // Over an agent, the preview is beneath it.
    app.branch(true);
    let text = rendered(&mut app, 200, 50);
    assert!(text.contains("Activity history") && text.contains("Preview"));
    assert_eq!(app.projects_area.x, app.tree_area.x);
    assert!(app.tree_area.y > app.projects_area.y + app.projects_area.height);
    assert!(app.history_area.x > app.projects_area.x + app.projects_area.width);
    assert_eq!(app.preview_area.x, app.history_area.x);
    assert!(app.preview_area.y > app.history_area.y + app.history_area.height);
    // Narrower than the preview's least width, history takes its column.
    rendered(&mut app, 110, 40);
    assert_eq!(app.preview_area, Rect::default());
    assert_eq!(
        app.history_area.height,
        app.projects_area.height + app.tree_area.height + 1
    );
    // Without history, the preview does.
    app.config.history.enabled = false;
    rendered(&mut app, 200, 50);
    assert_eq!(app.history_area, Rect::default());
    assert!(app.preview_area.height > 35);
    // The tree layout, from the configuration.
    let config: Config = toml::from_str(
            "[layout]\ncolumns = [{ panels = ['tree', 'history'] }, { width = 40, panels = ['preview'] }]",
        )
        .unwrap();
    app.config.layout = config.layout;
    app.config.history.enabled = true;
    app.rebuild();
    rendered(&mut app, 200, 50);
    assert_eq!(app.projects_area, Rect::default());
    assert_eq!(app.list_panel(), Panel::Tree);
    assert!(app.history_area.y > app.tree_area.y && app.preview_area.x > app.tree_area.x);
    assert_eq!(app.preview_area.x, 121);
}

#[test]
fn compact_projects_view_shows_the_projects_or_one_projects_agents() {
    let mut app = projects_fixture();
    app.selected = 0;
    app.update_history(vec![activity(&app.panes[0], State::Input, 1)]);
    let text = rendered(&mut app, 40, 24);
    assert!(
        text.contains("Projects") && text.contains("History"),
        "{text}"
    );
    assert!(text.contains("alpha") && text.contains("beta") && !text.contains("Alpha two"));
    assert!(text.contains("Enter g ?"), "{text}");
    assert_eq!(app.tree_area, Rect::default());
    assert!(app.projects_area.height > 0 && app.history_area.height > 0);
    app.branch(true);
    let text = rendered(&mut app, 40, 24);
    assert!(text.contains(" alpha ") && text.contains("Alpha two") && !text.contains("beta"));
    assert!(text.contains("Left g ?"), "{text}");
    assert_eq!(app.projects_area, Rect::default());
    assert!(app.tree_area.height > 0);
    app.branch(false);
    rendered(&mut app, 40, 24);
    assert!(app.projects_area.height > 0 && app.tree_area == Rect::default());
}

#[test]
fn the_footer_names_the_way_to_the_other_list() {
    let mut app = projects_fixture();
    app.selected = 0;
    let footer = |app: &mut App| rendered(app, 200, 50).replace('\u{a0}', " ");
    let text = footer(&mut app);
    assert!(
        text.contains("g projects/history") && text.contains("Enter agents"),
        "{text}"
    );
    assert!(!text.contains("Left/h projects") && !text.contains("Enter open"));
    app.branch(true);
    let text = footer(&mut app);
    assert!(text.contains("Enter open"), "{text}");
    assert!(
        text.contains("g agents/history") && text.contains("Left/h projects"),
        "{text}"
    );
    app.focus = Focus::History;
    assert!(!footer(&mut app).contains("Left/h projects"));
}

#[test]
fn a_layout_that_makes_no_sense_falls_back_and_says_why() {
    let config: Config =
        toml::from_str("view = 'all'\n[layout]\ncolumns = [{ panels = ['agents'] }]").unwrap();
    assert!(config.layout.projects());
    let mut app = App::new(config);
    app.panes = tracked_panes();
    app.rebuild();
    let said = "[layout] lists agents without projects; using the default layout";
    assert!(rendered(&mut app, 200, 50).contains(said));
    assert!(rendered(&mut app, 60, 30).contains("using the default"));
}

#[test]
fn stop_on_an_agent_a_stop_did_not_end_waits_then_force_stops_it() {
    let mut app = App::new(Config {
        view: View::All,
        ..tree()
    });
    app.panes = tracked_panes();
    for pane in &mut app.panes {
        pane.agents[0].pid = std::process::id();
    }
    app.rebuild();
    let first = app
        .rows
        .iter()
        .position(|row| row.kind != Kind::Session && row.members.len() == 1)
        .unwrap();
    app.selected = first;
    let agent = app.panes[app.rows[first].members[0]].agents[0].clone();
    let key = "conversation-stuck".to_owned();
    app.teams
        .live
        .insert((agent.provider.to_string(), agent.pid), key.clone());
    let now = chrono::Utc::now().timestamp_millis();
    // Stopped a moment ago: still stopping, nothing to confirm yet.
    app.teams.stopping.insert(key.clone(), now - 2_000);
    app.stop_mode();
    assert!(matches!(app.mode, Mode::Normal));
    assert!(app.error.starts_with("Still stopping: "), "{}", app.error);
    // Past the wait: confirming force stops that run.
    app.error.clear();
    app.teams
        .stopping
        .insert(key, now - vendetta_kit::stop::FORCE_STOP_AFTER_MS - 1);
    app.stop_mode();
    let Mode::Stop(targets) = &app.mode else {
        panic!("no force stop to confirm: {}", app.error);
    };
    assert_eq!(targets.len(), 1);
    assert!(targets[0].stopping_ms.is_some());
    assert!(rendered(&mut app, 200, 50).contains("Force stop this agent?"));
}

#[test]
fn an_agent_on_an_older_build_says_an_update_is_available_and_hints_restart() {
    let mut app = team_fixture();
    let mut entry = activity(&app.panes[2], State::Idle, 1);
    entry.title = "Old build".into();
    entry.session_id = "s-old".into();
    app.update_history(vec![entry.clone()]);
    app.teams.builds.insert(
        entry.conversation(),
        vendetta_protocol::StaleBuild {
            running: Some("0.130.0".into()),
            installed: Some("0.131.0".into()),
        },
    );
    app.focus = Focus::History;
    app.history_selected = 0;
    let screen = rendered(&mut app, 400, 50);
    let row = screen
        .split("Activity history")
        .nth(1)
        .and_then(|panel| panel.lines().find(|row| row.contains("Old build")))
        .unwrap_or_else(|| panic!("no history row:\n{screen}"));
    assert!(row.contains("Codex 0.130.0 · update available"), "{row}");
    assert_eq!(
        app.selected_update().as_deref(),
        Some("Codex 0.130.0 · update available")
    );
    // The footer's hints keep each key with its label.
    assert!(
        screen
            .replace('\u{a0}', " ")
            .contains("Ctrl+r restart: update available"),
        "{screen}"
    );
    // Without a running version, the update alone.
    app.teams.builds.insert(
        entry.conversation(),
        vendetta_protocol::StaleBuild::default(),
    );
    assert_eq!(
        app.selected_update().as_deref(),
        Some("Codex · update available")
    );
    // Exited, it runs no build.
    app.teams.builds.clear();
    entry.exited = true;
    app.update_history(vec![entry]);
    assert!(!rendered(&mut app, 400, 50).contains("update available"));
}

#[test]
fn restart_confirms_then_forces_a_busy_agent_and_says_why_others_were_refused() {
    let mut app = App::new(Config {
        view: View::All,
        ..tree()
    });
    app.panes = tracked_panes();
    for pane in &mut app.panes {
        pane.agents[0].pid = std::process::id();
    }
    app.rebuild();
    let first = app
        .rows
        .iter()
        .position(|row| row.kind != Kind::Session && row.members.len() == 1)
        .unwrap();
    app.selected = first;
    // Ctrl+r is Restart, a key nothing else had.
    assert_eq!(
        app.config.keys.action(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('r'),
            crossterm::event::KeyModifiers::CONTROL,
        )),
        Some(Action::Restart)
    );
    app.restart_mode();
    let Mode::Restart {
        target,
        force,
        headless,
    } = &app.mode
    else {
        panic!("no restart to confirm: {}", app.error);
    };
    assert!(!force && headless.is_none());
    let target = target.clone();
    assert!(rendered(&mut app, 200, 50).contains("Restart this agent?"));
    // A busy refusal asks again, to force it.
    let busy: vendetta_protocol::rpc::agents::Restarted =
        serde_json::from_value(serde_json::json!({"id": "a", "restarted": false,
            "rejected": true, "reason": "busy: It is in a turn"}))
        .unwrap();
    assert!(matches!(
        keys::restart_outcome(&busy, target.clone(), false, None),
        Restarted::Busy(_, None)
    ));
    app.mode = Mode::Restart {
        target: target.clone(),
        force: true,
        headless: None,
    };
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("Force restart?"), "{screen}");
    assert!(screen.contains("Restart it anyway?"), "{screen}");
    // Forced, busy is only a refusal; others say why, without their code.
    let Restarted::Failed(message) = keys::restart_outcome(&busy, target.clone(), true, None)
    else {
        panic!("a forced restart asked again");
    };
    assert!(
        message.ends_with("was not restarted: It is in a turn"),
        "{message}"
    );
    let gone: vendetta_protocol::rpc::agents::Restarted =
        serde_json::from_value(serde_json::json!({"id": "a", "restarted": false,
            "rejected": true, "reason": "gone: It is no longer running"}))
        .unwrap();
    let Restarted::Failed(message) = keys::restart_outcome(&gone, target.clone(), false, None)
    else {
        panic!("a gone agent was offered force");
    };
    assert!(
        message.ends_with("was not restarted: It is no longer running"),
        "{message}"
    );
    assert!(!message.contains("gone:"));
    let done: vendetta_protocol::rpc::agents::Restarted =
        serde_json::from_value(serde_json::json!({"id": "a", "restarted": true,
            "target": "%1", "conversation_key": "c", "resending": 1,
            "continues": "Its turn may go on."}))
        .unwrap();
    let Restarted::Done(message) = keys::restart_outcome(&done, target, false, None) else {
        panic!("a restart read as refused");
    };
    assert!(message.starts_with("Restarted "), "{message}");
    assert!(message.ends_with(". Its turn may go on."), "{message}");
}

#[test]
fn switch_headless_uses_h_key_confirms_and_forces_when_busy_and_refuses_ineligible() {
    crate::harnesses::tests::defaults();
    crate::launch_options::tests::placed(
        serde_json::json!({"headless": {"host": {"claude": false}}}),
    );
    let mut app = App::new(Config {
        view: View::All,
        ..tree()
    });
    app.panes = tracked_panes();
    for pane in &mut app.panes {
        pane.agents[0].pid = std::process::id();
        pane.agents[0].provider = vendetta_protocol::ProviderId::new("claude").unwrap();
    }
    app.rebuild();
    let first = app
        .rows
        .iter()
        .position(|row| row.kind != Kind::Session && row.members.len() == 1)
        .unwrap();
    app.selected = first;
    // H is SwitchHeadless and shows in help.
    assert_eq!(
        app.config.keys.action(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('H'),
            crossterm::event::KeyModifiers::SHIFT,
        )),
        Some(Action::SwitchHeadless)
    );
    app.switch_headless_mode();
    let Mode::Restart {
        target,
        force,
        headless,
    } = &app.mode
    else {
        panic!("no switch to confirm: {}", app.error);
    };
    assert!(!force && *headless == Some(true));
    let target = target.clone();
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("Go on headless?"), "{screen}");
    assert!(screen.contains("without a terminal"), "{screen}");
    // Busy refusal preserves headless: Some(true) and asks with the force wording.
    let busy: vendetta_protocol::rpc::agents::Restarted =
        serde_json::from_value(serde_json::json!({"id": "a", "restarted": false,
            "rejected": true, "reason": "busy: It is in a turn"}))
        .unwrap();
    assert!(matches!(
        keys::restart_outcome(&busy, target.clone(), false, Some(true)),
        Restarted::Busy(_, Some(true))
    ));
    app.mode = Mode::Restart {
        target: target.clone(),
        force: true,
        headless: Some(true),
    };
    let screen = rendered(&mut app, 200, 50);
    assert!(screen.contains("Go on headless?"), "{screen}");
    assert!(screen.contains("current turn stops"), "{screen}");
    // A harness without headless capability is refused.
    app.mode = Mode::Normal;
    for pane in &mut app.panes {
        pane.agents[0].provider = vendetta_protocol::ProviderId::new("codex").unwrap();
    }
    app.switch_headless_mode();
    assert!(matches!(app.mode, Mode::Normal));
    assert!(app.error.contains("headless"), "{}", app.error);
    // An answered RPC error is a refusal (older worker -> runs_older), never "outcome unknown".
    let older = keys::restart_rpc_refusal(
        "Claude",
        &target,
        &anyhow::anyhow!("unknown field `headless`, expected `id` or `force`"),
    );
    assert!(older.contains("older Vendetta"), "{older}");
    assert!(!older.contains("outcome unknown"), "{older}");
    let sandbox_err = keys::restart_rpc_refusal(
        "Claude",
        &target,
        &anyhow::anyhow!("sandbox_unsupported: Sandboxes cannot run headless"),
    );
    assert_eq!(
        sandbox_err,
        "Claude was not restarted: Sandboxes cannot run headless"
    );
    // A sandbox agent on another linked worker (worker:...:machine:...) is recognized as a sandbox.
    for pane in &mut app.panes {
        pane.agents[0].provider = vendetta_protocol::ProviderId::new("claude").unwrap();
    }
    app.teams.sandboxes.insert(
        std::process::id(),
        crate::sandboxes_ui::SandboxAgent {
            name: "box".into(),
            process_key: "worker:vm:machine:box:proc-1".into(),
            ..Default::default()
        },
    );
    app.switch_headless_mode();
    assert!(matches!(app.mode, Mode::Normal));
    assert!(app.error.contains("Sandbox"), "{}", app.error);
    // A stopping agent is refused immediately.
    app.teams.sandboxes.remove(&std::process::id());
    app.teams
        .live
        .insert(("claude".into(), std::process::id()), "conv-1".into());
    app.teams.stopping.insert("conv-1".into(), 1_000);
    app.switch_headless_mode();
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.error, "It is being stopped.");
}

#[test]
fn stop_targets_the_selection_or_every_tagged_row_without_duplicates() {
    // Live PIDs, so each target pins a real process start.
    let live = [std::process::id(), std::os::unix::process::parent_id()];
    let mut app = App::new(Config {
        view: View::All,
        ..tree()
    });
    app.panes = tracked_panes();
    for (index, pane) in app.panes.iter_mut().enumerate() {
        pane.agents[0].pid = live[index % 2];
    }
    app.rebuild();
    let pids = |app: &App| match &app.mode {
        Mode::Stop(targets) => {
            let mut pids: Vec<u32> = targets.iter().map(|t| t.pid).collect();
            pids.sort_unstable();
            pids
        }
        _ => Vec::new(),
    };
    let first = app
        .rows
        .iter()
        .position(|row| row.kind != Kind::Session && row.members.len() == 1)
        .unwrap();
    app.selected = first;
    app.stop_mode();
    let expected = app.panes[app.rows[first].members[0]].agents[0].pid;
    assert_eq!(pids(&app), [expected]);
    app.mode = Mode::Normal;
    app.tags = app.rows.iter().map(|row| row.key.clone()).collect();
    app.stop_mode();
    let mut all = live.to_vec();
    all.sort_unstable();
    assert_eq!(pids(&app), all);
    app.mode = Mode::Normal;
    app.tags.clear();
    app.panes.iter_mut().for_each(|pane| pane.agents.clear());
    app.rebuild();
    app.stop_mode();
    assert!(matches!(app.mode, Mode::Normal) && !app.error.is_empty());
}

#[test]
fn the_overview_stops_or_closes_only_its_selected_agent() {
    let live = [std::process::id(), std::os::unix::process::parent_id()];
    let mut app = App::new(Config {
        view: View::All,
        ..tree()
    });
    app.panes = tracked_panes();
    for (index, pane) in app.panes.iter_mut().enumerate() {
        pane.agents[0].pid = live[index % 2];
    }
    app.rebuild();
    // Tagged rows are not what the overview acts on.
    app.tags = app.rows.iter().map(|row| row.key.clone()).collect();
    let tagged = app.tags.clone();
    let pane = app.panes[1].clone();
    let entry = crate::pages_ui::Entry::Agent {
        pid: pane.agents[0].pid,
        provider: pane.agents[0].provider.as_str().into(),
        pane: pane.id.clone(),
        exited: false,
    };
    let socket = std::path::Path::new("/nonexistent");
    app.overview_action(Action::Stop, entry.clone(), socket);
    let Mode::Stop(targets) = &app.mode else {
        panic!("no stop confirmation: {}", app.error)
    };
    assert_eq!(
        targets.iter().map(|t| t.pid).collect::<Vec<_>>(),
        [pane.agents[0].pid]
    );
    assert_eq!(app.tags, tagged, "tags are kept");
    app.mode = Mode::Normal;
    app.overview_action(Action::Close, entry.clone(), socket);
    let Mode::Kill { deletion, .. } = &app.mode else {
        panic!("no close confirmation: {}", app.error)
    };
    assert!(Deletion::contains(&deletion.targets, &pane));
    assert!(
        app.panes
            .iter()
            .filter(|other| other.id != pane.id)
            .all(|other| !Deletion::contains(&deletion.targets, other))
    );
    app.mode = Mode::Normal;
    // Rename asks for the agent's own name, starting from its title.
    app.overview_action(Action::Rename, entry, socket);
    let Mode::Name { key, input } = &app.mode else {
        panic!("no rename: {}", app.error)
    };
    let agent = &pane.agents[0];
    assert_eq!(
        *key,
        crate::ui::live_key(agent.provider.as_str(), agent.pid, &agent.session_id)
    );
    assert_eq!(*input, agent.title);
    app.mode = Mode::Normal;
    let gone = crate::pages_ui::Entry::Agent {
        pid: 1,
        provider: "codex".into(),
        pane: "%404".into(),
        exited: false,
    };
    app.overview_action(Action::Stop, gone, socket);
    assert!(matches!(app.mode, Mode::Normal) && !app.error.is_empty());
}

pub(super) fn activity(pane: &Pane, state: State, time: i64) -> vendetta_protocol::history::Entry {
    vendetta_protocol::history::Entry {
        server: pane.server.clone(),
        boot: vendetta_ui_common::process::boot_id().into(),
        managed: pane.managed_project.is_some(),
        pane: pane.id.clone(),
        tmux_session: pane.session.clone(),
        provider: "codex".into(),
        pid: pane.pid,
        process_start: "1".into(),
        session_id: "thread".into(),
        session_profile_id: None,
        state,
        activity: None,
        detail: String::new(),
        updated_ms: time,
        title: "Agent task".into(),
        project: pane.project().to_owned(),
        tab: pane.window_name.clone(),
        cwd: pane.cwd.clone(),
        session_file: String::new(),
        exited: false,
        background: Vec::new(),
        turn: None,
    }
}

/// An exited conversation in `pane`'s project, of another process.
fn gone(pane: &Pane) -> vendetta_protocol::history::Entry {
    let mut entry = archived(pane);
    entry.pid = 999;
    entry.session_id = "gone".into();
    entry.tab = "9: gone".into();
    entry
}

pub(super) fn archived(pane: &Pane) -> vendetta_protocol::history::Entry {
    let mut entry = activity(pane, State::Input, 10);
    entry.server = "/tmp/vendetta-test,100,1000".into();
    entry.tab = format!("{}: {}", pane.window_index, pane.window_name);
    entry.exited = true;
    entry
}

#[test]
fn an_exited_agent_without_a_tab_or_title_is_named_by_its_provider() {
    let app = App::new(tree());
    let mut entry = archived(&panes()[0]);
    entry.server.clear();
    entry.tab.clear();
    entry.title.clear();
    assert_eq!(app.history_label(&entry, false), "project (exited) / Codex");
    assert_eq!(app.history_label(&entry, true), "project Codex (exited)");
}

#[test]
fn a_finished_deletion_says_what_it_did() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.selected = 0;
    app.kill_mode(false);
    let Mode::Kill { deletion, .. } = &app.mode else {
        panic!("missing confirmation: {}", app.error)
    };
    let mut deletion = deletion.clone();
    deletion.entries.clear();
    assert_eq!(deletion_done(&deletion), "Closed 3 terminals");
    // Only topics left to delete are said to wait on the plugin serving them.
    let entry = activity(&app.panes[0], State::Idle, 0);
    deletion.entries.push((entry.clone(), Vec::new()));
    assert_eq!(
        deletion_done(&deletion),
        "Closed 3 terminals and deleted 1 conversation"
    );
    let topic = |thread: &str| -> vendetta_protocol::TopicRef {
        serde_json::from_value(serde_json::json!(
            {"account": "a", "owner": "o", "destination": {"channel": "c", "thread": thread}}
        ))
        .unwrap()
    };
    let place = |platform: &str| vendetta_protocol::deletion::Place {
        platform: platform.into(),
        name: "project / Agent".into(),
    };
    deletion.entries.push((entry, vec![topic("7"), topic("8")]));
    deletion.places = vec![(topic("7"), place("telegram")), (topic("8"), place("app"))];
    deletion.targets.clear();
    assert_eq!(
        deletion_done(&deletion),
        "Deleted 2 conversations; the plugin serving them has yet to delete 1 Telegram topic and 1 app chat"
    );
}

#[test]
fn closing_the_choosers_own_terminal_is_refused_before_confirming() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    // The chooser runs in the project's first pane.
    app.panes[0].pid = std::process::id();
    app.rebuild();
    app.selected = 0;
    app.kill_mode(false);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(
        app.error,
        "That includes the chooser's own terminal; close it from another one."
    );
}

#[test]
fn project_confirmation_rejects_added_members_and_linked_memberships() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.selected = 0;
    app.kill_mode(false);
    let Mode::Kill { deletion, .. } = &app.mode else {
        panic!("missing confirmation")
    };
    assert!(vendetta_protocol_rt::deletion::validate_members(deletion, &app.panes).is_ok());
    let mut added = app.panes[0].clone();
    added.id = "%99".into();
    added.window = "@99".into();
    let mut current = app.panes.clone();
    current.push(added);
    assert!(vendetta_protocol_rt::deletion::validate_members(deletion, &current).is_err());
    let mut linked = app.panes[0].clone();
    linked.session = "$2".into();
    linked.session_name = "unselected".into();
    let mut current = app.panes.clone();
    current.push(linked);
    assert!(vendetta_protocol_rt::deletion::validate_members(deletion, &current).is_err());
    app.mode = Mode::Normal;
    app.panes = current;
    app.rebuild();
    app.selected = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Session && row.label == "project")
        .unwrap();
    app.kill_mode(false);
    assert!(matches!(app.mode, Mode::Normal));
    assert!(app.error.contains("unselected linked project"));
    app.tags = app
        .rows
        .iter()
        .filter(|row| row.kind == Kind::Session)
        .map(|row| row.key.clone())
        .collect();
    app.kill_mode(true);
    let Mode::Kill { deletion, .. } = &app.mode else {
        panic!("missing linked confirmation")
    };
    assert!(vendetta_protocol_rt::deletion::validate_members(deletion, &app.panes).is_ok());
}

#[test]
fn managed_window_does_not_claim_same_index_ordinary_archive() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.server = "/tmp/vendetta-test,200,2000".into();
    let ordinary = panes().remove(0);
    app.history.push(archived(&ordinary));
    let mut managed = ordinary;
    managed.managed_project = Some("project".into());
    managed.session = "$9".into();
    managed.session_name = "vendetta-managed".into();
    managed.window = "@99".into();
    managed.id = "%99".into();
    app.panes.push(managed);
    app.rebuild();
    app.selected = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Window && row.pane.is_some())
        .unwrap();
    app.kill_mode(false);
    let Mode::Kill { deletion, .. } = &app.mode else {
        panic!("missing confirmation")
    };
    assert!(deletion.entries.is_empty());
    assert!(Deletion::contains(&deletion.targets, &app.panes[0]));
}

#[test]
fn native_managed_archive_does_not_hide_or_claim_renumbered_ordinary_window() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.server = "/tmp/vendetta-test,200,2000".into();
    let mut ordinary = panes().remove(0);
    ordinary.window_index = 0;
    let mut archive = archived(&ordinary);
    archive.managed = true;
    archive.tab = "0: Agents".into();
    app.history.push(archive);
    app.panes.push(ordinary);
    for command in ["fish", "sleep"] {
        app.panes[0].command = command.into();
        app.rebuild();
        assert!(app.rows.iter().any(|row| row.archive == Some(0)));
        assert!(app.rows.iter().any(|row| {
            row.kind == Kind::Pane && row.target(&app.panes) == Some(app.panes[0].location())
        }));
        app.selected = app
            .rows
            .iter()
            .position(|row| {
                row.kind == Kind::Window && row.pane == Some(0) && row.archive.is_none()
            })
            .unwrap();
        assert!(app.selected_target().is_some());
        app.kill_mode(false);
        let Mode::Kill { deletion, .. } = &app.mode else {
            panic!("missing ordinary-window confirmation");
        };
        assert!(deletion.entries.is_empty());
        app.mode = Mode::Normal;
    }
}

#[test]
fn project_shell_appearance_preserves_selection_tags_and_expansion() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Sessions,
        ..tree()
    });
    let mut managed = panes().remove(0);
    managed.managed_project = Some("project".into());
    managed.session = "$9".into();
    managed.session_name = "agents-managed".into();
    managed.window = "@99".into();
    managed.id = "%99".into();
    app.panes.push(managed);
    app.rebuild();
    let header = app.rows[0].key.clone();
    app.expanded.insert(header.clone(), true);
    app.expanded
        .insert(format!("{header}\x1f{:?}/@99", app.panes[0].server), true);
    app.tags.insert(header);
    app.rebuild();
    app.selected = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Pane)
        .unwrap();
    let exact = app.selected_target();
    app.panes.push(panes().remove(0));
    app.rebuild();
    assert_eq!(app.selected_target(), exact);
    let header = app
        .rows
        .iter()
        .find(|row| row.kind == Kind::Session)
        .unwrap();
    assert!(app.tags.contains(&header.key));
    assert!(app.is_expanded(&header.key));
    assert!(app.is_expanded(&format!("{}\x1f{:?}/@99", header.key, app.panes[0].server)));
    app.panes.pop();
    app.rebuild();
    assert_eq!(app.selected_target(), exact);
    assert!(app.tags.contains(&app.rows[0].key));
}

#[test]
fn archives_replace_shell_tabs_without_becoming_live_targets() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        confirm_jumps: false,
        relative_jumps: false,
        ..tree()
    });
    app.server = "/tmp/vendetta-test,200,2000".into();
    app.panes = panes();
    let entry = archived(&app.panes[0]);
    app.update_history(vec![entry.clone()]);
    app.selected = app
        .rows
        .iter()
        .position(|row| row.archive.is_some())
        .unwrap();
    assert_eq!(app.rows[app.selected].label, "0: Agent task");
    assert!(app.selected_pane().is_none());
    assert!(app.selected_target().is_none());
    assert_eq!(app.selected_entry().unwrap().agent_key(), entry.agent_key());
    assert!(app.activate_hint(app.selected));
    app.kill_mode(false);
    assert!(
        matches!(&app.mode, Mode::Kill { deletion, .. } if deletion.targets.is_empty()
            && deletion.entries.len() == 1 && deletion.entries[0].0.agent_key() == entry.agent_key())
    );
    app.tags.insert(app.rows[app.selected].key.clone());
    app.kill_mode(true);
    assert!(
        matches!(&app.mode, Mode::Kill { deletion, .. } if deletion.targets.is_empty()
            && deletion.entries.len() == 1 && deletion.entries[0].0.agent_key() == entry.agent_key())
    );
    assert!(!app.rows.iter().any(|row| {
        row.pane.is_some_and(|i| app.panes[i].window_index == 0) && row.kind != Kind::Session
    }));
    let live = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Window && row.archive.is_none())
        .unwrap();
    app.selected = live;
    assert_eq!(
        app.selected_target(),
        Some(TerminalRef::new("test,1".into(), "$1:@1".into()))
    );

    // A real process owns the entire tab, even when a search hides it.
    app.panes[1].command = "sleep".into();
    app.query = entry.title.clone();
    app.rebuild();
    assert!(!app.rows.iter().any(|row| row.archive.is_some()));
    assert_eq!(app.history.len(), 1);
    app.focus = Focus::History;
    assert_eq!(app.selected_entry().unwrap().agent_key(), entry.agent_key());
    assert!(app.selected_target().is_none());
    app.panes[1].dead = true;
    app.rebuild();
    assert!(app.rows.iter().any(|row| row.archive.is_some()));
}

#[test]
fn archive_locations_survive_closed_projects_and_reused_tmux_ids() {
    let mut app = App::new(tree());
    app.server = "/tmp/vendetta-test,200,2000".into();
    let mut entry = archived(&panes()[0]);
    entry.tab = "7: editor".into();
    app.update_history(vec![entry.clone()]);
    assert_eq!(
        app.rows
            .iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>(),
        ["project", "7: Agent task"]
    );
    assert!(app.rows.iter().all(|row| row.target(&app.panes).is_none()));
    app.selected = 1;
    let key = app.rows[app.selected].key.clone();
    let mut unrelated = tracked_panes().remove(0);
    unrelated.session_name = "different-project".into();
    app.panes.push(unrelated);
    app.rebuild();
    assert_eq!(app.rows[app.selected].key, key);
    assert!(app.selected_pane().is_none());
    app.move_project(1);
    assert_eq!(app.rows[app.selected].label, "different-project");

    // Restoring a project's name changes its live IDs, not archive selection.
    app.panes[0].session_name = entry.project.clone();
    app.panes[0].session = "$99".into();
    app.selected = app.rows.iter().position(|row| row.key == key).unwrap();
    app.rebuild();
    assert_eq!(app.rows[app.selected].key, key);
    assert_eq!(
        app.rows[app.selected].parent,
        Some(project_key(&entry.project, &app.panes))
    );
}

#[test]
fn archive_refresh_and_deletion_preserve_other_conversations() {
    let mut app = App::new(tree());
    app.server = "/tmp/vendetta-test,200,2000".into();
    let first = archived(&panes()[0]);
    let mut second = archived(&panes()[2]);
    second.title = "Another task".into();
    second.session_id = "another-thread".into();
    app.update_history(vec![first.clone(), second.clone()]);
    app.selected = app
        .rows
        .iter()
        .position(|row| row.label == "1: Another task")
        .unwrap();
    app.update_history(vec![second.clone(), first.clone()]);
    assert_eq!(
        app.selected_entry().unwrap().agent_key(),
        second.agent_key()
    );
    app.deleted_history.insert(first.agent_key());
    app.rows_stale = true;
    app.settle_rows();
    assert_eq!(
        app.selected_entry().unwrap().agent_key(),
        second.agent_key()
    );
    assert_eq!(app.history.len(), 1);
    app.update_history(vec![first, second.clone()]);
    assert_eq!(app.history.len(), 1);
    assert_eq!(
        app.selected_entry().unwrap().agent_key(),
        second.agent_key()
    );
}

#[test]
fn archive_tree_uses_provider_search_and_namespace_filters_not_history_visibility() {
    let mut app = App::new(tree());
    app.server = "/tmp/vendetta-test,200,2000".into();
    app.config.history.enabled = false;
    app.config.history.events.clear();
    let entry = archived(&panes()[0]);
    let mut foreign = entry.clone();
    foreign.server = "/tmp/other-socket,100,1000".into();
    foreign.title = "Foreign archive".into();
    let mut unlocated = entry.clone();
    unlocated.pid += 10;
    unlocated.tab = "editor".into();
    unlocated.title = "No recorded index".into();
    app.update_history(vec![entry, foreign, unlocated]);
    assert_eq!(
        app.rows.iter().filter(|row| row.archive.is_some()).count(),
        1
    );
    app.agent_filter = View::Provider("omp".into());
    app.rebuild();
    assert!(app.rows.is_empty());
    app.agent_filter = View::Provider("codex".into());
    app.query = "agent task project".into();
    app.rebuild();
    assert_eq!(app.rows[1].label, "0: Agent task");
    app.query = "missing".into();
    app.rebuild();
    assert!(app.rows.is_empty());
}

#[test]
fn hiding_exited_conversations_empties_the_tree_and_history_of_them() {
    let mut app = App::new(Config {
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.server = "/tmp/vendetta-test,200,2000".into();
    app.update_history(vec![archived(&panes()[0])]);
    let archives = |app: &App| app.rows.iter().filter(|row| row.archive.is_some()).count();
    assert_eq!(app.history_rows.len(), 1);
    assert_eq!(archives(&app), 1);
    app.hide_exited = true;
    app.rebuild();
    assert!(app.history_rows.is_empty());
    assert_eq!(archives(&app), 0);
    // Opened from the overview by name, it shows again for this chooser.
    let entry = app.history[0].clone();
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let opened = app.open_overview(
        crate::pages_ui::Entry::Agent {
            pid: entry.pid,
            provider: entry.provider.clone(),
            pane: String::new(),
            exited: true,
        },
        terminals,
    );
    assert!(opened.is_none() && !app.hide_exited);
    assert_eq!(app.history_rows[app.history_selected], 0);
    assert!(app.notice.ends_with("(exited)."), "{}", app.notice);
}

#[test]
fn an_ended_agent_on_a_page_is_restored_or_deleted_from_the_history() {
    let mut app = App::new(Config {
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.server = "/tmp/vendetta-test,200,2000".into();
    let mut other = archived(&panes()[0]);
    other.pid += 10;
    other.session_id = "other-session".into();
    let entry = archived(&panes()[0]);
    app.update_history(vec![other, entry.clone()]);
    app.hide_exited = true;
    app.rebuild();
    let ended = || crate::pages_ui::Entry::Agent {
        pid: entry.pid,
        provider: entry.provider.clone(),
        pane: String::new(),
        exited: true,
    };
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    // Enter selects its history row, where Enter restores it.
    let opened = app.open_overview(ended(), terminals);
    assert!(opened.is_none() && !app.hide_exited && app.focus == Focus::History);
    let selected = app.history_rows[app.history_selected];
    assert_eq!(app.history[selected].pid, entry.pid);
    assert!(app.notice.starts_with("Enter restores"), "{}", app.notice);
    // Its close asks to delete it from the history; nothing else acts.
    let socket = std::path::Path::new("/unused");
    app.overview_action(Action::Stop, ended(), socket);
    assert!(app.error.contains("has ended"), "{}", app.error);
    app.error.clear();
    app.overview_action(Action::Close, ended(), socket);
    assert!(matches!(app.mode, Mode::Kill { .. }), "{}", app.error);
}

#[test]
fn archive_rows_render_muted_with_restore_guidance_in_compact_and_full_views() {
    let mut app = App::new(Config {
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.server = "/tmp/vendetta-test,200,2000".into();
    app.config.history.enabled = false;
    app.update_history(vec![archived(&panes()[0])]);
    app.selected = 1;
    for (width, height) in [(80, 24), (160, 40)] {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = app.tree_area.y + 1;
        let text: String = (app.tree_area.x..app.tree_area.right())
            .map(|x| buffer[(x, row)].symbol())
            .collect();
        let start = text.find("0: Agent task (exited)").unwrap();
        assert_eq!(buffer[(app.tree_area.x + start as u16, row)].fg, MUTED);
        let provider = text.find(&app.icons.badge("codex").0).unwrap();
        assert!(provider < start);
        assert_eq!(buffer[(app.tree_area.x + provider as u16, row)].fg, MUTED);
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(!text.contains("Preview · %"));
    }
}

pub(super) fn rendered(app: &mut App, width: u16, height: u16) -> String {
    crate::test_support::screen(width, height, |frame| app.draw(frame))
}

/// An empty list names a filter only while one is on.
#[test]
fn an_empty_list_says_how_to_start_an_agent() {
    let mut app = App::new(tree());
    app.agent_filter = View::All;
    app.rebuild();
    let screen = rendered(&mut app, 110, 30);
    assert!(screen.contains("No agents yet. "), "{screen}");
    assert!(screen.contains("No agent activity yet."), "{screen}");
    assert!(!screen.contains("clear filters"), "{screen}");
    app.agent_filter = View::Agents;
    app.rebuild();
    let screen = rendered(&mut app, 110, 30);
    assert!(screen.contains("No agents in this view. "), "{screen}");
    app.query = "zebra".into();
    app.rebuild();
    let screen = rendered(&mut app, 110, 30);
    assert!(screen.contains("to clear filters"), "{screen}");
}

#[test]
fn provider_view_cycle_filters_tree_and_history_consistently() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    let base = panes().remove(0);
    // The shipped harnesses, then one the worker does not list, recorded only.
    let providers = ["codex", "omp", "claude", "opencode", "agy", "newcode"];
    for (index, provider) in providers.into_iter().enumerate() {
        let mut pane = base.clone();
        pane.id = format!("%{index}");
        pane.index = index as u32;
        pane.pid = 100 + index as u32;
        let mut entry = activity(&pane, State::Input, 1);
        entry.provider = provider.to_string();
        app.history.push(entry);
        if provider == "newcode" {
            app.panes.push(pane);
            continue;
        }
        pane.agents.push(vendetta_protocol::agent::Agent {
            question_pending: false,
            provider: provider.parse().unwrap(),
            title: format!("{provider} task"),
            pid: pane.pid,
            session_id: provider.to_string(),
            state: State::Input,
            detail: String::new(),
            updated_ms: 1,
            source: "hook".into(),
            cwd: String::new(),
            bridge_stale_ms: None,
            limit_resets_ms: None,
            auth_failed: None,
            background: None,
            running_jobs: 0,
            turn_started_ms: None,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
        });
        app.panes.push(pane);
    }
    let mut terminal = base;
    terminal.id = "%6".into();
    terminal.index = 6;
    app.panes.push(terminal);
    let check = |app: &mut App, view: &str, expected: &[usize], recorded: &[usize]| {
        app.rebuild();
        let visible_panes: Vec<_> = app
            .rows
            .iter()
            .filter(|row| row.kind == Kind::Pane)
            .map(|row| app.panes[row.pane.unwrap()].id.as_str())
            .collect();
        let expected_panes: Vec<_> = expected.iter().map(|i| format!("%{i}")).collect();
        assert_eq!(visible_panes, expected_panes, "{view}");
        let visible_history: Vec<_> = app
            .history_rows
            .iter()
            .map(|index| app.history[*index].pane.as_str())
            .collect();
        let expected_history: Vec<_> = recorded.iter().map(|i| format!("%{i}")).collect();
        assert_eq!(visible_history, expected_history, "{view}");
    };
    // Cycling visits each listed harness in the worker's order.
    let every = [0, 1, 2, 3, 4, 5];
    for (view, expected, recorded) in [
        ("all", &[0, 1, 2, 3, 4, 5, 6][..], &every[..]),
        ("agents", &[0, 1, 2, 3, 4], &every),
        ("codex", &[0], &[0]),
        ("omp", &[1], &[1]),
        ("claude", &[2], &[2]),
        ("opencode", &[3], &[3]),
        ("agy", &[4], &[4]),
    ] {
        let config: Config = toml::from_str(&format!("view = '{view}'")).unwrap();
        assert_eq!(app.agent_filter, config.view);
        check(&mut app, view, expected, recorded);
        app.agent_filter = app.agent_filter.next();
    }
    assert_eq!(app.agent_filter, View::All);
    // One the worker does not list is still configurable.
    app.agent_filter = toml::from_str::<Config>("view = 'newcode'").unwrap().view;
    check(&mut app, "newcode", &[], &[5]);
    assert!(toml::from_str::<Config>("view = 'Not An Id'").is_err());
}

#[test]
fn compact_preserves_names_statuses_history_and_navigation_after_resizing() {
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = tracked_panes();
    app.panes[0].agents[0].title = "Build dashboard".into();
    app.rebuild();
    app.update_history(vec![
        activity(&app.panes[0], State::Input, 1),
        activity(&app.panes[1], State::Approval, 2),
    ]);
    let text = rendered(&mut app, 40, 24);
    assert!(text.contains("Sessions") && text.contains("History"));
    assert!(text.contains("? project:0"));
    assert_eq!(app.tree_area.height + app.history_area.height, 22);
    assert_eq!(app.tree_area.width, 40);
    for auxiliary in [
        "VENDETTA",
        "Projects / tabs / panes",
        "Activity history",
        "/tmp/project",
        "ready for you",
        "move",
        "Preview",
    ] {
        assert!(!text.contains(auxiliary), "{auxiliary}");
    }
    app.activate_hint(1);
    let target = app.selected_target();
    let text = rendered(&mut app, 160, 44);
    assert!(text.contains("VENDETTA") && text.contains("Preview"));
    assert_eq!(app.selected_target(), target);
    app.focus = Focus::History;
    rendered(&mut app, 40, 24);
    app.activate_hint(1);
    assert_eq!(app.selected_pane().unwrap().id, "%1");
    assert_eq!(app.selected_target(), Some(app.panes[1].location()));
    assert_eq!(app.jump_hints().label(1), "0");
    assert_eq!(app.preview_area, Rect::default());
    rendered(&mut app, 160, 44);
    assert_eq!(app.selected_pane().unwrap().id, "%1");
    assert!(app.preview_area.width > 0);
}

#[test]
fn typing_a_search_shows_only_the_keys_that_act_while_typing() {
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.mode = Mode::Search;
    let text = rendered(&mut app, 160, 44).replace('\u{a0}', " ");
    assert!(
        text.contains("Enter keep filter  Esc clear  Down move  Tab project  Ctrl+u clear text"),
        "{text}"
    );
    assert!(!text.contains("new agent") && !text.contains("Down/j"));
    app.mode = Mode::Normal;
    assert!(
        rendered(&mut app, 160, 44)
            .replace('\u{a0}', " ")
            .contains("n new agent")
    );
}

#[test]
fn a_compact_chooser_says_why_the_worker_is_unavailable() {
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.worker_error = Some("The Vendetta worker is not running".into());
    // Wide, the header says it; compact, the bottom line does.
    assert!(rendered(&mut app, 160, 44).contains("The Vendetta worker is not running"));
    let compact = rendered(&mut app, 60, 20);
    assert!(!compact.contains("VENDETTA"), "{compact}");
    assert!(
        compact.contains("The Vendetta worker is not running"),
        "{compact}"
    );
    app.worker_error = None;
    assert!(!rendered(&mut app, 60, 20).contains("worker"));
}

#[test]
fn a_worker_on_a_replaced_build_asks_for_a_restart_wide_and_compact() {
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.worker_outdated = true;
    let wide = rendered(&mut app, 160, 44);
    assert!(
        wide.contains("Restart the worker: it runs the old build"),
        "{wide}"
    );
    let compact = rendered(&mut app, 60, 20);
    assert!(compact.contains("Restart the worker"), "{compact}");
    // Unavailable says so first.
    app.worker_error = Some("The Vendetta worker is not running".into());
    assert!(!rendered(&mut app, 160, 44).contains("Restart the worker"));
    app.worker_error = None;
    app.worker_outdated = false;
    assert!(!rendered(&mut app, 160, 44).contains("Restart the worker"));
}

#[test]
fn compact_visibility_small_heights_queries_errors_and_forced_modes() {
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    for (width, height) in [(20, 6), (32, 12), (80, 40), (160, 12)] {
        let text = rendered(&mut app, width, height);
        assert!(text.contains("Sessions") && text.contains("History"));
        assert!(!text.contains("VENDETTA") && !text.contains("Preview"));
        assert!(app.tree_area.height > 0 && app.history_area.height > 0);
        assert!(!app.preview_visible(width, height));
    }
    app.mode = Mode::Search;
    app.query = "a long search with a visible ending".into();
    assert!(rendered(&mut app, 32, 24).contains("visible ending█"));
    app.mode = Mode::Normal;
    app.query.clear();
    app.error = "That pane has closed.".into();
    assert!(rendered(&mut app, 32, 24).contains("That pane has closed."));
    app.error.clear();
    app.config.history.enabled = false;
    rendered(&mut app, 40, 24);
    assert_eq!(app.tree_area.height, 23);
    assert_eq!(app.history_area, Rect::default());
    app.config.compact.mode = crate::config::CompactMode::Never;
    assert!(rendered(&mut app, 40, 24).contains("VENDETTA"));
    app.config.compact.mode = crate::config::CompactMode::Always;
    assert!(!rendered(&mut app, 160, 44).contains("VENDETTA"));
}

#[test]
fn compact_help_wraps_and_scrolls_to_the_last_shortcut() {
    let mut app = App::new(Config {
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.mode = Mode::Help;
    assert!(rendered(&mut app, 32, 18).contains("Move down"));
    assert!(app.help_max_scroll > 16);
    app.help_scroll = u16::MAX;
    let text = rendered(&mut app, 32, 18);
    assert_eq!(app.help_scroll, app.help_max_scroll);
    assert!(text.contains("Esc returns."));
    app.help_scroll = 0;
    assert!(rendered(&mut app, 32, 18).contains("Move down"));
}

#[test]
fn history_hints_preview_filtering_and_closed_targets() {
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = tracked_panes();
    app.rebuild();
    let entries = vec![
        activity(&app.panes[0], State::Running, 3),
        activity(&app.panes[1], State::Input, 2),
        activity(&app.panes[2], State::Approval, 1),
    ];
    app.update_history(entries.clone());
    app.focus = Focus::History;
    assert!(!app.activate_hint(1));
    assert_eq!(app.selected_pane().unwrap().id, "%1");
    assert_eq!(app.selected_target(), Some(app.panes[1].location()));
    assert_eq!(app.jump_hints().label(1), "0");
    let mut new_entries = entries;
    new_entries[0] = activity(&app.panes[0], State::Idle, 4);
    app.update_history(new_entries.clone());
    assert_eq!(app.history_selected, 1);
    assert_eq!(app.selected_pane().unwrap().id, "%1");
    // Replacing the selected agent's event keeps its row and target.
    new_entries[1] = activity(&app.panes[1], State::Approval, 5);
    new_entries.swap(0, 1);
    app.update_history(new_entries);
    assert_eq!(app.history_selected, 1);
    assert_eq!(app.selected_history().unwrap().updated_ms, 5);
    assert_eq!(app.selected_pane().unwrap().id, "%1");
    app.attention_only = true;
    app.rebuild();
    assert_eq!(app.history_rows.len(), 2);
    app.select_position(0);
    assert_eq!(app.selected_pane().unwrap().id, "%1");
    let selected = app.history_rows[app.history_selected];
    app.history[selected].exited = true;
    assert!(app.selected_pane().is_none());
    assert!(app.selected_target().is_none());
    app.panes.retain(|p| p.id != "%1");
    assert_eq!(app.selected_target(), None);
    app.config.confirm_jumps = false;
    assert!(app.activate_hint(0));
    app.query = "not present".into();
    app.rebuild();
    assert!(app.history_rows.is_empty());
}

#[test]
fn history_order_stays_fixed_until_the_chooser_is_reopened() {
    let mut app = App::new(tree());
    app.panes = panes();
    app.focus = Focus::History;
    let first = activity(&app.panes[0], State::Running, 3);
    let mut second = activity(&app.panes[1], State::Input, 2);
    let third = activity(&app.panes[2], State::Running, 4);
    app.update_history(vec![first.clone(), second.clone()]);
    assert_eq!(app.selected_history().unwrap().pid, first.pid);
    second.state = State::Running;
    second.title = "Updated task".into();
    let incoming = vec![third.clone(), second.clone(), first.clone()];
    app.update_history(incoming.clone());
    assert_eq!(
        app.history.iter().map(|e| e.pid).collect::<Vec<_>>(),
        vec![first.pid, second.pid, third.pid]
    );
    assert_eq!(app.selected_history().unwrap().pid, first.pid);
    assert_eq!(app.history[1].state, State::Running);
    assert_eq!(app.history[1].title, "Updated task");
    // Focus, search, and another turn must not reset the opening's order.
    app.focus = Focus::Tree;
    app.query = "Updated".into();
    app.rebuild_history();
    second.state = State::Input;
    app.update_history(vec![second, third, first]);
    app.query.clear();
    app.rebuild_history();
    assert_eq!(
        app.history.iter().map(|e| e.pid).collect::<Vec<_>>(),
        vec![100, 101, 102]
    );
    let mut reopened = App::new(tree());
    reopened.update_history(incoming);
    assert_eq!(
        reopened.history.iter().map(|e| e.pid).collect::<Vec<_>>(),
        vec![102, 101, 100]
    );
}

#[test]
fn history_targets_the_recorded_session_for_linked_panes() {
    let mut app = App::new(Config {
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = tracked_panes();
    let entry = activity(&app.panes[0], State::Input, 1);
    let mut linked = app.panes[0].clone();
    linked.session = "$9".into();
    app.panes.insert(0, linked);
    app.update_history(vec![entry]);
    app.focus = Focus::History;
    assert_eq!(app.selected_target(), Some(app.panes[1].location()));
    app.panes.retain(|p| p.session != "$1");
    assert!(app.selected_target().is_none());
}

#[test]
fn history_layout_is_optional_and_uses_the_lower_half() {
    use ratatui::{Terminal, backend::TestBackend};
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.update_history(vec![activity(&app.panes[0], State::Input, 1)]);
    let mut terminal = Terminal::new(TestBackend::new(160, 44)).unwrap();
    terminal.draw(|f| app.draw(f)).unwrap();
    assert!(app.history_area.y > app.tree_area.y);
    assert_eq!(app.history_area.x, app.tree_area.x);
    assert!(app.preview_area.x > app.history_area.x);
    assert!(app.tree_area.height.abs_diff(app.history_area.height) <= 1);
    app.config.history.enabled = false;
    terminal.draw(|f| app.draw(f)).unwrap();
    assert_eq!(app.history_area, Rect::default());
    app.config.history.enabled = true;
    app.config.compact.mode = crate::config::CompactMode::Never;
    app.focus = Focus::History;
    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
    terminal.draw(|f| app.draw(f)).unwrap();
    assert!(app.history_area.height > 0);
    assert_eq!(app.tree_area.height, 0);
}

#[test]
fn relative_hint_labels_map_back_to_each_visible_row() {
    for count in [0_usize, 1, 14, 40, 400] {
        for origin in [0, count / 2, count.saturating_sub(1)] {
            let hints = JumpHints {
                offset: 7,
                count,
                origin,
                labels: (0..count).map(|i| hint(i, count)).collect(),
            };
            assert_eq!(hints.row(count), None);
            assert_eq!(hints.label(6), "");
            assert_eq!(hints.label(7 + count), "");
            for index in 0..count {
                let row = hints.row(index).unwrap();
                assert_eq!(hints.label(row), hint(index, count));
            }
        }
    }
}

#[test]
fn relative_hints_restart_after_selection_and_freeze_during_entry() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.height = 6;
    assert!(!app.activate_hint(3));
    assert_eq!(app.selected, 3);
    assert_eq!(app.jump_hints().label(3), "0");
    assert_eq!(app.jump_hints().label(4), "1");
    assert_eq!(app.jump_hints().label(0), "3");
    app.activate_hint(1);
    assert_eq!(app.selected, 4);
    app.activate_hint(1);
    assert_eq!(app.selected, 5);
    app.activate_hint(1);
    assert_eq!(app.selected, 0);

    app.selected = 1;
    app.begin_jump(String::new());
    // A viewport resize must not change the targets of an unfinished hint.
    app.height = 2;
    app.offset = 2;
    assert_eq!(app.jump_hints().label(2), "1");
    assert_eq!(app.jump_hints().row(1), Some(2));
    app.activate_hint(1);
    assert_eq!(app.selected, 2);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.jump_hints().count, 2);
    assert_eq!(app.jump_hints().label(2), "0");
}

#[test]
fn project_navigation_skips_children_wraps_and_respects_filters() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        sort: Sort::Name,
        ..tree()
    });
    app.panes = panes();
    for (i, name) in ["alpha", "beta", "gamma"].into_iter().enumerate() {
        app.panes[i].session = format!("${i}");
        app.panes[i].session_name = name.into();
        app.panes[i].window = format!("@{i}");
    }
    app.rebuild();
    app.height = 2;
    app.selected = 2; // A pane inside alpha.
    app.move_project(1);
    assert_eq!(app.selected, 3);
    assert_eq!(app.rows[app.selected].label, "beta");
    assert!((app.offset..app.offset + app.height).contains(&app.selected));

    app.selected = 5; // A pane inside beta; reverse skips beta's own header.
    app.move_project(-1);
    assert_eq!(app.selected, 0);
    app.move_project(-1);
    assert_eq!(app.rows[app.selected].label, "gamma");
    app.move_project(1);
    assert_eq!(app.selected, 0);

    app.query = "beta".into();
    app.rebuild();
    app.selected = 2;
    app.move_project(1);
    assert_eq!(app.selected, 0);
    assert_eq!(app.rows[app.selected].label, "beta");
    app.move_project(-1);
    assert_eq!(app.selected, 0);

    app.query.clear();
    app.all_branches(false);
    app.selected = 0;
    app.move_project(1);
    assert_eq!(app.rows[app.selected].label, "beta");

    app.query = "no matching project".into();
    app.rebuild();
    app.move_project(1);
    app.move_project(-1);
    assert!(app.rows.is_empty());
    assert_eq!(app.selected, 0);
}

#[test]
fn hints_select_with_confirmation_and_open_only_when_disabled() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        relative_jumps: false,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.height = 2;
    app.offset = 2;
    app.begin_jump("a".into());
    assert!(!app.activate_hint(1));
    assert_eq!(app.selected, 3);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(
        app.rows[app.selected].target(&app.panes),
        Some(app.panes[1].location())
    );

    // A digit outside the viewport cannot select an offscreen row.
    assert!(!app.activate_hint(2));
    assert_eq!(app.selected, 3);

    app.config.confirm_jumps = false;
    assert!(app.activate_hint(0));
    assert_eq!(app.selected_target(), Some(app.panes[0].location()));
    assert_eq!(app.selected, 2);
}

#[test]
fn jump_hints_skip_commands_and_stay_unique_on_tall_terminals() {
    assert_eq!(hint(10, 44), "aa");
    assert_eq!(hint(17, 44), "ah");
    assert_eq!(hint(36, 44), "ia");
    for height in [44, 400, 1000] {
        let labels: Vec<_> = (0..height).map(|i| hint(i, height)).collect();
        assert_eq!(labels.iter().collect::<HashSet<_>>().len(), height);
        for label in &labels[10..] {
            assert!(!"bcdfghjklqrtvx".contains(label.chars().next().unwrap()));
            assert_eq!(label.len(), labels[10].len());
        }
    }
}

#[test]
fn default_view_shows_agent_tabs_and_allows_expanding_panes() {
    let mut app = App::new(tree());
    app.panes = panes();
    app.panes[0].agents.push(vendetta_protocol::agent::Agent {
        question_pending: false,
        provider: "codex".parse().unwrap(),
        title: "Build the dashboard".into(),
        pid: 42,
        session_id: "thread".into(),
        state: State::Input,
        detail: String::new(),
        updated_ms: 0,
        source: "hook".into(),
        cwd: String::new(),
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    });
    app.rebuild();
    assert_eq!(app.rows.len(), 2);
    assert!(app.rows.iter().all(|r| r.kind != Kind::Pane));
    app.move_by(1);
    assert!(app.rows[app.selected].kind == Kind::Window);
    app.branch(true);
    assert_eq!(app.rows.len(), 3);
    assert!(app.rows[2].kind == Kind::Pane);
}

#[test]
fn session_shows_each_status_in_tab_pane_and_process_order() {
    let mut app = App::new(Config {
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = panes();
    for (pane, pid, provider, state) in [
        (0, 30, "omp", State::Input),
        (0, 20, "codex", State::Running),
        (1, 40, "codex", State::Input),
        (2, 50, "omp", State::Input),
    ] {
        app.panes[pane]
            .agents
            .push(vendetta_protocol::agent::Agent {
                question_pending: false,
                provider: provider.parse().unwrap(),
                title: "Task".into(),
                pid,
                session_id: pid.to_string(),
                state,
                detail: String::new(),
                updated_ms: 0,
                source: "hook".into(),
                cwd: String::new(),
                bridge_stale_ms: None,
                limit_resets_ms: None,
                auth_failed: None,
                background: None,
                running_jobs: 0,
                turn_started_ms: None,
                permission_mode: None,
                choice_ms: None,
                compacting_ms: None,
                headless: false,
            });
    }
    app.panes.reverse();
    app.rebuild();
    let line = summary(
        &app.rows[0],
        &app.panes,
        &app.unplaced,
        &app.teams,
        &app.icons,
        &app.large_icons,
    );
    assert_eq!(line.to_string(), "▶ ? ? ? ");
    assert_eq!(line.spans[0].style.fg, Some(GREEN));
    assert!(
        line.spans[1..]
            .iter()
            .all(|span| span.style.fg == Some(YELLOW))
    );
    // Tabs still identify their agents beside the title.
    assert!(
        summary(
            &app.rows[1],
            &app.panes,
            &app.unplaced,
            &app.teams,
            &app.icons,
            &app.large_icons
        )
        .to_string()
        .contains("Codex")
    );
}

#[test]
fn expanded_tree_includes_every_session_window_and_pane() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    assert_eq!(app.rows.len(), 6);
    assert_eq!(
        app.rows[3].target(&app.panes),
        Some(app.panes[1].location())
    );
    app.all_branches(false);
    assert_eq!(app.rows.len(), 1);
    app.branch(true);
    assert_eq!(app.rows.len(), 3);
}
#[test]
fn finished_one_time_schedules_fold_under_a_browsable_group() {
    let mut app = App::new(tree());
    let record =
        |id: &str, cron: Option<&str>, at: Option<&str>, claimed: bool| vendetta_schedule::Record {
            schedule: vendetta_schedule::Schedule {
                id: id.into(),
                cron: cron.map(Into::into),
                at: at.map(Into::into),
                timezone: None,
                enabled: !claimed,
                provider: "claude".into(),
                session_id: None,
                session_file: None,
                reuse: false,
                cwd: "/tmp".into(),
                tmux_session: "master".into(),
                prompt: "prompt".into(),
                master: false,
                guard: None,
                source: None,
                plugin: None,
                headless: None,
                placement: None,
            },
            created_minute: 0,
            last_claimed_minute: None,
            last_claimed_at: claimed.then(|| at.unwrap().into()),
            last_outcome: None,
            recovery_needed: false,
            conversation: None,
            target: None,
        };
    app.schedules = vec![
        record("daily", Some("0 9 * * *"), None, false),
        record("done", None, Some("2020-01-01T00:00:00Z"), true),
        record("later", None, Some("2999-01-01T00:00:00Z"), false),
    ];
    app.rebuild();
    let keys = |app: &App| app.rows.iter().map(|r| r.key.clone()).collect::<Vec<_>>();
    let group = format!("{}{PAST_SCHEDULES}", keys(&app)[0]);
    assert_eq!(
        keys(&app)[1..],
        ["cron:daily", "cron:later", group.as_str()]
    );
    assert_eq!(app.rows[3].label, "Past schedules (1)");
    // A new agent from a schedule, or the group of past ones, starts in
    // the schedule's project and folder.
    for selected in [1, 3] {
        app.selected = selected;
        assert_eq!(
            app.launch_place(),
            Some(("master".to_owned(), "/tmp".to_owned()))
        );
    }

    app.selected = 3;
    app.branch(true);
    assert_eq!(keys(&app)[4], "cron:done");
    assert_eq!(app.rows[4].parent.as_deref(), Some(group.as_str()));
    app.selected = 4;
    app.branch(false);
    assert_eq!(app.selected, 3);
    assert_eq!(app.rows.len(), 4);
    app.branch(true);
    assert_eq!(app.rows.len(), 5);
    app.branch(false);
    assert_eq!(app.rows.len(), 4);

    app.query = "done".into();
    app.rebuild();
    assert_eq!(keys(&app)[1..], [group.as_str(), "cron:done"]);
}
#[test]
fn searching_opens_ancestors_and_keeps_the_matching_pane() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Sessions,
        ..tree()
    });
    app.panes = panes();
    app.query = "%1".into();
    app.rebuild();
    assert_eq!(app.rows.len(), 3);
    assert_eq!(
        app.rows[2].target(&app.panes),
        Some(app.panes[1].location())
    );
}
#[test]
fn a_session_and_pane_id_find_the_pane_in_the_tree_and_its_project_by_name() {
    // The tree searches every row: a session and a pane id leave that pane.
    let mut tree_app = App::new(Config {
        view: View::All,
        ..tree()
    });
    tree_app.panes = panes();
    tree_app.query = "project %2".into();
    tree_app.rebuild();
    let shown: Vec<_> = tree_app
        .rows
        .iter()
        .filter_map(|row| row.target(&tree_app.panes))
        .collect();
    assert!(shown.contains(&tree_app.panes[2].location()), "{shown:?}");
    assert!(!shown.contains(&tree_app.panes[0].location()), "{shown:?}");
    // The projects view searches the projects by name: the session finds its
    // project, a pane id no project; the pane's tab is the last of its agents.
    let mut app = App::new(Config {
        view: View::All,
        ..Config::default()
    });
    app.panes = panes();
    app.rebuild();
    assert!(app.projects_view());
    app.selected = app.project_rows()[0];
    app.begin_search();
    app.query = "project %2".into();
    app.rebuild();
    assert!(
        app.project_rows().is_empty(),
        "a pane id is no project's name"
    );
    app.query = "project".into();
    app.rebuild();
    assert_eq!(labels(&app, app.project_rows()), ["project"]);
    app.selected = app.project_rows()[0];
    app.enter_agents();
    // Its tab holds that pane alone, so the tab is the row that shows it.
    let last = *app.agent_rows().last().unwrap();
    let pane = &app.panes[2];
    assert_eq!(
        app.rows[last]
            .target(&app.panes)
            .map(|target| target.target),
        Some(format!("{}:{}", pane.session, pane.window))
    );
}

#[test]
fn native_agents_are_individually_selectable_with_default_tab_expansion() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Tabs,
        ..tree()
    });
    let mut agents = panes();
    for (index, pane) in agents.iter_mut().enumerate() {
        pane.managed_project = Some("project".into());
        pane.window = "@20".into();
        pane.window_name = "Agents".into();
        pane.window_index = 0;
        pane.index = index as u32;
    }
    app.panes = agents;
    app.rebuild();
    for pane in &app.panes {
        assert!(app.rows.iter().any(|row| {
            row.kind == Kind::Pane && row.target(&app.panes) == Some(pane.location())
        }));
    }
    let session = app
        .rows
        .iter()
        .find(|row| row.kind == Kind::Session)
        .unwrap();
    assert_eq!(
        session.target(&app.panes),
        Some(TerminalRef::new("test,1".into(), "$1".into()))
    );
    app.selected = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Window)
        .unwrap();
    let window = app.rows[app.selected].key.clone();
    assert!(app.is_expanded(&window));
    app.branch(false);
    assert!(!app.is_expanded(&window));
    assert!(
        !app.rows
            .iter()
            .any(|row| row.parent.as_ref() == Some(&window))
    );
    app.branch(true);
    assert!(app.is_expanded(&window));
    assert!(
        app.rows
            .iter()
            .any(|row| row.kind == Kind::Pane && row.parent.as_ref() == Some(&window))
    );
}

#[test]
fn origin_selects_the_most_specific_visible_row_of_its_exact_pane() {
    for (expand, kind) in [
        (Expand::Sessions, Kind::Session),
        (Expand::Tabs, Kind::Window),
        (Expand::Panes, Kind::Pane),
    ] {
        let mut app = App::new(Config {
            view: View::All,
            expand,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        let row = &app.rows[app.origin_row("$1", "%1").unwrap()];
        assert!(row.kind == kind);
        assert!(row.members.contains(&1));
        if kind == Kind::Pane {
            assert_eq!(row.target(&app.panes), Some(app.panes[1].location()));
        }
        assert_eq!(app.origin_row("$2", "%1"), None);
        assert_eq!(app.origin_row("$1", "%9"), None);
    }
}

#[test]
fn originating_project_without_agents_keeps_a_selectable_header() {
    let mut app = App::new(tree());
    assert_ne!(app.config.view, View::All);
    app.panes = panes();
    app.rebuild();
    assert!(app.rows.is_empty());
    app.origin_project = Some("project".into());
    app.rebuild();
    assert_eq!(app.rows.len(), 1);
    assert!(app.rows[0].kind == Kind::Session && app.rows[0].label == "project");
    assert_eq!(app.rows[0].pane, Some(0));
    app.query = "elsewhere".into();
    app.rebuild();
    assert!(app.rows.is_empty());
}

#[test]
fn agents_outside_tmux_join_their_project_and_never_target_a_pane() {
    let mut app = App::new(tree());
    app.panes = tracked_panes();
    let dir = crate::test_support::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir_all(cwd.join(".git")).unwrap();
    let other = dir.path().join("elsewhere");
    std::fs::create_dir(&other).unwrap();
    let agent = |pid, cwd: &std::path::Path, state| vendetta_protocol::agent::Agent {
        provider: "claude".parse().unwrap(),
        title: format!("Plain terminal {pid}"),
        pid,
        session_id: String::new(),
        state,
        question_pending: false,
        detail: "Ready".into(),
        updated_ms: 0,
        source: "hook".into(),
        cwd: cwd.to_string_lossy().into_owned(),
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    };
    app.unplaced = vec![
        agent(901, &cwd, State::Input),
        agent(902, &other, State::Running),
    ];
    app.rebuild();
    let project = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Session && row.label == "project")
        .unwrap();
    // The tmux session of the same name gains the agent beside its panes.
    assert!(app.rows[project].pane.is_some());
    assert_eq!(app.rows[project].agents, vec![0]);
    let child = app
        .rows
        .iter()
        .position(|row| row.hostless() == Some(0))
        .unwrap();
    assert_eq!(
        app.rows[child].parent.as_deref(),
        Some(app.rows[project].key.as_str())
    );
    assert_eq!(app.rows[child].label, "Plain terminal 901");
    assert_eq!(app.rows[child].target(&app.panes), None);
    assert_eq!(app.rows[child].rename_target(&app.panes), None);
    assert!(
        summary(
            &app.rows[child],
            &app.panes,
            &app.unplaced,
            &app.teams,
            &app.icons,
            &LargeIcons::new()
        )
        .to_string()
        .contains(app.icons.state(State::Input))
    );
    // A project with no tmux session gets a header of its own.
    let elsewhere = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Session && row.label == "elsewhere")
        .unwrap();
    assert_eq!(app.rows[elsewhere].pane, None);
    assert_eq!(app.rows[elsewhere].agents, vec![1]);
    app.selected = child;
    assert_eq!(app.selected_hostless().map(|found| found.pid), Some(901));
    assert!(app.selected_pane().is_none());
    let screen = rendered(&mut app, 160, 30);
    assert!(screen.contains("Runs outside tmux"), "{screen}");
    app.query = "elsewhere".into();
    app.rebuild();
    assert!(app.rows.iter().all(|row| row.hostless() != Some(0)));
    assert!(app.rows.iter().any(|row| row.hostless() == Some(1)));
}

/// A sandbox agent as the worker lists it: pid 0, no host pane, and its
/// wrapped keys, with `sandbox`.
fn sandbox_value(inner_pid: u32, state: &str, sandbox_state: &str) -> serde_json::Value {
    let inner = vendetta_protocol::process_key("boot", "claude", inner_pid, "1");
    serde_json::json!({
        "id": format!("a{inner_pid}"), "provider": "claude",
        "title": format!("Sandbox task {inner_pid}"), "pid": 0, "session_id": "s",
        "state": state, "question_pending": false, "detail": "", "updated_ms": 1,
        "source": "hook", "cwd": "/home/me/.local/state/vendetta/sandboxes/project/repo",
        "project": "project", "pane": "", "window": "", "tmux_session_id": "",
        "sessions": [],
        "process_key": vendetta_protocol::sandbox_key("project", &inner).unwrap(),
        "conversation_key": vendetta_protocol::sandbox_key(
            "project",
            &format!("{inner}-conversation"),
        ),
        "sandbox": {"name": "project", "state": sandbox_state, "pid": inner_pid,
                    "pane": "%3", "window": "@1", "session": "$0", "host_pane": "%41"},
    })
}

/// `value`, a sandbox entry, as another person's worker lists it to this
/// one: its keys wrapped with their name, and `shared`.
fn received_value(mut value: serde_json::Value, state: &str) -> serde_json::Value {
    let wrap = |key: &serde_json::Value| {
        vendetta_protocol::peer_key("georgi", key.as_str().unwrap()).unwrap()
    };
    let session = format!("s{}", value["sandbox"]["pid"]);
    let inner: serde_json::Value = vendetta_protocol::sandbox_key(
        "project",
        &vendetta_protocol::serialized_key("conversation", &["claude", &session]),
    )
    .into();
    value["process_key"] = wrap(&value["process_key"]).into();
    value["conversation_key"] = wrap(&inner).into();
    value["shared"] = serde_json::json!({"by": "Georgi", "person": "georgi",
            "key": inner, "state": state});
    // As the worker lists it: no path of the sharer's.
    value.as_object_mut().unwrap().remove("cwd");
    value
}

#[test]
fn shared_agents_list_apart_and_refuse_what_their_sharer_keeps() {
    let mut app = App::new(tree());
    let mut panes = tracked_panes();
    // This person's own sandbox project of the same name, shared with Ana.
    let mut own = sandbox_value(170, "running", "running");
    own["shares"] = serde_json::json!([{"id": "s-1", "person": "ana", "name": "Ana"}]);
    let mut listed = vec![
        own,
        received_value(sandbox_value(171, "running", "running"), "linked"),
    ];
    let mut sandboxes = crate::sandboxes_ui::assign(&mut listed);
    let mut ended = sandbox_value(160, "idle", "running");
    ended["id"] = "history-1".into();
    ended["exited"] = true.into();
    ended["tab"] = "0: Agents".into();
    for field in ["boot", "server", "tmux_session", "process_start"] {
        ended[field] = "".into();
    }
    let mut recorded = vec![received_value(ended, "linked")];
    sandboxes.extend(crate::sandboxes_ui::assign(&mut recorded));
    app.unplaced = place_agents(&mut panes, &listed);
    app.panes = panes;
    app.teams = Teams::listed(&listed, &recorded);
    app.teams.sandboxes = sandboxes;
    let mut entry: vendetta_protocol::history::Entry =
        serde_json::from_value(recorded[0].clone()).unwrap();
    entry.exited = true;
    app.update_history(vec![entry]);
    app.rebuild();

    let row_of = |app: &App, label: &str| {
        app.rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == label)
            .unwrap()
    };
    // The received agent is under its own project row, never this person's.
    let own_project = row_of(&app, "project");
    let received = row_of(&app, "project · Georgi");
    assert_eq!(app.rows[own_project].agents, vec![0]);
    assert_eq!(app.rows[received].agents, vec![1]);
    let badge = |app: &App, row: usize| {
        summary(
            &app.rows[row],
            &app.panes,
            &app.unplaced,
            &app.teams,
            &app.icons,
            &LargeIcons::new(),
        )
        .to_string()
    };
    let (received_glyph, given_glyph) = (app.icons.get(Icon::Received), app.icons.get(Icon::Given));
    let agent_row = |app: &App, index: usize| {
        app.rows
            .iter()
            .position(|row| row.hostless() == Some(index))
            .unwrap()
    };
    let mine = badge(&app, agent_row(&app, 0));
    assert!(mine.contains(&format!("{given_glyph}1")), "{mine}");
    assert!(!mine.contains(received_glyph), "{mine}");
    let theirs = badge(&app, agent_row(&app, 1));
    assert!(theirs.contains(received_glyph), "{theirs}");
    let screen = rendered(&mut app, 160, 30);
    assert!(screen.contains("project · Georgi"), "{screen}");

    // A page's or the Chats view's New agent finds theirs by its title, agents or none.
    app.teams.received = serde_json::from_value(serde_json::json!([
        {"id": "s-1", "project": "project", "by": "Georgi", "person": "georgi", "state": "unreachable"}
    ]))
    .unwrap();
    let theirs = app.teams.shared_project("project · Georgi").unwrap();
    assert_eq!(
        (theirs.person.as_str(), theirs.gone),
        ("georgi", Some(crate::launch_ui::ShareGone::Unreachable))
    );
    assert!(app.teams.shared_project("project").is_none());
    keys::new_agent_in(&mut app, &None, "project · Georgi".into(), None).unwrap();
    let dialog = app.launch_dialog.take().unwrap();
    assert_eq!(dialog.sharer(), Some(("georgi", "project")));
    // One no longer listed starts nothing anywhere else.
    app.teams.shares_read = false;
    keys::new_agent_in(&mut app, &None, "gone · Georgi".into(), None).unwrap();
    assert!(app.launch_dialog.is_none());
    assert!(app.error.contains("is still being read"), "{}", app.error);
    app.teams.shares_read = true;
    keys::new_agent_in(&mut app, &None, "gone · Georgi".into(), None).unwrap();
    assert!(app.launch_dialog.is_none());
    assert_eq!(app.error, "gone · Georgi is no longer listed.");
    app.error.clear();

    // The preview names the sharer.
    app.selected = agent_row(&app, 1);
    let screen = rendered(&mut app, 160, 30);
    assert!(screen.contains("shared by Georgi"), "{screen}");
    assert!(
        process_label(app.unplaced[1].pid, listed[1]["process_key"].as_str())
            .contains("georgi's sandbox project")
    );

    // What the sharer keeps says why.
    for action in [
        Action::Close,
        Action::Stop,
        Action::Rename,
        Action::Keep,
        Action::Absorb,
        Action::TeamChoice,
        Action::Schedule,
        Action::Confirm,
    ] {
        let refusal = app.share_refusal(action);
        assert!(
            refusal
                .as_deref()
                .is_some_and(|text| text.contains("Georgi")),
            "{action:?}: {refusal:?}"
        );
    }
    // Everyone a project is shared with may start agents in it, and mute.
    assert_eq!(app.share_refusal(Action::NewAgent), None);
    assert_eq!(app.share_refusal(Action::Mute), None);
    assert!(
        app.share_refusal(Action::Confirm)
            .unwrap()
            .contains("run on their host")
    );
    // Enter says so rather than open a chat this host does not hold.
    assert!(!app.enter_opens_chat());
    // This person's own agent is unaffected.
    app.selected = agent_row(&app, 0);
    assert_eq!(app.share_refusal(Action::Close), None);
    // Tagged received agents count for the tagged actions.
    app.tags.insert(app.rows[agent_row(&app, 1)].key.clone());
    assert!(app.share_refusal(Action::Stop).is_some());
    app.tags.clear();
    app.selected = received;
    assert!(
        app.share_refusal(Action::Confirm)
            .unwrap()
            .contains("no session here")
    );

    // An ended conversation resumes, unless the sharer cannot be reached.
    app.focus = Focus::History;
    app.history_selected = 0;
    assert_eq!(app.share_refusal(Action::Confirm), None);
    assert!(app.share_refusal(Action::Close).is_some());
    for sandbox in app.teams.sandboxes.values_mut() {
        if let Some(shared) = sandbox.shared.as_mut() {
            shared.state = vendetta_protocol::SharedState::Unreachable;
        }
    }
    assert!(
        app.share_refusal(Action::Confirm)
            .unwrap()
            .contains("not reachable")
    );

    // A New agent open in their project follows whether they answer.
    let dialog = crate::launch_ui::Dialog::new(String::new(), String::new(), vec![]).in_shared({
        let agent = app
            .teams
            .sandboxes
            .values()
            .find(|agent| agent.shared.is_some())
            .unwrap();
        let shared = agent.shared.as_ref().unwrap();
        crate::launch_ui::SharedProject {
            person: shared.person.clone(),
            project: agent.sharer_project.clone(),
            by: shared.by.clone(),
            gone: None,
        }
    });
    app.launch_dialog = Some(dialog);
    app.relist_launch();
    let screen = rendered(&mut app, 120, 40);
    assert!(screen.contains("Vendetta is unreachable"), "{screen}");
    for sandbox in app.teams.sandboxes.values_mut() {
        if let Some(shared) = sandbox.shared.as_mut() {
            shared.state = vendetta_protocol::SharedState::Linked;
        }
    }
    app.relist_launch();
    let screen = rendered(&mut app, 120, 40);
    assert!(!screen.contains("Vendetta is unreachable"), "{screen}");
    // Its share ends with it open: nothing starts there.
    let shared = std::mem::take(&mut app.teams.sandboxes);
    app.teams.received.clear();
    app.relist_launch();
    assert!(!rendered(&mut app, 120, 40).contains("Vendetta is unreachable"));
    app.teams.shares_read = true;
    app.relist_launch();
    assert!(rendered(&mut app, 120, 40).contains("is no longer shared with you"));
    app.teams.sandboxes = shared;
    app.launch_dialog = None;

    // A share refusal from the worker shows its sentence.
    app.error = "worker error: share_none: nobody called x".into();
    let screen = rendered(&mut app, 160, 30);
    assert!(
        screen.contains("This is not shared with you, or no longer."),
        "{screen}"
    );
}

#[test]
fn sandbox_agents_join_their_project_apart_from_every_host_pane() {
    let mut app = App::new(tree());
    let mut panes = tracked_panes();
    let host_agents: Vec<usize> = panes.iter().map(|pane| pane.agents.len()).collect();
    // Both sandbox agents have pid 0 and no pane; a host pane with an empty
    // ID or PID 0 must not take them.
    panes[0].id.clear();
    let mut listed = vec![
        sandbox_value(170, "running", "running"),
        sandbox_value(171, "idle", "stopped"),
    ];
    let mut sandboxes = crate::sandboxes_ui::assign(&mut listed);
    let mut recorded = vec![serde_json::json!({
        "id": "history-1", "boot": "", "server": "", "pane": "", "tmux_session": "",
        "provider": "claude", "pid": 0, "process_start": "", "session_id": "old",
        // A stopped sandbox's entries, from the host's copy, have no detail.
        "state": "idle", "updated_ms": 1, "title": "Ended in sandbox",
        "project": "project", "tab": "0: Agents", "exited": true,
        "process_key": vendetta_protocol::sandbox_key(
            "project",
            &vendetta_protocol::process_key("boot", "claude", 160, "1"),
        ),
        "sandbox": {"name": "project", "state": "running", "pid": 160},
    })];
    sandboxes.extend(crate::sandboxes_ui::assign(&mut recorded));
    app.unplaced = place_agents(&mut panes, &listed);
    assert_eq!(
        panes
            .iter()
            .map(|pane| pane.agents.len())
            .collect::<Vec<_>>(),
        host_agents
    );
    app.panes = panes;
    app.teams = Teams::listed(&listed, &recorded);
    app.teams.sandboxes = sandboxes;
    let mut entry: vendetta_protocol::history::Entry =
        serde_json::from_value(recorded[0].clone()).unwrap();
    entry.exited = true;
    app.update_history(vec![entry]);
    app.rebuild();

    let project = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Session && row.label == "project")
        .unwrap();
    assert_eq!(app.rows[project].agents, vec![0, 1]);
    let rows: Vec<usize> = (0..2)
        .map(|index| {
            app.rows
                .iter()
                .position(|row| row.hostless() == Some(index))
                .unwrap()
        })
        .collect();
    assert_ne!(app.rows[rows[0]].key, app.rows[rows[1]].key);
    for (index, &row) in rows.iter().enumerate() {
        assert_eq!(
            app.rows[row].parent.as_deref(),
            Some(app.rows[project].key.as_str())
        );
        assert_eq!(app.rows[row].target(&app.panes), None);
        app.selected = row;
        assert_eq!(
            app.selected_sandbox().map(|sandbox| &sandbox.process_key),
            listed[index]["process_key"]
                .as_str()
                .map(str::to_owned)
                .as_ref()
        );
        // Each names its own conversation, not another sandbox agent's.
        assert_eq!(
            app.name_subject().map(|(key, _)| key),
            listed[index]["conversation_key"]
                .as_str()
                .map(str::to_owned)
        );
    }
    // The running one shows its state, the stopped one that it is stopped,
    // both with the sandbox badge, as does their project.
    let badge = |row: usize| {
        summary(
            &app.rows[row],
            &app.panes,
            &app.unplaced,
            &app.teams,
            &app.icons,
            &LargeIcons::new(),
        )
    };
    let sandbox = app.icons.get(Icon::Sandbox);
    let running = badge(rows[0]).to_string();
    assert!(running.contains(sandbox), "{running}");
    assert!(
        running.contains(app.icons.state(State::Running)),
        "{running}"
    );
    let stopped = badge(rows[1]);
    assert!(stopped.to_string().contains(app.icons.get(Icon::Stopped)));
    assert!(!stopped.to_string().contains(app.icons.state(State::Idle)));
    assert!(
        stopped
            .spans
            .iter()
            .any(|span| span.content.contains(app.icons.get(Icon::Stopped))
                && span.style.fg == Some(MUTED))
    );
    assert!(badge(project).to_string().contains(sandbox));
    assert!(app.row_has_sandbox(&app.rows[project]));

    // The ended conversation is in the history, never at a host tab.
    assert!(app.rows.iter().all(|row| row.archive.is_none()));
    assert!(archive_location(&app.history[0], &app.panes, &app.server).is_none());
    assert_eq!(
        app.conversation(&app.history[0]),
        app.teams.sandboxes[&app.history[0].pid].conversation_key
    );

    // Gone from the listing, its entry is exited before the sandbox's history says so.
    let exited: Vec<bool> = sandbox_entries_exited(&recorded, &listed)
        .map(|(_, exited)| exited)
        .collect();
    assert_eq!(exited, [true]);
    let mut still = recorded.clone();
    still[0]["exited"] = false.into();
    still[0]["process_key"] = listed[0]["process_key"].clone();
    let exited: Vec<bool> = sandbox_entries_exited(&still, &listed)
        .map(|(_, e)| e)
        .collect();
    assert_eq!(exited, [false]);
    still[0]["sandbox"] = serde_json::Value::Null;
    still[0]["process_key"] = "vendetta:process:v1/elsewhere".into();
    let exited: Vec<bool> = sandbox_entries_exited(&still, &listed)
        .map(|(_, e)| e)
        .collect();
    assert_eq!(
        exited,
        [false],
        "a host entry is the worker's to call exited"
    );

    // A live sandbox agent's history entry names its sandbox as its server,
    // and is still the live agent, never an exited one.
    let mut live = app.history[0].clone();
    live.exited = false;
    live.pid = app.unplaced[0].pid;
    live.server = "vendetta-sandbox:project".into();
    let label = app.history_label(&live, false);
    assert!(
        !label.contains("(exited)") && label.contains("Sandbox task 170"),
        "{label}"
    );

    // The preview names the sandbox; typing in it is not offered.
    app.selected = rows[0];
    let screen = rendered(&mut app, 160, 30);
    assert!(screen.contains("sandbox project"), "{screen}");
    assert!(!screen.contains("Runs outside tmux"), "{screen}");
    assert!(sandbox_typing(&app.config.keys).contains("not in sandboxes yet"));
    assert_eq!(
        process_label(app.unplaced[0].pid, listed[0]["process_key"].as_str()),
        "in sandbox project"
    );
    assert_eq!(process_label(4242, None), "PID 4242");

    // A refusal shows its sentence, not its code.
    app.error = "sandbox_stopped: The sandbox project is stopped.".into();
    let screen = rendered(&mut app, 160, 30);
    assert!(
        screen.contains("The sandbox project is stopped."),
        "{screen}"
    );
    assert!(!screen.contains("sandbox_stopped"), "{screen}");

    // A new session never starts in a sandbox conversation's folder.
    app.history[0].cwd = "/srv/project".into();
    app.focus = Focus::History;
    app.history_selected = app
        .history_rows
        .iter()
        .position(|&index| index == 0)
        .unwrap();
    assert_eq!(
        app.selected_entry().map(|entry| entry.pid),
        Some(app.history[0].pid)
    );
    assert_eq!(app.session_cwd(), None);

    // Deleting it goes only as the worker's plan, which deletes it in the sandbox.
    let deletion = vendetta_protocol_rt::deletion::new(
        &app.server,
        Vec::new(),
        &app.panes,
        vec![(app.history[0].clone(), Vec::new())],
    );
    let refused = deletion_request(&deletion, None).unwrap_err().to_string();
    assert!(refused.contains("inside its sandbox"), "{refused}");
    // The worker's plan, as it answers plan_history_deletion for a sandbox's.
    let planned = serde_json::json!({
        "plan": {"sandbox": "project", "inner": {"entries": [], "opaque": 1},
                 "host": serde_json::to_value(&deletion).unwrap()},
        "topics": [], "conversation_key": "k",
    });
    let (shown, plan) = sandbox_deletion(
        &serde_json::from_value(planned.clone()).unwrap(),
        &app.history[0],
    )
    .unwrap();
    assert_eq!(shown.entries[0].0.pid, app.history[0].pid);
    assert_eq!(
        plan, planned["plan"],
        "the plan goes back exactly as planned"
    );
    let here = serde_json::json!({"plan": serde_json::to_value(&deletion).unwrap()});
    assert!(sandbox_deletion(&serde_json::from_value(here).unwrap(), &app.history[0]).is_err());
    let (method, arguments) = deletion_request(&shown, Some(&plan)).unwrap();
    assert_eq!((method, &arguments["plan"]), ("delete_history", &plan));
}

#[test]
fn a_sandbox_conversation_resumes_into_its_attach_pane_never_the_receipts_place() {
    let receipt = resumed(serde_json::json!({
        "sandbox": {"name": "project", "state": "running"},
        "process_key": "vendetta:machine:v1/7:project/5:inner",
        "server_key": "inside,9", "target": "$9:@9.%9", "pane": "%9",
    }));
    let mut asked = None;
    let opened = restored(&receipt, |key| {
        asked = Some(key.to_owned());
        Ok(TerminalRef::new("host,1".into(), "$1:@2.%3".into()))
    })
    .unwrap();
    assert_eq!(
        asked.as_deref(),
        Some("vendetta:machine:v1/7:project/5:inner")
    );
    assert_eq!(
        opened,
        crate::launch_ui::LaunchedTarget::Pane(TerminalRef::new(
            "host,1".into(),
            "$1:@2.%3".into(),
        ))
    );
    let host = restored(
        &resumed(serde_json::json!({"server_key": "host,1", "target": "$1:@1.%1"})),
        |_| panic!("a host conversation never opens through a sandbox"),
    )
    .unwrap();
    assert_eq!(
        host,
        crate::launch_ui::LaunchedTarget::Pane(TerminalRef::new(
            "host,1".into(),
            "$1:@1.%1".into(),
        ))
    );

    // Resumed but not listed yet: the host attach pane its receipt names.
    let unlisted = resumed(serde_json::json!({
        "sandbox": {"name": "project", "target": "$9:@9.%9"},
        "process_key": null, "server_key": "host,1", "target": "$1:@2.%41",
    }));
    let opened = restored(&unlisted, |_| panic!("no key to focus")).unwrap();
    assert_eq!(
        opened,
        crate::launch_ui::LaunchedTarget::Pane(TerminalRef::new(
            "host,1".into(),
            "$1:@2.%41".into(),
        ))
    );
    let detached = resumed(serde_json::json!({
        "sandbox": {"name": "project"}, "process_key": null,
        "server_key": "", "target": "",
    }));
    assert!(restored(&detached, |_| panic!("no key to focus")).is_err());

    // A headless conversation resumes without a target and is revealed by process_key.
    let headless = resumed(serde_json::json!({
        "server_key": "", "target": "", "process_key": "boot:claude:77:1",
    }));
    assert_eq!(
        restored(&headless, |_| panic!("headless never opens a sandbox")).unwrap(),
        crate::launch_ui::LaunchedTarget::Process("boot:claude:77:1".into())
    );
}

fn resumed(receipt: serde_json::Value) -> vendetta_protocol::rpc::launch::Resumed {
    serde_json::from_value(receipt).unwrap()
}

#[test]
fn a_new_session_never_starts_in_a_sandboxes_folder() {
    let mut app = App::new(tree());
    let mut panes = tracked_panes();
    let state = vendetta_protocol_rt::state_directory();
    panes[0].cwd = state
        .join("sandboxes/project/project")
        .to_string_lossy()
        .into_owned();
    app.panes = panes;
    app.rebuild();
    app.selected = app.rows.iter().position(|row| row.pane == Some(0)).unwrap();
    assert!(
        app.selected_pane()
            .is_some_and(|pane| pane.cwd.contains("/sandboxes/"))
    );
    assert_eq!(app.session_cwd(), None);
    app.panes[0].cwd = "/srv/project".into();
    assert_eq!(app.session_cwd().as_deref(), Some("/srv/project"));
}

#[test]
fn single_native_agent_is_targeted_by_its_collapsed_tab() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Tabs,
        ..tree()
    });
    let mut agent = panes().remove(0);
    agent.managed_project = Some("project".into());
    agent.window = "@20".into();
    agent.window_name = "Agents".into();
    agent.window_index = 0;
    app.panes = vec![agent];
    app.rebuild();
    assert!(!app.rows.iter().any(|row| row.kind == Kind::Pane));
    let window = app
        .rows
        .iter()
        .find(|row| row.kind == Kind::Window)
        .unwrap();
    assert!(!app.is_expanded(&window.key));
    assert_eq!(window.target(&app.panes), Some(app.panes[0].location()));
    let mut second = app.panes[0].clone();
    second.id = "%21".into();
    second.index = 1;
    app.panes.push(second);
    app.rebuild();
    assert_eq!(
        app.rows.iter().filter(|row| row.kind == Kind::Pane).count(),
        2
    );
    app.panes.pop();
    app.rebuild();
    assert!(!app.rows.iter().any(|row| row.kind == Kind::Pane));
}

#[test]
fn managed_projects_group_with_manual_panes_without_broad_targets() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    let mut managed = app.panes[0].clone();
    managed.session_name = "project".into();
    managed.managed_project = Some("project".into());
    managed.window = "@20".into();
    managed.id = "%20".into();
    app.panes.push(managed.clone());
    managed.managed_project = Some("other".into());
    managed.session = "$9".into();
    managed.session_name = "other".into();
    managed.window = "@21".into();
    managed.id = "%21".into();
    app.panes.push(managed);
    app.rebuild();
    let projects: Vec<_> = app
        .rows
        .iter()
        .filter(|row| row.kind == Kind::Session)
        .collect();
    assert_eq!(
        projects
            .iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>(),
        vec!["other", "project"]
    );
    let project = projects.iter().find(|row| row.label == "project").unwrap();
    assert_eq!(
        project.members.iter().copied().collect::<HashSet<_>>(),
        HashSet::from([0, 1, 2, 3])
    );
    assert_eq!(
        project.target(&app.panes),
        Some(TerminalRef::new("test,1".into(), "$1".into()))
    );
    assert_eq!(
        project.rename_target(&app.panes),
        project.target(&app.panes)
    );
    assert_eq!(
        projects[0].target(&app.panes),
        Some(TerminalRef::new("test,1".into(), "$9".into()))
    );
    assert!(app.rows.iter().any(
        |row| row.kind == Kind::Pane && row.target(&app.panes) == Some(app.panes[3].location())
    ));
    app.selected = app
        .rows
        .iter()
        .position(|row| row.kind == Kind::Session && row.label == "project")
        .unwrap();
    app.kill_mode(false);
    let Mode::Kill { deletion, .. } = &app.mode else {
        panic!("missing confirmation")
    };
    assert!(deletion.targets.iter().all(|(kind, _)| *kind == Kind::Pane));
    assert!(Deletion::contains(&deletion.targets, &app.panes[3]));
    assert!(!Deletion::contains(&deletion.targets, &app.panes[4]));
}

#[test]
fn selection_survives_refresh_and_linked_windows_are_unique() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    app.selected = 3;
    let selected = app.rows[3].key.clone();
    app.panes.reverse();
    app.rebuild();
    assert_eq!(app.rows[app.selected].key, selected);
    let mut linked = app.panes[0].clone();
    linked.session = "$2".into();
    linked.session_name = "linked".into();
    app.panes.push(linked);
    app.rebuild();
    let keys: HashSet<_> = app.rows.iter().map(|r| &r.key).collect();
    assert_eq!(keys.len(), app.rows.len());
}
#[test]
fn render_handles_small_and_wide_terminals() {
    let mut app = App::new(Config {
        view: View::All,
        expand: Expand::Panes,
        ..tree()
    });
    app.panes = panes();
    app.rebuild();
    for (w, h) in [(20, 5), (80, 24), (160, 40)] {
        let text = crate::test_support::rows(w, h, |f| app.draw(f)).concat();
        assert_eq!(text.contains("Preview"), w >= 120);
    }
}

#[test]
fn search_ignores_case_and_diacritics_as_the_apps_do() {
    use crate::ui::Folded;
    assert!("Café Déjà Vu".folded().contains(&"cafe DEJA".folded()));
    assert!(!"Cafe".folded().contains(&"tea".folded()));
}

#[test]
fn the_header_counts_each_harness_present_in_the_workers_order() {
    let mut app = App::new(Config {
        view: View::All,
        icons: crate::config::Icons::Text,
        ..tree()
    });
    app.panes = tracked_panes();
    for agent in app.panes.iter_mut().flat_map(|pane| pane.agents.iter_mut()) {
        agent.provider = "claude".parse().unwrap();
    }
    app.panes[0].agents[0].provider = "omp".parse().unwrap();
    app.rebuild();
    let screen = rendered(&mut app, 160, 30);
    let header = screen.lines().next().unwrap();
    let count = app
        .panes
        .iter()
        .map(|pane| pane.agents.len())
        .sum::<usize>()
        - 1;
    assert!(
        header.contains(&format!("pi 1  Claude {count}")),
        "{header}"
    );
    assert!(!header.contains("Codex"), "{header}");
}

#[test]
fn an_unlisted_provider_shows_its_id_and_the_generic_icon() {
    let icons = IconSet::detect(vendetta_ui_common::icons::Icons::Nerd);
    assert_eq!(
        icons.badge("newcode"),
        (icons.get(Icon::Agent).to_owned(), Color::Rgb(127, 132, 156))
    );
    assert_eq!(crate::harnesses::name("newcode"), "newcode");
    assert_eq!(crate::harnesses::name(""), "Agent");
    // A listed one shows its declared glyph, fallback, and colour.
    assert_eq!(
        icons.badge("claude"),
        ("\u{ec82}".to_owned(), Color::Rgb(0xfa, 0xb3, 0x87))
    );
    let text = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    assert_eq!(text.badge("omp").0, "pi");
    assert_eq!(crate::harnesses::name("omp"), "OMP");
}

/// One repository in two checkouts, its panes in sessions of other names,
/// beside a session in no repository.
fn records_fixture() -> App {
    let mut app = App::new(Config {
        view: View::All,
        sort: Sort::Name,
        icons: vendetta_ui_common::icons::Icons::Text,
        ..tree()
    });
    let mut panes = tracked_panes();
    for pane in &mut panes {
        pane.session_name = "alpha".into();
        pane.cwd = "/r/main/src".into();
    }
    let mut feature = panes[0].clone();
    feature.session = "$2".into();
    feature.session_name = "feature".into();
    feature.window = "@7".into();
    feature.id = "%7".into();
    feature.pid = 400;
    feature.cwd = "/r/wt/feature".into();
    feature.agents[0].pid = 400;
    feature.agents[0].title = "Feature work".into();
    let mut dot = feature.clone();
    dot.session = "$3".into();
    dot.session_name = "dot".into();
    dot.window = "@8".into();
    dot.id = "%8".into();
    dot.pid = 401;
    dot.cwd = "/home/u".into();
    dot.agents[0].pid = 401;
    dot.agents[0].title = "Dotfiles".into();
    panes.extend([feature, dot]);
    app.panes = panes;
    app.teams.set_projects(
        serde_json::from_value(
            serde_json::json!([{"id": "chats", "name": "Chats", "chats": true}, {
                "id": "git:https://git.example.dev/u/repo", "name": "repo",
                "checkouts": [{"place": "host", "path": "/r/main"},
                              {"place": "host", "path": "/r/wt/feature"}],
                "places": [{"place": "host", "os": "linux", "checkout": "/r/main"}]
            }]),
        )
        .unwrap(),
    );
    // The worker names the record of the main checkout's agents; the
    // worktree's pane joins by its folder. One in no repository is in
    // Chats, whatever its session.
    let mut listed: Vec<_> = [100, 101, 102]
        .into_iter()
        .map(|pid| {
            serde_json::json!({"provider": "codex", "pid": pid,
                "project_id": "git:https://git.example.dev/u/repo",
                "checkout": {"place": "host", "path": "/r/main"}})
        })
        .collect();
    listed.push(serde_json::json!({"provider": "codex", "pid": 401, "project_id": "chats"}));
    app.teams.read_projects(&listed, &[]);
    app.rebuild();
    app
}

#[test]
fn history_search_finds_an_agent_by_its_session_as_the_tree_does() {
    let mut app = records_fixture();
    let feature = app
        .panes
        .iter()
        .position(|p| p.session_name == "feature")
        .unwrap();
    app.panes[feature].agents[0].title = "Worktree task".into();
    let mut entry = activity(&app.panes[feature], State::Input, 1);
    entry.title = "Worktree task".into();
    app.update_history(vec![entry]);
    // Listed under its record, repo, whose name its session no longer is.
    app.query = "feature".into();
    app.rebuild();
    assert!(
        app.rows
            .iter()
            .any(|row| row.label.contains("Worktree task"))
    );
    assert_eq!(
        app.history_rows.len(),
        1,
        "the history lost what the tree finds"
    );
}

#[test]
fn headers_are_records_and_a_projects_agents_list_beneath_it_in_any_checkout() {
    let mut app = records_fixture();
    let sessions: Vec<_> = app
        .rows
        .iter()
        .filter(|row| row.kind == Kind::Session)
        .map(|row| row.label.as_str())
        .collect();
    assert_eq!(sessions, ["Chats", "repo"]);
    let parent = |app: &App, label: &str| {
        let row = &app.rows[row_of(app, label)];
        let parent = row.parent.as_deref().unwrap();
        app.rows
            .iter()
            .find(|r| r.key == parent)
            .unwrap()
            .label
            .clone()
    };
    // No row for a checkout or worktree: every agent sits beneath its project,
    // as the apps list them.
    assert_eq!(parent(&app, "Feature work"), "repo");
    assert_eq!(parent(&app, "1: Agent task"), "repo");
    assert_eq!(parent(&app, "Dotfiles"), "Chats");
    assert!(
        !app.rows
            .iter()
            .any(|row| row.label == "main" || row.label == "feature")
    );
    let screen = rendered(&mut app, 120, 40);
    assert!(!screen.contains("exited"), "{screen}");
    // Enter on the worktree's agent opens its pane, as on any other.
    app.selected = row_of(&app, "Feature work");
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    assert_eq!(
        app.open_selected(terminals).map(|target| target.target),
        Some("$2:@7".to_owned())
    );
    // A new agent from the worktree's pane starts in its record.
    app.selected = row_of(&app, "Feature work");
    assert_eq!(
        app.launch_place(),
        Some(("repo".to_owned(), "/r/wt/feature".to_owned()))
    );
    // Its New agent dialog pre-fills the main checkout, where the worker
    // starts it, never the worktree that agent runs in.
    let n = Event::Key(crossterm::event::KeyEvent::new(
        KeyCode::Char('n'),
        KeyModifiers::empty(),
    ));
    keys::event(&mut app, n, terminals, &None).unwrap();
    let screen = rendered(&mut app, 120, 40);
    let folder = screen.lines().find(|line| line.contains("Folder")).unwrap();
    assert!(
        folder.contains("/r/main") && !folder.contains("/r/wt"),
        "{screen}"
    );
    app.launch_dialog = None;
    // A tab whose project is learned later keeps the selection as it moves.
    let projects = std::mem::take(&mut app.teams.projects);
    app.teams.set_projects(Vec::new());
    app.rebuild();
    app.selected = row_of(&app, "Feature work");
    app.teams.set_projects(projects);
    app.rebuild();
    assert!(app.rows[app.selected].label.contains("Feature work"));
    assert_eq!(parent(&app, "Feature work"), "repo");
}

#[test]
fn the_project_editor_opens_on_a_records_header_only() {
    let mut app = records_fixture();
    app.selected = app.rows.iter().position(|row| row.label == "repo").unwrap();
    app.project_editor();
    assert!(app.project_dialog.is_some());
    app.project_dialog = None;
    // A shell outside every repository stays under its session, which has no record.
    for pane in app
        .panes
        .iter_mut()
        .filter(|pane| pane.session_name == "dot")
    {
        pane.agents.clear();
    }
    app.rebuild();
    app.selected = app.rows.iter().position(|row| row.label == "dot").unwrap();
    app.project_editor();
    assert!(app.project_dialog.is_none() && !app.error.is_empty());
}

#[test]
fn sandbox_projects_with_no_agents_are_listed_and_start_one_in_their_sandbox() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let mut app = App::new(Config {
        view: View::All,
        icons: vendetta_ui_common::icons::Icons::Text,
        ..Config::default()
    });
    app.icons = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    app.panes = panes();
    app.teams.sandbox_projects = crate::sandboxes_ui::projects(&serde_json::json!({
        "sandboxes": [
            {"name": "groceries", "project": "groceries", "state": "stopped",
             "repo": "/srv/groceries", "host": "lab"},
            {"name": "pantry", "project": "pantry", "state": "running",
             "repo": "/srv/pantry", "host": null},
        ],
        "host": {"os": "linux", "tags": []},
    }));
    app.rebuild();
    // The steady order: none created anything yet, so by name.
    assert_eq!(
        labels(&app, app.project_rows()),
        ["groceries", "pantry", "project"]
    );
    let sandbox = app.icons.get(Icon::Sandbox).to_owned();
    let screen = rendered(&mut app, 120, 30);
    let line = |screen: &str, name: &str| {
        screen
            .lines()
            .find(|line| line.contains(name))
            .unwrap_or_else(|| panic!("no {name} in {screen}"))
            .to_owned()
    };
    assert!(
        line(&screen, "groceries").contains(&format!("groceries {sandbox} stopped")),
        "{screen}"
    );
    let pantry = line(&screen, "pantry");
    assert!(pantry.contains(&format!("pantry {sandbox}")), "{screen}");
    assert!(!pantry.contains("running"), "{screen}");
    // Search finds them as any project.
    app.search_scope = Some(SearchScope::Projects);
    app.query = "groc".into();
    app.rebuild();
    assert_eq!(labels(&app, app.project_rows()), ["groceries"]);
    app.query.clear();
    app.search_scope = None;
    app.rebuild();
    // New agent starts in it; Enter, with nothing here to open, does too.
    let key = |code| Event::Key(crossterm::event::KeyEvent::new(code, KeyModifiers::empty()));
    for code in [KeyCode::Char('n'), KeyCode::Enter] {
        app.launch_dialog = None;
        app.selected = row_of(&app, "groceries");
        assert!(matches!(
            keys::event(&mut app, key(code), terminals, &None).unwrap(),
            keys::Flow::Stay
        ));
        assert!(app.launch_dialog.is_some(), "{code:?}");
        let screen = rendered(&mut app, 120, 40);
        assert!(
            screen
                .lines()
                .any(|line| line.contains("Project") && line.contains("groceries")),
            "{screen}"
        );
    }
    // Deleted with the dialog open: it says so. Not listed yet is not gone.
    let sandboxes = std::mem::take(&mut app.teams.sandbox_projects);
    app.relist_launch();
    assert!(!rendered(&mut app, 120, 40).contains("no longer listed"));
    app.teams.sandboxes_read = true;
    app.relist_launch();
    let screen = rendered(&mut app, 120, 40);
    assert!(screen.contains("groceries is no longer listed"), "{screen}");
    app.teams.sandbox_projects = sandboxes;
    // The tree lists it too, with its badge and state.
    app.launch_dialog = None;
    app.config.layout = crate::chooser_layout::Layout::tree();
    app.rebuild();
    let screen = rendered(&mut app, 120, 30);
    assert!(
        line(&screen, "groceries").contains(&format!("{sandbox} stopped")),
        "{screen}"
    );
    // A project with a host session opens it, as before.
    app.selected = row_of(&app, "project");
    assert!(!app.opens_new_agent());
    // A sandbox project with a pane open here: its badge before its folder,
    // and Enter opens that session.
    app.teams
        .sandbox_projects
        .push(crate::sandboxes_ui::Project {
            name: "project".into(),
            state: "running".into(),
            ..Default::default()
        });
    app.rebuild();
    let screen = rendered(&mut app, 120, 30);
    let project = line(&screen, "▾ project");
    assert!(
        project.contains(&format!("{sandbox}  /tmp/project")),
        "{screen}"
    );
    app.selected = row_of(&app, "project");
    assert!(!app.opens_new_agent());
}

#[test]
fn an_agent_row_shows_its_folder_and_branch_where_it_has_room() {
    let mut app = records_fixture();
    let home = std::env::var("HOME").unwrap();
    for pane in &mut app.panes {
        for agent in &mut pane.agents {
            agent.cwd = match agent.pid {
                400 => format!("{home}/projects/vendetta-wt/coord-proxies2"),
                401 => "/home/u".into(),
                _ => format!("{home}/projects/vendetta"),
            };
        }
    }
    let mut listed: Vec<_> = [100, 101, 102]
        .into_iter()
        .map(|pid| {
            serde_json::json!({"provider": "codex", "pid": pid, "branch": "main",
                "project_id": "git:https://git.example.dev/u/repo",
                "checkout": {"place": "host", "path": "/r/main"}})
        })
        .collect();
    listed.push(serde_json::json!({"provider": "codex", "pid": 400,
        "branch": "coord-proxies2", "project_id": "git:https://git.example.dev/u/repo",
        "checkout": {"place": "host", "path": "/r/wt/feature"}}));
    // Chats: no checkout, no branch, so only its folder.
    listed.push(serde_json::json!({"provider": "codex", "pid": 401, "project_id": "chats"}));
    app.teams.read_projects(&listed, &[]);
    app.rebuild();
    let line = |screen: &str, title: &str| {
        screen
            .lines()
            .find(|line| line.contains(title))
            .unwrap_or_else(|| panic!("{title}: {screen}"))
            .to_owned()
    };
    let wide = rendered(&mut app, 200, 30);
    assert!(
        line(&wide, "Feature work")
            .contains("~/projects/vendetta-wt/coord-proxies2 · coord-proxies2"),
        "{wide}"
    );
    assert!(
        line(&wide, "1: Agent task").contains("~/projects/vendetta · main"),
        "{wide}"
    );
    let dotfiles = line(&wide, "0: Dotfiles");
    assert!(
        dotfiles.contains("/home/u") && !dotfiles.contains(" · "),
        "{dotfiles:?}"
    );
    // Narrower, the folder loses its start; the branch stays whole.
    let narrow = rendered(&mut app, 76, 30);
    let feature = line(&narrow, "Feature work");
    assert!(
        feature.contains("…/coord-proxies2 · coord-proxies2")
            && !feature.contains("~/projects/vendetta-wt"),
        "{narrow}"
    );
    // A phone: the branch alone, or nothing, never a cut branch.
    let phone = rendered(&mut app, 44, 30);
    let feature = line(&phone, "Feature work");
    assert!(
        !feature.contains("coord-prox") || feature.contains("coord-proxies2"),
        "{phone}"
    );
    if let Ok(folder) = std::env::var("VENDETTA_TEST_SHOTS_DIR") {
        for (name, screen) in [("wide", &wide), ("narrow", &narrow), ("phone", &phone)] {
            std::fs::write(format!("{folder}/chooser-rows-{name}.txt"), screen).unwrap();
        }
    }
}

#[test]
fn an_agent_row_leads_its_folder_with_where_it_runs_on_a_fleet() {
    let mut app = records_fixture();
    let home = std::env::var("HOME").unwrap();
    for pane in &mut app.panes {
        for agent in &mut pane.agents {
            agent.cwd = format!("{home}/projects/vendetta");
        }
    }
    let listed: Vec<_> = [100, 101, 102]
        .into_iter()
        .map(|pid| {
            serde_json::json!({"provider": "codex", "pid": pid, "branch": "main",
                "project_id": "git:https://git.example.dev/u/repo",
                "checkout": {"place": "host", "path": "/r/main"}})
        })
        .collect();
    app.teams.read_projects(&listed, &[]);
    app.rebuild();
    let line = |screen: &str, title: &str| {
        screen
            .lines()
            .find(|line| line.contains(title))
            .unwrap_or_else(|| panic!("{title}: {screen}"))
            .to_owned()
    };
    // Off a coordinator: a host's own agent names no place.
    let alone = rendered(&mut app, 200, 30);
    assert!(
        line(&alone, "1: Agent task").contains("  ~/projects/vendetta · main"),
        "{alone}"
    );
    app.teams.own_worker = Some("arch".into());
    app.rebuild();
    let fleet = rendered(&mut app, 200, 30);
    assert!(
        line(&fleet, "1: Agent task").contains("arch · ~/projects/vendetta · main"),
        "{fleet}"
    );
    // The search finds it by its place.
    assert!(
        app.place_of(100)
            .is_some_and(|(short, full)| short == "arch" && full == "arch")
    );
    // A run has its mark before its name, where fonts have it.
    let run = serde_json::json!({"kind": "github", "name": "GitHub run", "glyph": "\u{f09b}",
        "svg": "", "png": ""});
    app.teams
        .run_workers
        .insert("arch".into(), serde_json::from_value(run).unwrap());
    assert_eq!(app.place_of(100).unwrap().0, "arch");
    app.icons = IconSet::detect(vendetta_ui_common::icons::Icons::Nerd);
    assert_eq!(app.place_of(100).unwrap().0, "\u{f09b} arch");
    if let Ok(folder) = std::env::var("VENDETTA_TEST_SHOTS_DIR") {
        for (name, screen) in [("alone", &alone), ("fleet", &fleet)] {
            std::fs::write(format!("{folder}/chooser-places-{name}.txt"), screen).unwrap();
        }
    }
}

#[test]
fn an_agent_at_its_usage_limit_has_its_own_icon_colour_and_label() {
    let text = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    let limited = Shown::of(State::Limited, false);
    assert_eq!(limited, Shown::Limited);
    assert_eq!(limited.label(), "LIMITED");
    assert_eq!(limited.icon(&text), "◑");
    for other in [Shown::Idle, Shown::Running, Shown::Approval, Shown::Input] {
        assert_ne!(limited.color(), other.color(), "{other:?}");
        assert_ne!(limited.icon(&text), other.icon(&text), "{other:?}");
    }
    // A limited manager is limited, never team working.
    assert_eq!(Shown::of(State::Limited, true), Shown::Limited);
}

/// An agent's pane, and the Chats view's sync with its chat, "Review" (t2).
fn chat_panel_fixture(show: crate::config::PreviewShow) -> App {
    let mut config = Config {
        icons: vendetta_ui_common::icons::Icons::Text,
        ..tree()
    };
    config.preview.show = show;
    config.preview.min_width = 60;
    let mut app = App::new(config);
    app.icons = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    let mut fixture = panes();
    fixture[2].agents.push(vendetta_protocol::agent::Agent {
        provider: "omp".parse().unwrap(),
        title: "Review".into(),
        pid: 201,
        session_id: "s-201".into(),
        state: State::Idle,
        question_pending: false,
        detail: String::new(),
        updated_ms: 0,
        source: String::new(),
        cwd: "/tmp/project".into(),
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    });
    app.panes = fixture;
    app.rebuild();
    app.selected = app
        .rows
        .iter()
        .position(|row| row.target(&app.panes).is_some_and(|t| t.target == "%2"))
        .or_else(|| {
            app.rows
                .iter()
                .position(|row| row_agents(row, &app.panes, &app.unplaced).next().is_some())
        })
        .unwrap();
    let key = app.selected_conversation().unwrap();
    let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/app/sync.json");
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut sync = raw["frames"][0].clone();
    for topic in sync["topics"].as_array_mut().unwrap() {
        if topic["id"] == "t2" {
            topic["conversation"] =
                serde_json::json!(vendetta_protocol::reference::conversation_hash(&key));
        }
    }
    app.chats = Some(crate::chat::ChatView::detached(&[sync]));
    app
}

#[test]
fn choosing_another_computer_and_back_finds_what_was_not_sent() {
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Chat);
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let connect = |app: &mut App, here: bool| {
        let host = crate::chat::hosts::Host {
            id: if here { "w1" } else { "w3" }.into(),
            name: "pi".into(),
            here,
            ..Default::default()
        };
        app.chat_outcome(crate::chat::Outcome::Connect(host), terminals, &None)
            .unwrap();
    };
    let holds = |app: &App, id: &str| {
        let chats = app.chats.as_ref().unwrap();
        chats.model.chat.find_local(id).is_some()
    };
    let chats = app.chats.as_mut().unwrap();
    let id = chats.model.send("t2", "hi", None, &[], &[]).unwrap();
    app.chats_shown = true;
    connect(&mut app, false);
    assert!(!holds(&app, &id), "pi never had it");
    let screen = crate::test_support::screen(140, 30, |frame| app.draw(frame));
    let said = "1 message waits for this computer; closing the chooser loses it.";
    assert!(screen.contains(said), "{screen}");
    let chosen = |app: &App| app.config.host.clone().unwrap().id;
    assert_eq!(chosen(&app), "w3");
    assert_eq!(crate::chat::hosts::Chosen::remembered(), app.config.host);
    connect(&mut app, true);
    assert!(holds(&app, &id));
    assert_eq!(chosen(&app), crate::chat::hosts::HERE, "not the default");
    assert_eq!(crate::chat::hosts::Chosen::remembered(), app.config.host);
    assert_eq!(app.notice, "", "nothing waits for pi");
}

#[test]
fn new_agent_in_chats_offers_a_group_and_chats_makes_it() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let asked = |groups: bool| {
        let mut app = chat_panel_fixture(crate::config::PreviewShow::Chat);
        app.chats_shown = true;
        let chats = app.chats.as_mut().unwrap();
        chats.model.chat.state.features.groups = groups;
        let new = crate::chat::Outcome::NewAgent {
            project: "project".into(),
            cwd: "/tmp/project".into(),
        };
        app.chat_outcome(new, terminals, &None).unwrap();
        app
    };
    assert!(!asked(false).launch_dialog.unwrap().offers_group);
    let mut app = asked(true);
    let dialog = app.launch_dialog.as_mut().unwrap();
    assert!(dialog.offers_group);
    dialog.group = true;
    let screen = crate::test_support::screen(140, 30, |frame| app.draw(frame));
    assert!(
        screen.contains("Group · several agents in one chat"),
        "{screen}"
    );
    assert!(screen.contains("New group"), "{screen}");
    let enter = crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::empty());
    let (dialog, context) = app.keyed_screen().unwrap();
    let closes = dialog.key(enter, &context, terminals);
    assert!(matches!(closes, crate::ui::screen::Keyed::Close));
    app.close_keyed_screen();
    assert!(app.launch_dialog.is_none());
    let screen = crate::test_support::screen(140, 30, |frame| app.draw(frame));
    assert!(screen.contains("Named after its agents"), "{screen}");
}

#[test]
fn closing_chats_closes_its_picker() {
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Chat);
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    app.chats_shown = true;
    let press = |app: &mut App, c: char| {
        let key = crossterm::event::KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        app.chat_event(Event::Key(key), terminals, &None).unwrap();
    };
    press(&mut app, 't');
    assert!(app.chats.as_ref().unwrap().overlay_open());
    press(&mut app, 'g');
    assert!(!app.chats_shown);
    assert!(!app.chats.as_ref().unwrap().overlay_open());
}

#[test]
fn what_stays_on_this_computer_says_so_while_chats_is_on_another() {
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Chat);
    let screen = |app: &mut App| crate::test_support::screen(140, 30, |frame| app.draw(frame));
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    assert!(!screen(&mut app).contains("Chats on"));
    app.chat_outcome(crate::chat::Outcome::Tasks, terminals, &None)
        .unwrap();
    assert_eq!(app.notice, "");
    app.chats
        .as_mut()
        .unwrap()
        .heading_to(crate::chat::hosts::Host {
            id: "w3".into(),
            name: "pi".into(),
            ..Default::default()
        });
    assert!(screen(&mut app).contains("Chats on pi"));
    app.chat_outcome(crate::chat::Outcome::Tasks, terminals, &None)
        .unwrap();
    assert_eq!(
        app.notice,
        "These tasks are from this computer; Chats is on pi."
    );
}

#[test]
fn the_preview_shows_the_selected_agents_chat_and_alt_v_switches_to_its_terminal() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let press = |app: &mut App, code: KeyCode, modifiers: KeyModifiers| {
        keys::event(
            app,
            Event::Key(crossterm::event::KeyEvent::new(code, modifiers)),
            terminals,
            &None,
        )
        .unwrap()
    };
    // `[tui.preview] show = "chat"`: the chat first.
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Chat);
    assert!(app.chat_panel_shown());
    app.follow_chat_panel();
    assert_eq!(
        app.chats
            .as_ref()
            .and_then(|c| c.open())
            .map(|t| t.id.as_str()),
        Some("t2")
    );
    let screen = rendered(&mut app, 160, 40);
    assert!(
        screen.contains("Shift+Enter write · Alt+v terminal"),
        "{screen}"
    );
    assert!(!screen.contains("Preview ·"), "{screen}");
    // Shift+Enter writes in it; Enter sends to its chat.
    press(&mut app, KeyCode::Enter, KeyModifiers::SHIFT);
    assert!(app.chat_typing);
    for c in "hi".chars() {
        assert!(
            app.chat_panel_event(
                Event::Key(crossterm::event::KeyEvent::new(
                    KeyCode::Char(c),
                    KeyModifiers::empty()
                )),
                terminals,
                &None
            )
            .unwrap()
            .is_none()
        );
    }
    app.chat_panel_event(
        Event::Key(crossterm::event::KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::empty(),
        )),
        terminals,
        &None,
    )
    .unwrap();
    let sent = app.chats.as_ref().unwrap().outbox();
    assert!(
        sent.iter()
            .any(|f| f["type"] == "send" && f["topic"] == "t2" && f["text"] == "hi"),
        "{sent:?}"
    );
    // Esc leaves the box, Esc again the chat; Alt+v shows the terminal.
    for _ in 0..2 {
        app.chat_panel_event(
            Event::Key(crossterm::event::KeyEvent::new(
                KeyCode::Esc,
                KeyModifiers::empty(),
            )),
            terminals,
            &None,
        )
        .unwrap();
    }
    assert!(!app.chat_typing);
    press(&mut app, KeyCode::Char('v'), KeyModifiers::ALT);
    assert!(!app.chat_panel_shown());
    let screen = rendered(&mut app, 160, 40);
    assert!(screen.contains("Preview ·"), "{screen}");
    // The default shows the terminal; Alt+v the chat.
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    assert!(!app.chat_panel_shown());
    press(&mut app, KeyCode::Char('v'), KeyModifiers::ALT);
    assert!(app.chat_panel_shown());
}

#[test]
fn the_previews_chat_takes_every_key_the_chats_view_does() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let key = |code| Event::Key(crossterm::event::KeyEvent::new(code, KeyModifiers::empty()));
    let writing = || {
        let mut app = chat_panel_fixture(crate::config::PreviewShow::Chat);
        app.follow_chat_panel();
        app.enter_chat_panel();
        // Out of the message box, onto the messages.
        app.chat_panel_event(key(KeyCode::Esc), terminals, &None)
            .unwrap();
        assert!(app.chat_typing);
        app
    };
    // A screen's key opens it, as in Chats: Tasks says what it needs here.
    let mut app = writing();
    app.chat_panel_event(key(KeyCode::Char('t')), terminals, &None)
        .unwrap();
    assert!(!app.chat_typing);
    assert!(app.error.starts_with("Tasks need"), "{}", app.error);
    // The list's keys go to the Chats view: m opens the Master there.
    let mut app = writing();
    app.chat_panel_event(key(KeyCode::Char('m')), terminals, &None)
        .unwrap();
    assert!(app.chats_shown);
    let open = app.chats.as_ref().and_then(|c| c.open()).unwrap();
    assert!(open.master, "{:?}", open.title);
    // What a key asks first shows over the screen: nothing is confirmed unseen.
    let mut app = writing();
    let ctrl_x = crossterm::event::KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
    app.chat_panel_event(Event::Key(ctrl_x), terminals, &None)
        .unwrap();
    let screen = rendered(&mut app, 160, 40);
    assert!(
        screen.contains("Its conversation stays and can be resumed."),
        "{screen}"
    );
    // Backspace (Back) returns to the agents.
    let mut app = writing();
    app.chat_panel_event(key(KeyCode::Backspace), terminals, &None)
        .unwrap();
    assert!(!app.chat_typing && !app.chats_shown);
}

#[test]
fn an_agent_outside_every_pane_shows_its_chat_with_why() {
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    let agent = app.panes[2].agents.pop().unwrap();
    app.unplaced = vec![agent];
    app.rebuild();
    app.selected = app
        .rows
        .iter()
        .position(|row| row.hostless() == Some(0))
        .unwrap();
    assert!(
        app.chat_only()
            .is_some_and(|why| why.starts_with("Runs outside tmux"))
    );
    assert!(app.chat_panel_shown());
    app.follow_chat_panel();
    let screen = rendered(&mut app, 160, 40);
    assert!(screen.contains("Runs outside tmux · pid 201"), "{screen}");
    // Alt+v has no terminal to switch to.
    app.toggle_chat_panel();
    assert!(app.chat_panel_shown());
}

/// The worker is named only as its listing changes, which may be before Chats
/// first shows.
#[test]
fn chats_shown_late_know_their_worker() {
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    app.chats = None;
    app.teams.own_worker_id = Some("w1".into());
    app.show_chats();
    assert_eq!(app.chats.as_ref().unwrap().own_worker(), Some("w1"));
}

/// Leaving Chats, or opening another screen over it, keeps its chat open: what
/// arrives there meanwhile is unread until the chat shows again.
#[test]
fn a_chat_open_behind_another_screen_is_not_being_looked_at() {
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    let looked = |app: &mut App| {
        rendered(app, 160, 40);
        app.chats.as_mut().unwrap().look(false)
    };
    app.chats.as_mut().unwrap().set_here(true);
    app.show_chats();
    app.chats.as_mut().unwrap().open_chat("t2");
    app.toggle_chats();
    assert!(!looked(&mut app), "the agents show, not the chat");
    assert!(app.chats.as_ref().unwrap().model.unread("t2") > 0);
    app.toggle_chats();
    assert!(looked(&mut app));
    assert_eq!(app.chats.as_ref().unwrap().model.unread("t2"), 0);
    // The preview's chat is looked at as much.
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Chat);
    app.follow_chat_panel();
    assert!(!looked(&mut app), "nobody is there");
    app.chats.as_mut().unwrap().set_here(true);
    assert!(looked(&mut app));
}

/// A reply came to the chat on screen while its owner was idle: the first key
/// reads it, whatever that key goes on to do.
#[test]
fn the_first_key_after_idling_reads_the_chat_it_leaves() {
    use crossterm::event::{KeyEvent, KeyModifiers};
    for (code, modifiers, closes) in [
        (KeyCode::Tab, KeyModifiers::NONE, false),
        (KeyCode::Char('1'), KeyModifiers::NONE, false),
        (KeyCode::Backspace, KeyModifiers::NONE, false),
        (KeyCode::Char('g'), KeyModifiers::CONTROL, false),
        (KeyCode::Char('c'), KeyModifiers::CONTROL, true),
    ] {
        let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
        app.show_chats();
        app.chats.as_mut().unwrap().open_chat("t2");
        rendered(&mut app, 160, 40);
        assert!(!app.chats.as_mut().unwrap().look(false), "nobody is there");
        assert!(app.chats.as_ref().unwrap().model.unread("t2") > 0);
        let key = Event::Key(KeyEvent::new(code, modifiers));
        // As the loop takes it.
        app.note_presence(&key, Instant::now());
        let terminals = crate::terminal::tests::terminals("/tmp/none".into());
        let flow = app.chat_event(key, &terminals, &None).unwrap();
        assert_eq!(matches!(flow, Some(Flow::Exit(None))), closes, "{code:?}");
        let chats = app.chats.as_ref().unwrap();
        assert_eq!(chats.model.unread("t2"), 0, "{code:?}");
        let mut sent = chats.outbox().iter();
        assert!(
            sent.any(|f| f["type"] == "read" && f["topic"] == "t2"),
            "{code:?}"
        );
    }
}

#[test]
fn an_agents_row_and_history_show_its_chats_unread_replies() {
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    let unread = app.chats.as_ref().unwrap().model.unread("t2");
    assert!(unread > 0, "the fixture's Review chat has an unread reply");
    let count = format!("Review  {unread}");
    let screen = rendered(&mut app, 160, 40);
    assert!(
        screen.contains(&count),
        "no unread count beside Review:\n{screen}"
    );
    // Read: the count goes.
    app.chats.as_mut().unwrap().model.mark_read("t2");
    let screen = rendered(&mut app, 160, 40);
    assert!(!screen.contains(&count), "{screen}");
}

#[test]
fn the_switchers_footer_names_the_chats_and_the_previews_chat() {
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    let screen = rendered(&mut app, 200, 40).replace('\u{a0}', " ");
    assert!(screen.contains("Ctrl+g chats"), "{screen}");
    assert!(screen.contains("Alt+v chat"), "{screen}");
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Chat);
    app.follow_chat_panel();
    let screen = rendered(&mut app, 200, 40).replace('\u{a0}', " ");
    assert!(screen.contains("Alt+v terminal"), "{screen}");
    app.enter_chat_panel();
    let screen = rendered(&mut app, 200, 40).replace('\u{a0}', " ");
    assert!(
        screen.contains("Writing to Review · Enter send"),
        "{screen}"
    );
}

#[test]
fn alt_shift_arrows_select_the_next_agent_needing_you_over_every_project() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let press = |app: &mut App, code: KeyCode, modifiers: KeyModifiers| {
        keys::event(
            app,
            Event::Key(crossterm::event::KeyEvent::new(code, modifiers)),
            terminals,
            &None,
        )
        .unwrap()
    };
    let alt_shift = KeyModifiers::ALT | KeyModifiers::SHIFT;
    let mut app = team_fixture();
    app.panes[2].agents[0].state = State::Input;
    app.panes[3].agents[0].state = State::Approval;
    app.rebuild();
    app.selected = row_of(&app, "Lead");
    // Folded away, it is still found, and its project opens.
    app.expanded.clear();
    app.rebuild();
    press(&mut app, KeyCode::Down, alt_shift);
    assert!(
        app.rows[app.selected].label.contains("Fix A"),
        "{}",
        app.rows[app.selected].label
    );
    press(&mut app, KeyCode::Down, alt_shift);
    assert!(app.rows[app.selected].label.contains("Fix B"));
    press(&mut app, KeyCode::Up, alt_shift);
    assert!(app.rows[app.selected].label.contains("Fix A"));
    // A question or approval before unread replies; none at all, it says so.
    for pane in [2, 3] {
        app.panes[pane].agents[0].state = State::Idle;
    }
    app.rebuild();
    press(&mut app, KeyCode::Down, alt_shift);
    assert_eq!(app.notice, "Nothing else needs you.");
    assert!(app.rows[app.selected].label.contains("Fix A"));
}

#[test]
fn alt_r_reads_the_selected_agents_chat() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let press = |app: &mut App, code: KeyCode, modifiers: KeyModifiers| {
        keys::event(
            app,
            Event::Key(crossterm::event::KeyEvent::new(code, modifiers)),
            terminals,
            &None,
        )
        .unwrap()
    };
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    let unread = |app: &App| app.chats.as_ref().unwrap().model.unread("t2");
    assert!(unread(&app) > 0, "the fixture's t2 has unread replies");
    press(&mut app, KeyCode::Char('r'), KeyModifiers::ALT);
    assert_eq!(unread(&app), 0);
    // Alt+Shift+R reads every chat.
    let all = |app: &App| {
        let model = &app.chats.as_ref().unwrap().model;
        model
            .chat
            .state
            .topics
            .keys()
            .map(|t| model.unread(t))
            .sum::<usize>()
    };
    assert!(all(&app) > 0);
    press(
        &mut app,
        KeyCode::Char('R'),
        KeyModifiers::ALT | KeyModifiers::SHIFT,
    );
    assert_eq!(all(&app), 0);
}

/// The chat of the agent whose conversation is `key`, as the app names it.
fn chat_named(key: &str) -> crate::chat::ChatName {
    use vendetta_protocol::reference::{conversation_hash, place_hash};
    crate::chat::ChatName {
        conversation: Some(conversation_hash(key)),
        fleet_key: Some(place_hash(key, None)),
    }
}

/// One session on the host, in a sandbox and on another worker: what a chat
/// asks for reaches its own place's agent, or none.
#[test]
fn a_chats_actions_never_reach_its_sessions_copy_elsewhere() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let copies = || {
        let mut app = team_fixture();
        let host = live_key("omp", 200, "s-200");
        let boxed = vendetta_protocol::sandbox_key("shop", &host).unwrap();
        let away = vendetta_protocol::worker_key("00112233aabbccdd", &host).unwrap();
        let mut listed = vec![serde_json::json!({"provider": "omp", "pid": 200,
            "conversation_key": host, "manager": true})];
        let mut sandboxes = HashMap::new();
        for (title, key) in [("Boxed", &boxed), ("Away", &away)] {
            let handle = crate::sandboxes_ui::handle(key);
            app.unplaced.push(vendetta_protocol::agent::Agent {
                pid: handle,
                title: title.into(),
                ..app.panes[0].agents[0].clone()
            });
            sandboxes.insert(
                handle,
                crate::sandboxes_ui::SandboxAgent {
                    process_key: key.clone(),
                    conversation_key: key.clone(),
                    project: "shop".into(),
                    ..Default::default()
                },
            );
            listed.push(serde_json::json!({"provider": "omp", "pid": handle,
                "conversation_key": key, "manager": true}));
        }
        app.teams = Teams::listed(&listed, &[]);
        app.teams.sandboxes = sandboxes;
        app.rebuild();
        app.chats_shown = true;
        (app, [host, boxed, away])
    };
    let selected = |app: &App| app.rows[app.selected].label.clone();
    let terminal = |app: &mut App, key: &str| {
        let chat = chat_named(key);
        let outcome = crate::chat::Outcome::Terminal { chat, worker: None };
        app.chat_outcome(outcome, terminals, &None).unwrap()
    };
    let (mut app, [host, boxed, away]) = copies();
    // The host's own pane; the others' screens, never that pane.
    assert!(matches!(
        terminal(&mut app, &host),
        Some(Flow::Exit(Some(_)))
    ));
    for (key, title) in [(&boxed, "Boxed"), (&away, "Away")] {
        assert!(terminal(&mut app, key).is_none());
        assert!(selected(&app).contains(title), "{}", selected(&app));
    }
    // Back at the agents, the open chat's own is selected.
    for (key, title) in [(&boxed, "Boxed"), (&host, "Lead"), (&away, "Away")] {
        let chat = Some(chat_named(key));
        app.chat_outcome(crate::chat::Outcome::Hide { chat }, terminals, &None)
            .unwrap();
        assert!(selected(&app).contains(title), "{}", selected(&app));
    }
    // The team dialog is the chat's own manager's.
    for key in [&host, &boxed, &away] {
        app.team_dialog = None;
        app.chat_team_choices(&chat_named(key), "Lead".into(), terminals);
        assert_eq!(app.team_dialog.as_ref().unwrap().manager, *key);
    }
    // The chat's own agent not listed: neither copy stands in for it.
    let (mut app, _) = copies();
    app.unplaced.retain(|agent| agent.title != "Boxed");
    app.teams.managers.remove(&boxed);
    app.rebuild();
    app.selected = row_of(&app, "Fix B");
    assert!(terminal(&mut app, &boxed).is_none());
    assert!(app.error.contains("no terminal here"), "{}", app.error);
    let chat = Some(chat_named(&boxed));
    app.chat_outcome(crate::chat::Outcome::Hide { chat }, terminals, &None)
        .unwrap();
    assert!(selected(&app).contains("Fix B"), "{}", selected(&app));
    app.team_dialog = None;
    app.chat_team_choices(&chat_named(&boxed), "Boxed".into(), terminals);
    assert!(app.team_dialog.is_none() && app.error.contains("where it runs"));
}

#[test]
fn a_chats_team_choices_open_by_its_conversation_with_no_pane_needed() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let mut app = team_fixture();
    // The manager's pane gone: the worker still lists its conversation.
    app.panes.clear();
    app.rebuild();
    app.chat_team_choices(&chat_named("k-200"), "Lead".into(), terminals);
    assert!(app.team_dialog.is_some(), "{}", app.error);
    // Not a manager the worker lists: it says where to set it.
    app.team_dialog = None;
    app.chat_team_choices(&chat_named("k-201"), "Fix A".into(), terminals);
    assert!(app.team_dialog.is_none() && app.error.contains("where it runs"));
}

#[test]
fn g_then_a_plugin_pages_letter_opens_it_from_the_previews_chat_as_in_chats() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Chat);
    app.follow_chat_panel();
    let chats = app.chats.as_mut().unwrap();
    chats
        .model
        .apply(crate::chat::session::Incoming::Frame(serde_json::json!({
        "type": "ui", "version": 1, "contributions": [
            {"plugin": "resources", "id": "res", "slot": "nav", "label": "Resources", "key": "F", "letter": "f",
                "on": {"page": "resources"}},
        ]})));
    let letter = chats.nav_letters()[0].letter;
    let key = |code| Event::Key(crossterm::event::KeyEvent::new(code, KeyModifiers::empty()));
    // Writing in it, Esc leaves the message box; `g` and the letter then open the page.
    keys::event(
        &mut app,
        Event::Key(crossterm::event::KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::SHIFT,
        )),
        terminals,
        &None,
    )
    .unwrap();
    assert!(app.chat_typing);
    app.chat_panel_event(key(KeyCode::Esc), terminals, &None)
        .unwrap();
    app.chat_panel_event(key(KeyCode::Char('g')), terminals, &None)
        .unwrap();
    app.chat_panel_event(key(KeyCode::Char(letter)), terminals, &None)
        .unwrap();
    assert_eq!(
        app.overview.as_ref().and_then(|o| o.shown_plugin()),
        Some("resources")
    );
}

#[test]
fn ctrl_g_from_an_open_chat_selects_its_agent() {
    let mut app = team_fixture();
    app.selected = row_of(&app, "Lead");
    let chat = Some(chat_named("k-202"));
    app.chats_shown = true;
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    app.chat_outcome(crate::chat::Outcome::Hide { chat }, terminals, &None)
        .unwrap();
    assert!(!app.chats_shown);
    // Its pane's row, wherever its team also shows it.
    assert!(
        app.rows[app.selected].label.contains("Fix B"),
        "{:?}",
        app.rows[app.selected].label
    );
    // With no chat open, the selection stays.
    app.selected = row_of(&app, "Lead");
    app.chat_outcome(crate::chat::Outcome::Hide { chat: None }, terminals, &None)
        .unwrap();
    assert_eq!(app.selected, row_of(&app, "Lead"));
}

#[test]
fn ctrl_g_from_an_open_chat_selects_its_agent_in_the_projects_view() {
    let mut app = projects_fixture();
    // Beta's agent, a conversation of its own.
    let at = app
        .panes
        .iter()
        .position(|pane| pane.session_name == "beta")
        .unwrap();
    app.panes[at].agents[0].session_id = "s-beta".into();
    app.rebuild();
    app.selected = 0;
    let beta = app
        .panes
        .iter()
        .find(|pane| pane.session_name == "beta")
        .unwrap()
        .agents[0]
        .clone();
    let key = live_key(beta.provider.as_str(), beta.pid, &beta.session_id);
    let chat = Some(chat_named(&key));
    app.chats_shown = true;
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    app.chat_outcome(crate::chat::Outcome::Hide { chat }, terminals, &None)
        .unwrap();
    // Its project, and in it its agent.
    assert_eq!(app.list_panel(), Panel::Agents);
    assert!(
        app.rows[app.selected].label.contains("Beta one"),
        "{:?}",
        app.rows[app.selected].label
    );
    let text = rendered(&mut app, 200, 50);
    assert!(text.contains("beta · tabs / panes"), "{text}");
}

#[test]
fn enter_opens_an_agents_chat_in_the_full_chooser_and_its_pane_in_a_picker() {
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let enter = |app: &mut App| {
        keys::event(
            app,
            Event::Key(crossterm::event::KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::empty(),
            )),
            terminals,
            &None,
        )
        .unwrap()
    };
    // The full chooser: its chat, the message box taking the keys.
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    rendered(&mut app, 160, 40);
    assert!(!app.chat_panel_shown());
    assert!(matches!(enter(&mut app), Flow::Stay));
    assert!(app.chat_panel_shown());
    assert!(app.chat_typing);
    // Too narrow for the preview, or the preview off, from the agents by
    // state too: in Chats, where it shows, the message box taking the keys.
    for (width, preview, by_state) in [(50, true, false), (160, false, false), (160, false, true)] {
        let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
        app.config.preview.enabled = preview;
        if by_state {
            app.open_states();
        }
        rendered(&mut app, width, 40);
        assert!(matches!(enter(&mut app), Flow::Stay));
        assert!(app.chats_shown, "{width} {by_state}: {}", app.error);
        assert!(!app.chat_panel && !app.chat_typing);
        let chats = app.chats.as_ref().unwrap();
        assert_eq!(chats.open().map(|chat| chat.id.as_str()), Some("t2"));
        assert!(chats.typing());
    }
    // `o` opens it to read.
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    app.open_agent_chat(false);
    assert!(app.chats_shown && !app.chats.as_ref().unwrap().typing());
    // A picker, `picker_enter` being `pane` by default: its pane, as a jump.
    let mut app = chat_panel_fixture(crate::config::PreviewShow::Terminal);
    app.config.enter = app.config.picker_enter;
    match enter(&mut app) {
        Flow::Exit(Some(target)) => assert_eq!(target.target, "$1"),
        _ => panic!("Enter in a picker did not jump"),
    }
    assert!(!app.chat_typing);
}

/// `inner_pid`'s agent on worker `mac`, as this worker lists it through the
/// coordinator: its keys wrapped with the worker's id, in no pane there.
fn remote_value(inner_pid: u32, state: &str) -> serde_json::Value {
    let id = "00112233aabbccdd";
    let process = vendetta_protocol::process_key("boot", "omp", inner_pid, "1");
    let conversation =
        vendetta_protocol::serialized_key("conversation", &["omp", &format!("s{inner_pid}")]);
    serde_json::json!({
        "id": format!("r{inner_pid}"), "provider": "omp",
        "title": format!("Mac task {inner_pid}"), "pid": 0, "session_id": format!("s{inner_pid}"),
        "state": state, "question_pending": false, "detail": "", "updated_ms": 1,
        "source": "hook", "cwd": "", "project": "mac-project", "pane": "", "window": "",
        "tmux_session_id": "", "sessions": [],
        "process_key": vendetta_protocol::worker_key(id, &process).unwrap(),
        "conversation_key": vendetta_protocol::worker_key(id, &conversation).unwrap(),
        "worker": {"id": id, "name": "mac", "pid": inner_pid, "pane": ""},
    })
}

/// The chooser with a live agent of worker `mac`'s and an exited one, each as
/// the worker lists them.
pub(super) fn elsewhere_fixture() -> (App, Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let mut app = App::new(tree());
    let mut panes = tracked_panes();
    let mut listed = vec![remote_value(180, "idle")];
    let mut sandboxes = crate::sandboxes_ui::assign(&mut listed);
    let mut ended = remote_value(181, "idle");
    ended["id"] = "history-mac".into();
    ended["exited"] = true.into();
    ended["tab"] = "0: Agents".into();
    for field in ["boot", "server", "tmux_session", "process_start"] {
        ended[field] = "".into();
    }
    let mut recorded = vec![ended];
    sandboxes.extend(crate::sandboxes_ui::assign(&mut recorded));
    app.unplaced = place_agents(&mut panes, &listed);
    app.panes = panes;
    app.teams = Teams::listed(&listed, &recorded);
    app.teams.sandboxes = sandboxes;
    let mut entry: vendetta_protocol::history::Entry =
        serde_json::from_value(recorded[0].clone()).unwrap();
    entry.exited = true;
    app.update_history(vec![entry]);
    app.rebuild();
    (app, listed, recorded)
}

#[test]
fn another_workers_agent_is_deleted_through_its_worker_after_a_confirmation() {
    let (mut app, listed, recorded) = elsewhere_fixture();
    let keys = |app: &App| match &app.mode {
        Mode::DeleteElsewhere(agents) => agents
            .iter()
            .map(|agent| agent.key.clone())
            .collect::<Vec<_>>(),
        _ => panic!("no confirmation: {}", app.error),
    };
    // The live one, in no terminal here.
    app.selected = app
        .rows
        .iter()
        .position(|row| row.agents == vec![0])
        .unwrap();
    app.kill_mode(false);
    assert_eq!(
        keys(&app),
        [listed[0]["conversation_key"].as_str().unwrap()]
    );
    app.mode = Mode::Normal;
    // The ended one, as History and the overview name it.
    let ended = app.history[0].clone();
    app.overview_ended(
        Action::Close,
        Some(ended),
        std::path::Path::new("/nonexistent"),
    );
    assert_eq!(
        keys(&app),
        [recorded[0]["conversation_key"].as_str().unwrap()]
    );
    assert!(rendered(&mut app, 100, 30).contains("another worker"));
    app.mode = Mode::Normal;
}

#[test]
fn tagged_agents_of_other_workers_are_deleted_together_and_after_this_ones() {
    let mut app = App::new(tree());
    let mut panes = tracked_panes();
    let mut listed = vec![remote_value(180, "idle"), remote_value(181, "idle")];
    let sandboxes = crate::sandboxes_ui::assign(&mut listed);
    app.unplaced = place_agents(&mut panes, &listed);
    app.panes = panes;
    app.teams = Teams::listed(&listed, &[]);
    app.teams.sandboxes = sandboxes;
    app.rebuild();
    let remote: Vec<String> = app
        .rows
        .iter()
        .filter(|row| app.row_elsewhere(row) && row.hostless().is_some())
        .map(|row| row.key.clone())
        .collect();
    assert_eq!(remote.len(), 2);
    let keys: Vec<&str> = listed
        .iter()
        .map(|agent| agent["conversation_key"].as_str().unwrap())
        .collect();
    let named = |agents: &[TeamAgent]| {
        let mut named: Vec<String> = agents.iter().map(|agent| agent.key.clone()).collect();
        named.sort();
        named
    };

    app.tags = remote.iter().cloned().collect();
    app.kill_mode(true);
    let Mode::DeleteElsewhere(agents) = &app.mode else {
        panic!("no confirmation: {}", app.error);
    };
    assert_eq!(named(agents), keys);
    assert!(rendered(&mut app, 100, 30).contains("Delete 2 agents?"));

    // With a pane of this worker's: its own confirmation says what follows.
    app.mode = Mode::Normal;
    let pane = app
        .rows
        .iter()
        .find(|row| row.pane.is_some() && row.kind == Kind::Window)
        .unwrap()
        .key
        .clone();
    app.tags.insert(pane);
    app.kill_mode(true);
    let Mode::Kill {
        deletion,
        elsewhere,
        ..
    } = &app.mode
    else {
        panic!("no confirmation: {}", app.error);
    };
    assert!(!deletion.targets.is_empty());
    assert_eq!(named(elsewhere), keys);
    let screen = rendered(&mut app, 100, 30);
    assert!(
        screen.contains("Then asks about the 2 agents on other workers."),
        "{screen}"
    );
}

#[test]
fn the_selection_follows_a_member_whose_team_is_dissolved_and_back() {
    let mut app = team_fixture();
    app.selected = row_of(&app, "Fix A");
    let member = app.rows[app.selected].key.clone();
    let listed = |pid: u32, title: &str, manager: bool, managed_by: Option<&str>| {
        serde_json::json!({"provider": "omp", "pid": pid, "title": title,
                "conversation_key": format!("k-{pid}"), "manager": manager,
                "managers": managed_by.into_iter().collect::<Vec<_>>()})
    };
    let alone = Teams::listed(
        &[
            listed(200, "Lead", false, None),
            listed(201, "Fix A", false, None),
            listed(202, "Fix B", false, None),
        ],
        &[],
    );
    let team = std::mem::replace(&mut app.teams, alone);
    app.rebuild();
    // Its tab's row now, under another key: the selection stays on it.
    assert_ne!(app.rows[app.selected].key, member);
    assert!(
        app.rows[app.selected].label.contains("Fix A"),
        "{}",
        app.rows[app.selected].label
    );
    app.teams = team;
    app.rebuild();
    assert!(
        app.rows[app.selected].label.contains("Fix A"),
        "{}",
        app.rows[app.selected].label
    );
}

#[test]
fn headless_launch_is_revealed_by_process_key_and_shows_headless_details() {
    let mut app = App::new(Config::default());
    app.icons = IconSet::detect(vendetta_ui_common::icons::Icons::Text);
    app.panes = panes();
    app.rebuild();
    app.launched = Some(AwaitedStart::resumed("boot:claude:42:1".into()));
    // Not listed yet: target stays pending.
    app.reveal_launched();
    assert!(app.launched.is_some());

    // Listed as a headless agent in unplaced: selected and expanded by process_key.
    app.unplaced.push(vendetta_protocol::agent::Agent {
        provider: "claude".parse().unwrap(),
        title: "Quiet worker".into(),
        pid: 42,
        session_id: "s42".into(),
        state: State::Idle,
        question_pending: false,
        detail: "ready".into(),
        updated_ms: 1,
        source: "hook".into(),
        cwd: "/tmp/shop".into(),
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: true,
    });
    app.teams = Teams::listed(
        &[serde_json::json!({
            "provider": "claude",
            "pid": 42,
            "title": "Quiet worker",
            "process_key": "boot:claude:42:1",
            "conversation_key": "conv:s42",
            "headless": true,
        })],
        &[],
    );
    app.rebuild();
    app.reveal_launched();
    assert!(app.launched.is_none());
    assert_eq!(app.selected_hostless().map(|a| a.pid), Some(42));
    assert!(
        app.chat_only()
            .is_some_and(|why| why.contains("Headless") && !why.contains("outside tmux"))
    );
    let screen = rendered(&mut app, 160, 30);
    assert!(
        screen.contains("Headless · pid 42; no terminal to open."),
        "{screen}"
    );
    assert!(!screen.contains("Hyprland"), "{screen}");
    assert!(!screen.contains("Runs outside tmux"), "{screen}");

    // Enter on a headless agent opens its chat panel rather than refusing or focusing a window.
    let terminals = crate::terminal::tests::terminals(std::path::PathBuf::new());
    assert!(app.open_selected(&terminals).is_none());
    assert!(app.error.is_empty(), "{}", app.error);
    assert!(app.chat_panel_shown());

    // History's live_unplaced recognizes a headless entry (non-empty server "headless", empty pane).
    let entry = vendetta_protocol::history::Entry {
        project: "shop".into(),
        cwd: "/tmp/shop".into(),
        boot: "boot".into(),
        server: "headless".into(),
        managed: true,
        pane: String::new(),
        tmux_session: String::new(),
        provider: "claude".into(),
        pid: 42,
        process_start: "1".into(),
        session_id: "s42".into(),
        session_file: String::new(),
        session_profile_id: None,
        exited: false,
        state: State::Idle,
        activity: None,
        detail: String::new(),
        updated_ms: 1,
        title: "Quiet worker".into(),
        tab: String::new(),
        background: Vec::new(),
        turn: None,
    };
    assert!(live_unplaced(&entry));
}

#[test]
fn app_draw_sends_live_text_once_across_frames_and_tracks_chat_and_focus() {
    let mut frame = crate::chat::tests::fixture("sync.json")[0].clone();
    frame["features"]["live_text"] = serde_json::json!(true);
    for (i, topic) in frame["topics"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        topic["log"] = serde_json::json!({"worker": "w1", "chat": format!("c{i}")});
    }
    let mut view = crate::chat::tests::view(&[frame]);
    view.open_chat("t1");
    let mut app = App::new(Config::default());
    app.chats = Some(view);
    app.chats_shown = true;

    let live_texts = |app: &App| -> Vec<serde_json::Value> {
        app.chats
            .as_ref()
            .unwrap()
            .model
            .outbox
            .iter()
            .filter(|f| f["type"] == "live_text")
            .cloned()
            .collect()
    };

    // Ten frames showing the same chat send one live_text.
    for _ in 0..10 {
        let _ = crate::test_support::screen(140, 30, |f| app.draw(f));
    }
    assert_eq!(
        live_texts(&app),
        [serde_json::json!({"type": "live_text", "topic": "t1"})]
    );

    // Switching to another logged chat sends one live_text for it.
    app.chats.as_mut().unwrap().open_chat("t2");
    let _ = crate::test_support::screen(140, 30, |f| app.draw(f));
    assert_eq!(
        live_texts(&app),
        [
            serde_json::json!({"type": "live_text", "topic": "t1"}),
            serde_json::json!({"type": "live_text", "topic": "t2"}),
        ]
    );

    // Terminal behind another window sends one empty live_text; coming back sends t2 again.
    app.chats.as_mut().unwrap().set_in_front(false);
    let _ = crate::test_support::screen(140, 30, |f| app.draw(f));
    assert_eq!(
        live_texts(&app).last(),
        Some(&serde_json::json!({"type": "live_text"}))
    );
    app.chats.as_mut().unwrap().set_in_front(true);
    let _ = crate::test_support::screen(140, 30, |f| app.draw(f));
    assert_eq!(
        live_texts(&app).last(),
        Some(&serde_json::json!({"type": "live_text", "topic": "t2"}))
    );

    // Closing Chats sends one empty live_text.
    app.chats_shown = false;
    let _ = crate::test_support::screen(140, 30, |f| app.draw(f));
    assert_eq!(
        live_texts(&app).last(),
        Some(&serde_json::json!({"type": "live_text"}))
    );
    assert_eq!(live_texts(&app).len(), 5);
}
