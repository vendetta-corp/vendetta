use super::{Rendered, discord_components as components};
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BTreeMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusKind {
    Approval,
    Question,
    Blocked,
    Running,
    Ready,
    Unknown,
    Exited,
}

impl StatusKind {
    fn rank(self) -> u8 {
        match self {
            Self::Blocked => 0,
            Self::Approval => 1,
            Self::Question => 2,
            Self::Unknown => 3,
            Self::Running => 4,
            Self::Ready => 5,
            Self::Exited => 6,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Approval => "Approval required — resolve locally",
            Self::Question => "Question awaiting an answer",
            Self::Blocked => "Routing blocked — inspect agent",
            Self::Running => "Running",
            Self::Ready => "Ready",
            Self::Unknown => "Unknown — status not verified",
            Self::Exited => "Exited",
        }
    }

    fn color(self) -> u32 {
        match self {
            Self::Approval | Self::Question | Self::Blocked => 0xd99a21,
            Self::Running => 0x3b82f6,
            Self::Ready => 0x2e8b57,
            Self::Unknown | Self::Exited => 0x747f8d,
        }
    }
}

#[derive(Clone)]
pub(crate) struct StatusEntry {
    pub project: String,
    pub project_id: Option<String>,
    pub title: String,
    pub provider: String,
    pub kind: StatusKind,
    pub detail: Option<String>,
    pub updated_ms: i64,
    pub channel_url: String,
    pub latest_url: Option<String>,
    pub control_token: Option<String>,
    pub can_stop: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct DashboardHealth {
    pub observed_ms: i64,
    pub available: bool,
}

pub(crate) const DASHBOARD_SELECT_ID: &str = "muxscope:dashboard";
const AGENTS_PER_PAGE: usize = 6;
const PROJECTS_PER_PAGE: usize = 25;
const MAX_PAGE: usize = 4095;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DashboardAction {
    Refresh,
    View { filter: String, page: usize },
}

fn snowflake(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && !value.starts_with('0')
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<u64>().is_ok_and(|number| number > 0)
}

fn valid_filter(filter: &str) -> bool {
    matches!(
        filter,
        "all" | "attention" | "running" | "ready" | "exited" | "projects" | "unassigned"
    ) || filter.strip_prefix('p').is_some_and(snowflake)
}

pub(crate) fn dashboard_action(value: &str) -> Option<DashboardAction> {
    if value == "d:refresh" {
        return Some(DashboardAction::Refresh);
    }
    let (filter, page) = value.strip_prefix("d:view:")?.split_once(':')?;
    if !valid_filter(filter) || page.is_empty() || !page.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let page = page.parse::<usize>().ok()?;
    (page <= MAX_PAGE).then(|| DashboardAction::View {
        filter: filter.into(),
        page,
    })
}

// Bound after escaping, without splitting an escape or UTF-16 surrogate pair.
// Flatten controls and bidi overrides: metadata must never become panel structure.
fn text(value: &str, limit: usize) -> String {
    let mut result = String::new();
    let mut units = 0;
    for ch in value.chars() {
        let ch =
            if ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                ' '
            } else {
                ch
            };
        let escape = matches!(
            ch,
            '\\' | '*' | '_' | '~' | '`' | '[' | ']' | '<' | '>' | '|'
        );
        let width = ch.len_utf16() + usize::from(escape);
        if units + width > limit {
            break;
        }
        if escape {
            result.push('\\');
        }
        result.push(ch);
        units += width;
    }
    result
}

fn literal_label(value: &str) -> String {
    let mut units = 0;
    value
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                ' '
            } else {
                ch
            }
        })
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= 64
        })
        .collect()
}

fn title(entry: &StatusEntry) -> &str {
    if entry.title.trim().is_empty() {
        &entry.provider
    } else {
        &entry.title
    }
}

fn project(entry: &StatusEntry) -> &str {
    if entry.project.trim().is_empty() {
        "Unassigned"
    } else {
        &entry.project
    }
}

fn observed(ms: i64) -> String {
    if ms > 0 {
        format!("<t:{}:R>", ms / 60_000 * 60)
    } else {
        "not observed".into()
    }
}

fn link(label: &str, url: &str) -> Value {
    json!({"type":2,"style":5,"label":label,"url":url})
}

fn button(label: &str, filter: &str, page: usize) -> Value {
    json!({"type":2,"style":2,"label":label,"custom_id":format!("d:view:{filter}:{page}")})
}

fn row(buttons: Vec<Value>) -> Value {
    json!({"type":1,"components":buttons})
}

fn panel(mut children: Vec<Value>, accent: Option<u32>, marker: &str) -> Rendered {
    children.push(components::text(marker));
    let mut rendered = components::message(vec![components::container(children, accent)]);
    rendered.payload["_muxscope_status"] = json!(true);
    rendered
}

