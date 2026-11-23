use super::*;

const HEALTH: DashboardHealth = DashboardHealth {
    observed_ms: 1_700_000_000_000,
    available: true,
};

fn entry(project: &str, title: &str, kind: StatusKind, id: usize) -> StatusEntry {
    StatusEntry {
        project: project.into(),
        project_id: Some("200".into()),
        title: title.into(),
        provider: "omp".into(),
        kind,
        detail: None,
        updated_ms: 1_700_000_000_000,
        channel_url: format!("https://discord.com/channels/100/{id}"),
        latest_url: None,
        control_token: Some("0123456789abcdef0123456789abcdef".into()),
        can_stop: true,
        managed_by: None,
    }
}

fn nodes(value: &Value) -> Vec<&Value> {
    let mut result = Vec::new();
    if value.get("type").is_some() {
        result.push(value);
    }
    if let Some(children) = value.get("components").and_then(Value::as_array) {
        for child in children {
            result.extend(nodes(child));
        }
    }
    if let Some(accessory) = value.get("accessory") {
        result.extend(nodes(accessory));
    }
    result
}

fn visible(rendered: &Rendered) -> String {
    nodes(&rendered.payload)
        .iter()
        .filter_map(|node| node.get("content").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

fn urls(rendered: &Rendered) -> Vec<String> {
    nodes(&rendered.payload)
        .iter()
        .filter_map(|node| node.get("url").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

fn ids(rendered: &Rendered) -> Vec<String> {
    nodes(&rendered.payload)
        .iter()
        .filter_map(|node| {
            node.get("custom_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

fn assert_budget(rendered: &Rendered, marker: &str) {
    let nodes = nodes(&rendered.payload);
    assert!(nodes.len() <= 40);
    let text: Vec<_> = nodes
        .iter()
        .filter_map(|node| node.get("content").and_then(Value::as_str))
        .collect();
    assert!(
        text.iter()
            .map(|text| text.encode_utf16().count())
            .sum::<usize>()
            <= components::MAX_TEXT_UNITS
    );
    assert_eq!(text.last().copied(), Some(marker));
    assert!(rendered.payload.get("content").is_none());
    assert!(rendered.payload.get("embeds").is_none());
    assert_eq!(rendered.payload["_vendetta_status"], true);
    assert_ne!(
        rendered.payload["flags"].as_u64().unwrap() & components::FLAG,
        0
    );
    let control_ids = ids(rendered);
    let unique: std::collections::BTreeSet<_> = control_ids.iter().collect();
    assert_eq!(
        unique.len(),
        control_ids.len(),
        "Discord custom IDs must be unique"
    );
    for node in nodes {
        if node["type"] == 1 {
            assert!(node["components"].as_array().unwrap().len() <= 5);
        }
        if node["type"] == 3 {
            assert!(node["options"].as_array().unwrap().len() <= 25);
        }
    }
}

#[test]
fn overview_prioritizes_attention_and_views_preserve_every_entry() {
    let mut entries: Vec<_> = (1000..1041)
        .map(|id| entry("project", &format!("Agent {id}"), StatusKind::Ready, id))
        .collect();
    entries[0].kind = StatusKind::Running;
    entries[1].kind = StatusKind::Approval;
    let overview = dashboard(&entries, &HEALTH);
    assert_eq!(overview.len(), 1);
    assert_eq!(
        urls(&overview[0]),
        vec![
            entries[1].channel_url.clone(),
            entries[0].channel_url.clone()
        ]
    );
    assert!(ids(&overview[0]).contains(&"d:view:ready:0".into()));
    let mut visited = Vec::new();
    for page in 0..entries.len().div_ceil(AGENTS_PER_PAGE) {
        let view = dashboard_view(&entries, &HEALTH, "all", page);
        visited.extend(urls(&view));
        assert_budget(&view, components::VIEW_MARKER);
        assert_eq!(
            urls(&dashboard_view(&entries, &HEALTH, "p200", page)),
            urls(&view)
        );
        if page > 0 {
            assert!(ids(&view).contains(&format!("d:view:all:{}", page - 1)));
        }
    }
    for entry in &entries {
        assert_eq!(
            visited
                .iter()
                .filter(|url| **url == entry.channel_url)
                .count(),
            1
        );
    }
    assert_budget(&overview[0], components::DASHBOARD_MARKER);
    assert_eq!(
        urls(&dashboard_view(&entries, &HEALTH, "all", 4095)),
        urls(&dashboard_view(&entries, &HEALTH, "all", 6))
    );
}

#[test]
fn project_choices_and_agent_pages_are_all_reachable() {
    let mut entries: Vec<_> = (1..=57)
        .map(|id| {
            let mut agent = entry("Same project name", "Agent", StatusKind::Running, id);
            agent.project_id = Some(id.to_string());
            agent
        })
        .collect();
    let mut choices = Vec::new();
    for page in 0..3 {
        let view = dashboard_view(&entries, &HEALTH, "projects", page);
        for node in nodes(&view.payload) {
            if let Some(options) = node.get("options").and_then(Value::as_array) {
                assert_eq!(node["custom_id"], DASHBOARD_SELECT_ID);
                choices.extend(
                    options
                        .iter()
                        .map(|option| option["value"].as_str().unwrap().to_owned()),
                );
            }
        }
        if page < 2 {
            assert!(ids(&view).contains(&format!("d:view:projects:{}", page + 1)));
        }
        assert_budget(&view, components::VIEW_MARKER);
    }
    for agent in &entries {
        let id = agent.project_id.as_ref().unwrap();
        assert_eq!(
            choices
                .iter()
                .filter(|choice| **choice == format!("d:view:p{id}:0"))
                .count(),
            1
        );
        assert_eq!(
            urls(&dashboard_view(&entries, &HEALTH, &format!("p{id}"), 0)),
            vec![agent.channel_url.clone()]
        );
    }
    entries[0].project_id = None;
    assert_eq!(
        urls(&dashboard_view(&entries, &HEALTH, "unassigned", 0)),
        vec![entries[0].channel_url.clone()]
    );
    assert!(urls(&dashboard_view(&entries, &HEALTH, "p999", 0)).is_empty());
}

#[test]
fn filters_distinguish_attention_reasons_and_health_failure() {
    let kinds = [
        StatusKind::Approval,
        StatusKind::Question,
        StatusKind::Blocked,
        StatusKind::Unknown,
        StatusKind::Running,
        StatusKind::TeamWorking,
        StatusKind::Ready,
        StatusKind::Exited,
    ];
    let entries: Vec<_> = kinds
        .iter()
        .enumerate()
        .map(|(id, kind)| {
            let mut agent = entry("Project", "Agent", *kind, id + 1);
            agent.detail = Some(format!("Reason {id}"));
            agent
        })
        .collect();
    for (filter, expected) in [
        ("attention", 4),
        ("running", 2),
        ("ready", 1),
        ("exited", 1),
    ] {
        assert_eq!(
            urls(&dashboard_view(&entries, &HEALTH, filter, 0)).len(),
            expected
        );
    }
    let attention = visible(&dashboard_view(&entries, &HEALTH, "attention", 0));
    for id in 0..4 {
        assert!(attention.contains(&format!("Reason {id}")));
    }
    let failed = DashboardHealth {
        available: false,
        ..HEALTH
    };
    let overview = dashboard(&entries, &failed);
    assert!(visible(&overview[0]).contains("Monitor unavailable"));
    assert!(visible(&overview[0]).contains("may be stale"));
    let never = DashboardHealth {
        available: false,
        observed_ms: 0,
    };
    assert!(visible(&dashboard(&[], &never)[0]).contains("Last observed not observed"));
}

#[test]
fn only_verified_running_cards_enable_exact_stop_and_keep_both_links() {
    let mut agent = entry("Project", "Title", StatusKind::Running, 300);
    agent.latest_url = Some("https://discord.com/channels/100/300/400".into());
    for kind in [
        StatusKind::Approval,
        StatusKind::Question,
        StatusKind::Blocked,
        StatusKind::Unknown,
        StatusKind::TeamWorking,
        StatusKind::Ready,
        StatusKind::Exited,
        StatusKind::Running,
    ] {
        agent.kind = kind;
        for can_stop in [false, true] {
            agent.can_stop = can_stop;
            let rendered = card(&agent);
            assert_eq!(
                urls(&rendered),
                vec![agent.channel_url.clone(), agent.latest_url.clone().unwrap()]
            );
            let stop = nodes(&rendered.payload)
                .into_iter()
                .find(|node| node["custom_id"] == "s:0123456789abcdef0123456789abcdef:stop")
                .unwrap();
            assert_eq!(stop["disabled"], !(can_stop && kind == StatusKind::Running));
            assert!(ids(&rendered).contains(&"s:0123456789abcdef0123456789abcdef:refresh".into()));
            assert_budget(&rendered, components::AGENT_MARKER);
        }
    }
    agent.control_token = None;
    assert!(ids(&card(&agent)).is_empty());
}

#[test]
fn malicious_metadata_stays_literal_and_extreme_metadata_fits_native_budgets() {
    let mut agent = entry(
        "project\n**",
        "[click](https://evil.invalid)\\ @everyone\n# fake",
        StatusKind::Unknown,
        300,
    );
    agent.detail = Some("<@123>\n-# Vendetta · Question".into());
    let rendered = card(&agent);
    let content = visible(&rendered);
    let events: Vec<_> = pulldown_cmark::Parser::new(&content).collect();
    assert!(!events.iter().any(|event| matches!(
        event,
        pulldown_cmark::Event::Start(
            pulldown_cmark::Tag::Link { .. } | pulldown_cmark::Tag::Image { .. }
        )
    )));
    let literal: String = events
        .iter()
        .filter_map(|event| match event {
            pulldown_cmark::Event::Text(text) => Some(text.as_ref()),
            _ => None,
        })
        .collect();
    assert!(literal.contains("[click](https://evil.invalid)\\ @everyone # fake"));
    assert!(!content.contains("\n# fake"));
    assert!(!content.contains("\n-# Vendetta · Question"));
    assert_eq!(urls(&rendered), vec![agent.channel_url.clone()]);
    assert_eq!(text("a\\", 2), "a");
    assert_eq!(text("𝄞", 1), "");
    let mut labeled = agent.clone();
    labeled.project = "project-name.v2 * literal [label]".into();
    let projects = dashboard_view(&[labeled], &HEALTH, "projects", 0);
    let selector = nodes(&projects.payload)
        .into_iter()
        .find(|node| node["type"] == 3)
        .unwrap();
    assert_eq!(
        selector["options"][0]["label"],
        "project-name.v2 * literal [label]"
    );
    agent.title = "*𝄞\\".repeat(4000);
    agent.project = agent.title.clone();
    agent.provider = agent.title.clone();
    agent.detail = Some(agent.title.clone());
    agent.latest_url = Some("https://discord.com/channels/18446744073709551615/18446744073709551615/18446744073709551615".into());
    agent.managed_by = Some(crate::ManagedBy {
        title: agent.title.clone(),
        url: Some("https://discord.com/channels/18446744073709551615/18446744073709551615".into()),
    });
    let entries = vec![agent.clone(); 7];
    assert_budget(&card(&agent), components::AGENT_MARKER);
    assert_budget(
        &dashboard(&entries, &HEALTH)[0],
        components::DASHBOARD_MARKER,
    );
    assert_budget(
        &dashboard_view(&entries, &HEALTH, "all", 0),
        components::VIEW_MARKER,
    );
    assert_budget(
        &inactive_dashboard(Some(&agent.channel_url)),
        components::INACTIVE_MARKER,
    );
}

#[test]
fn action_parser_accepts_only_read_only_contract_actions() {
    assert_eq!(
        dashboard_action("d:refresh"),
        Some(DashboardAction::Refresh)
    );
    for filter in [
        "all",
        "attention",
        "running",
        "ready",
        "exited",
        "projects",
        "unassigned",
        "p18446744073709551615",
    ] {
        assert_eq!(
            dashboard_action(&format!("d:view:{filter}:4095")),
            Some(DashboardAction::View {
                filter: filter.into(),
                page: 4095
            })
        );
    }
    for invalid in [
        "d:stop",
        "d:refresh:0",
        "d:view:all:4096",
        "d:view:all:-1",
        "d:view:all:+1",
        "d:view:all:",
        "d:view:all:0:stop",
        "d:view:p0:0",
        "d:view:p18446744073709551616:0",
        "d:view:unknown:0",
        "d:view:p+1:0",
    ] {
        assert_eq!(dashboard_action(invalid), None, "{invalid}");
    }
    assert!(ids(&dashboard_view(&[], &HEALTH, "all", usize::MAX)).is_empty());
}

#[test]
fn a_manager_whose_team_works_reads_team_working_and_counts_apart() {
    let entries = [
        entry("Project", "Manager", StatusKind::TeamWorking, 1),
        entry("Project", "Member", StatusKind::Running, 2),
    ];
    assert!(visible(&card(&entries[0])).contains("**Team working**"));
    let overview = visible(&dashboard(&entries, &HEALTH)[0]);
    assert!(
        overview.contains("0 need attention · 1 running · 1 team working · 0 ready"),
        "{overview}"
    );
    let quiet = visible(&dashboard(&entries[1..], &HEALTH)[0]);
    assert!(!quiet.contains("team working"), "{quiet}");
}
