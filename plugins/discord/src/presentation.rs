use super::{
    DashboardAction, DashboardHealth, Rendered, StatusDrawing, StatusEntry, StatusKind,
    discord_components as components,
};
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BTreeMap};

pub(crate) const DASHBOARD_SELECT_ID: &str = "vendetta:dashboard";
const AGENTS_PER_PAGE: usize = 6;
const PROJECTS_PER_PAGE: usize = 25;
const MAX_PAGE: usize = 4095;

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

// "Managed by <manager>", linked to the manager's channel when known.
fn managed_by(entry: &StatusEntry, limit: usize) -> Option<String> {
    let manager = entry.managed_by.as_ref()?;
    let title = text(&manager.title, limit);
    Some(match &manager.url {
        Some(url) => format!("Managed by [{title}]({url})"),
        None => format!("Managed by {title}"),
    })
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
    rendered.payload["_vendetta_status"] = json!(true);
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
        "{} · {}{}\nLast activity {}",
        text(&entry.provider, 80),
        text(project(entry), 160),
        managed_by(entry, 180).map_or(String::new(), |mark| format!("\n{mark}")),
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
    let team = count(StatusKind::TeamWorking);
    let attention = entries.iter().filter(|entry| entry.kind.rank() < 4).count();
    format!(
        "{attention} need attention · {} running{} · {} ready · {} exited\nMonitor {} · Last observed {}{}",
        count(StatusKind::Running),
        if team > 0 {
            format!(" · {team} team working")
        } else {
            String::new()
        },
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
            "running" => matches!(entry.kind, StatusKind::Running | StatusKind::TeamWorking),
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
    if let Some(mark) = managed_by(entry, 64) {
        body.push_str(&format!("\n{mark}"));
    }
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
mod tests;

/// Discord's status cards and dashboard, for the router.
pub(crate) struct Drawing;

impl StatusDrawing for Drawing {
    fn card(&self, entry: &StatusEntry) -> Rendered {
        card(entry)
    }
    fn dashboard(&self, entries: &[StatusEntry], health: &DashboardHealth) -> Vec<Rendered> {
        dashboard(entries, health)
    }
    fn view(
        &self,
        entries: &[StatusEntry],
        health: &DashboardHealth,
        filter: &str,
        page: usize,
    ) -> Rendered {
        dashboard_view(entries, health, filter, page)
    }
    fn inactive_dashboard(&self, first_url: Option<&str>) -> Rendered {
        inactive_dashboard(first_url)
    }
    fn action(&self, data: &str) -> Option<DashboardAction> {
        dashboard_action(data)
    }
}