pub(crate) fn card(entry: &StatusEntry) -> Rendered {
    let mut children = vec![json!({
        "type":9,
        "components":[components::text(format!("## {}\n**{}**", text(title(entry), 180), entry.kind.label()))],
        "accessory":link("Open", &entry.channel_url),
    })];
    if let Some(detail) = entry
        .detail
        .as_deref()
        .filter(|detail| !detail.trim().is_empty())
    {
        children.push(components::text(text(detail, 500)));
    }
    children.push(components::text(format!(
        "{} · {}\nLast activity {}",
        text(&entry.provider, 80),
        text(project(entry), 160),
        observed(entry.updated_ms)
    )));
    let mut buttons = Vec::new();
    if let Some(url) = &entry.latest_url {
        buttons.push(link("Latest reply", url));
    }
    if let Some(token) = &entry.control_token {
        buttons.push(
            json!({"type":2,"style":2,"label":"Refresh","custom_id":format!("s:{token}:refresh")}),
        );
        buttons.push(json!({"type":2,"style":4,"label":"Stop","custom_id":format!("s:{token}:stop"),"disabled":!entry.can_stop || entry.kind != StatusKind::Running}));
    }
    if !buttons.is_empty() {
        children.push(row(buttons));
    }
    panel(children, Some(entry.kind.color()), components::AGENT_MARKER)
}

fn summary(entries: &[StatusEntry], health: &DashboardHealth) -> String {
    let count = |kind| entries.iter().filter(|entry| entry.kind == kind).count();
    let attention = entries.iter().filter(|entry| entry.kind.rank() < 4).count();
    format!(
        "{attention} need attention · {} running · {} ready · {} exited\nMonitor {} · Last observed {}{}",
        count(StatusKind::Running),
        count(StatusKind::Ready),
        count(StatusKind::Exited),
        if health.available {
            "available"
        } else {
            "unavailable"
        },
        observed(health.observed_ms),
        if health.available {
            ""
        } else {
            "\nDiscovery failed; shown states may be stale."
        }
    )
}

fn filter_controls(current: &str) -> Vec<Value> {
    let filters = [
        ("All", "all"),
        ("Needs attention", "attention"),
        ("Running", "running"),
        ("Ready", "ready"),
        ("Exited", "exited"),
    ];
    let statuses = filters
        .into_iter()
        .filter(|(_, filter)| *filter != current)
        .map(|(label, filter)| button(label, filter, 0))
        .collect();
    let mut browse: Vec<_> = [("Projects", "projects"), ("Unassigned", "unassigned")]
        .into_iter()
        .filter(|(_, filter)| *filter != current)
        .map(|(label, filter)| button(label, filter, 0))
        .collect();
    browse.push(json!({"type":2,"style":2,"label":"Refresh","custom_id":"d:refresh"}));
    vec![row(statuses), row(browse)]
}

fn sorted<'a>(entries: &'a [StatusEntry], filter: &str) -> Vec<&'a StatusEntry> {
    let mut result: Vec<_> = entries
        .iter()
        .filter(|entry| match filter {
            "overview" => entry.kind.rank() <= 4,
            "all" => true,
            "attention" => entry.kind.rank() < 4,
            "running" => entry.kind == StatusKind::Running,
            "ready" => entry.kind == StatusKind::Ready,
            "exited" => entry.kind == StatusKind::Exited,
            "unassigned" => entry.project_id.is_none(),
            _ => filter
                .strip_prefix('p')
                .is_some_and(|id| entry.project_id.as_deref() == Some(id)),
        })
        .collect();
    result.sort_by_key(|entry| {
        (
            entry.kind.rank(),
            Reverse(entry.updated_ms),
            entry.project.as_str(),
            entry.title.as_str(),
            entry.channel_url.as_str(),
        )
    });
    result
}

fn agent_section(entry: &StatusEntry) -> Value {
    // Six sections stay below the aggregate 4000 UTF-16 budget, including
    // headers/navigation. URLs are exact internal Discord receipts, not titles.
    let mut body = format!(
        "**{}** · {}\n{} · {}",
        text(title(entry), 100),
        entry.kind.label(),
        text(project(entry), 64),
        text(&entry.provider, 24)
    );
    if let Some(detail) = entry
        .detail
        .as_deref()
        .filter(|detail| !detail.trim().is_empty())
    {
        body.push_str(&format!("\n{}", text(detail, 100)));
    }
    body.push_str(&format!("\nLast activity {}", observed(entry.updated_ms)));
    if let Some(url) = &entry.latest_url {
        body.push_str(&format!("\n[Latest reply]({url})"));
    }
    json!({"type":9,"components":[components::text(body)],"accessory":link("Open", &entry.channel_url)})
}

fn pagination(filter: &str, page: usize, pages: usize) -> Option<Value> {
    let mut buttons = Vec::new();
    if page > 0 {
        buttons.push(button("Previous", filter, page - 1));
    }
    if page + 1 < pages && page < MAX_PAGE {
        buttons.push(button("Next", filter, page + 1));
    }
    (!buttons.is_empty()).then(|| row(buttons))
}

pub(crate) fn dashboard(entries: &[StatusEntry], health: &DashboardHealth) -> Vec<Rendered> {
    let focused = sorted(entries, "overview");
    let mut children = vec![components::text(format!(
        "## Control\n{}",
        summary(entries, health)
    ))];
    children.extend(
        focused
            .iter()
            .take(AGENTS_PER_PAGE)
            .map(|entry| agent_section(entry)),
    );
    if focused.is_empty() {
        children.push(components::text("No agents need attention or are running. Browse Ready, Exited, or All for other conversations."));
    } else if focused.len() > AGENTS_PER_PAGE {
        children.push(components::text(format!("Showing {AGENTS_PER_PAGE} of {} attention/running agents. Browse Needs attention or Running to see every agent.", focused.len())));
    }
    children.extend(filter_controls(""));
    vec![panel(children, None, components::DASHBOARD_MARKER)]
}

pub(crate) fn dashboard_view(
    entries: &[StatusEntry],
    health: &DashboardHealth,
    filter: &str,
    page: usize,
) -> Rendered {
    if !valid_filter(filter) || page > MAX_PAGE {
        return panel(
            vec![components::text(
                "## Dashboard view unavailable\nChoose a current dashboard filter.",
            )],
            None,
            components::VIEW_MARKER,
        );
    }
    let mut children = vec![components::text(format!(
        "## Dashboard view\n{}",
        summary(entries, health)
    ))];
    if filter == "projects" {
        let mut projects = BTreeMap::new();
        for entry in entries {
            if let Some(id) = entry.project_id.as_deref().filter(|id| snowflake(id)) {
                projects.entry(id).or_insert_with(|| project(entry));
            }
        }
        let pages = projects.len().div_ceil(PROJECTS_PER_PAGE).max(1);
        let page = page.min(pages - 1);
        children.push(components::text(format!(
            "### Projects · page {} of {pages}\nChoose a project to open its private agent view.",
            page + 1
        )));
        let options: Vec<_> = projects
            .iter()
            .skip(page * PROJECTS_PER_PAGE)
            .take(PROJECTS_PER_PAGE)
            .map(
                |(id, name)| json!({"label":literal_label(name),"value":format!("d:view:p{id}:0")}),
            )
            .collect();
        if options.is_empty() {
            children.push(components::text(
                "No assigned projects. Browse Unassigned for uncategorized conversations.",
            ));
        } else {
            children.push(row(vec![json!({"type":3,"custom_id":DASHBOARD_SELECT_ID,"placeholder":"Choose a project","min_values":1,"max_values":1,"options":options})]));
        }
        if let Some(navigation) = pagination(filter, page, pages) {
            children.push(navigation);
        }
    } else {
        let matching = sorted(entries, filter);
        let pages = matching.len().div_ceil(AGENTS_PER_PAGE).max(1);
        let page = page.min(pages - 1);
        let label = match filter {
            "all" => "All agents",
            "attention" => "Needs attention",
            "running" => "Running",
            "ready" => "Ready",
            "exited" => "Exited",
            "unassigned" => "Unassigned",
            _ => matching.first().map_or("Project", |entry| project(entry)),
        };
        children.push(components::text(format!(
            "### {} · page {} of {pages}\n{} conversations",
            text(label, 100),
            page + 1,
            matching.len()
        )));
        children.extend(
            matching
                .iter()
                .skip(page * AGENTS_PER_PAGE)
                .take(AGENTS_PER_PAGE)
                .map(|entry| agent_section(entry)),
        );
        if matching.is_empty() {
            children.push(components::text("No conversations match this filter."));
        }
        if let Some(navigation) = pagination(filter, page, pages) {
            children.push(navigation);
        }
    }
    children.extend(filter_controls(filter));
    panel(children, None, components::VIEW_MARKER)
}

pub(crate) fn inactive_dashboard(first_url: Option<&str>) -> Rendered {
    let mut children = vec![components::text(
        "## Inactive dashboard page\nThis retained page is no longer needed. Use the current dashboard for live counts and filters.",
    )];
    if let Some(url) = first_url {
        children.push(row(vec![link("Open current dashboard", url)]));
    }
    panel(children, None, components::INACTIVE_MARKER)
}

#[cfg(test)]
mod tests {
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
        assert_eq!(rendered.payload["_muxscope_status"], true);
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
            ("running", 1),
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
                assert!(
                    ids(&rendered).contains(&"s:0123456789abcdef0123456789abcdef:refresh".into())
                );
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
        agent.detail = Some("<@123>\n-# Muxscope · Question".into());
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
        assert!(!content.contains("\n-# Muxscope · Question"));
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
}
