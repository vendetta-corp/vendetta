use super::Rendered;
use serde_json::json;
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

    fn short_label(self) -> &'static str {
        match self {
            Self::Approval => "Approval required",
            Self::Question => "Question pending",
            Self::Blocked => "Blocked",
            Self::Running => "Running",
            Self::Ready => "Ready",
            Self::Unknown => "Unknown",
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
    pub title: String,
    pub provider: String,
    pub kind: StatusKind,
    pub updated_ms: i64,
    pub channel_url: String,
    pub latest_url: Option<String>,
    pub control_token: Option<String>,
    pub can_stop: bool,
}

// Limit after escaping, without splitting an escape or UTF-16 surrogate pair.
fn text(value: &str, limit: usize) -> String {
    let mut result = String::new();
    let mut units = 0;
    for ch in value.chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        let escape = matches!(
            ch,
            '\\' | '*' | '_' | '~' | '`' | '[' | ']' | '(' | ')' | '<' | '>' | '|' | '#'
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

pub(crate) fn card(entry: &StatusEntry) -> Rendered {
    let title = if entry.title.trim().is_empty() {
        &entry.provider
    } else {
        &entry.title
    };
    let mut buttons = vec![json!({
        "type": 2, "style": 5,
        "label": if entry.latest_url.is_some() { "Open latest reply" } else { "Open channel" },
        "url": entry.latest_url.as_ref().unwrap_or(&entry.channel_url),
    })];
    if let Some(token) = &entry.control_token {
        buttons.push(
            json!({"type":2,"style":2,"label":"Refresh","custom_id":format!("s:{token}:refresh")}),
        );
        buttons.push(
            json!({"type":2,"style":4,"label":"Stop","custom_id":format!("s:{token}:stop"),
            "disabled": !entry.can_stop || entry.kind != StatusKind::Running}),
        );
    }
    let activity = if entry.updated_ms > 0 {
        format!("<t:{}:R>", entry.updated_ms / 1000)
    } else {
        "Not observed".into()
    };
    Rendered {
        payload: json!({
            "_muxscope_status": true,
            "content": "Agent status",
            "embeds": [{
                "title": text(title, 256),
                "color": entry.kind.color(),
                "fields": [
                    {"name":"Status","value":entry.kind.label(),"inline":false},
                    {"name":"Provider","value":text(&entry.provider,128),"inline":true},
                    {"name":"Project","value":text(if entry.project.is_empty() { "Unassigned" } else { &entry.project },256),"inline":true},
                    {"name":"Last activity","value":activity,"inline":true}
                ],
                "footer": {"text":"Muxscope agent status"}
            }],
            "components": [{"type":1,"components":buttons}]
        }),
    }
}

pub(crate) fn dashboard(entries: &[StatusEntry]) -> Vec<Rendered> {
    let mut groups: BTreeMap<(usize, &str), Vec<&StatusEntry>> = BTreeMap::new();
    for entry in entries {
        let section = match entry.kind {
            StatusKind::Running => 1,
            StatusKind::Ready => 2,
            StatusKind::Exited => 3,
            _ => 0,
        };
        groups
            .entry((
                section,
                if entry.project.is_empty() {
                    "Unassigned"
                } else {
                    &entry.project
                },
            ))
            .or_default()
            .push(entry);
    }
    let mut pages = Vec::new();
    let mut description = String::new();
    for ((section, project), mut entries) in groups {
        entries.sort_by_key(|entry| {
            (
                entry.kind.rank(),
                Reverse(entry.updated_ms),
                entry.title.as_str(),
                entry.channel_url.as_str(),
            )
        });
        let heading = format!(
            "**{} · {}**\n",
            ["Needs attention", "Running", "Ready", "Exited"][section],
            text(project, 160)
        );
        let mut needs_heading = true;
        for entry in entries {
            let title = if entry.title.trim().is_empty() {
                &entry.provider
            } else {
                &entry.title
            };
            let line = format!(
                "• **{}** · [{}]({}) · {}\n",
                entry.kind.short_label(),
                text(title, 100),
                entry.channel_url,
                text(&entry.provider, 32)
            );
            let extra = line.encode_utf16().count()
                + if needs_heading {
                    heading.encode_utf16().count() + 1
                } else {
                    0
                };
            if !description.is_empty() && description.encode_utf16().count() + extra > 3800 {
                pages.push(description);
                description = String::new();
                needs_heading = true;
            }
            if needs_heading {
                if !description.is_empty() {
                    description.push('\n');
                }
                description.push_str(&heading);
                needs_heading = false;
            }
            description.push_str(&line);
        }
    }
    if !description.is_empty() {
        pages.push(description);
    }
    if pages.is_empty() {
        pages.push(
            "No tracked conversations. New agent conversations will appear here automatically."
                .into(),
        );
    }
    let count = pages.len();
    let attention = entries.iter().filter(|entry| entry.kind.rank() < 4).count();
    let running = entries
        .iter()
        .filter(|entry| entry.kind == StatusKind::Running)
        .count();
    let ready = entries
        .iter()
        .filter(|entry| entry.kind == StatusKind::Ready)
        .count();
    pages.into_iter().enumerate().map(|(index, description)| Rendered { payload: json!({
        "_muxscope_status": true,
        "content": format!("Agent dashboard · {} conversations · {attention} need attention · {running} running · {ready} ready", entries.len()),
        "embeds": [{"title":format!("Projects · page {} of {count}",index+1),"description":description,"color":0x747f8d,
            "footer":{"text":"Muxscope agent dashboard"}}],
        "components": []
    }) }).collect()
}

pub(crate) fn inactive_dashboard(first_url: Option<&str>) -> Rendered {
    let description = first_url.map_or_else(
        || {
            "This page is no longer needed. Current agents appear on the active dashboard pages."
                .into()
        },
        |url| format!("This page is no longer needed. [Open the current agent dashboard]({url})."),
    );
    Rendered {
        payload: json!({
            "_muxscope_status": true,
            "content": "Agent dashboard · inactive page",
            "embeds": [{"title":"Inactive dashboard page","description":description,"color":0x747f8d,
                "footer":{"text":"Muxscope agent dashboard"}}],
            "components": []
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(project: &str, title: &str, kind: StatusKind, id: usize) -> StatusEntry {
        StatusEntry {
            project: project.into(),
            title: title.into(),
            provider: "omp".into(),
            kind,
            updated_ms: 1_700_000_000_000,
            channel_url: format!("https://discord.com/channels/100/{id}"),
            latest_url: None,
            control_token: Some("0123456789abcdef0123456789abcdef".into()),
            can_stop: true,
        }
    }

    #[test]
    fn dashboard_prioritizes_attention_groups_and_preserves_every_channel_across_pages() {
        let mut entries = vec![
            entry("a-ready", "ready", StatusKind::Ready, 1000),
            entry("b-running", "running", StatusKind::Running, 1001),
            entry("z-attention", "approval", StatusKind::Approval, 1002),
        ];
        for id in 1003..1200 {
            entries.push(entry(
                "z-attention",
                &"Long title * [ ] 𝄞".repeat(20),
                StatusKind::Ready,
                id,
            ));
        }
        let pages = dashboard(&entries);
        let all = pages
            .iter()
            .map(|page| page.payload["embeds"][0]["description"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            all.find(&entries[2].channel_url).unwrap() < all.find(&entries[1].channel_url).unwrap()
        );
        for entry in entries
            .iter()
            .filter(|entry| entry.kind == StatusKind::Ready)
        {
            assert!(
                all.find(&entries[1].channel_url).unwrap() < all.find(&entry.channel_url).unwrap()
            );
        }
        for entry in &entries {
            assert_eq!(all.matches(&format!("]({})", entry.channel_url)).count(), 1);
        }
        for page in pages {
            assert!(
                page.payload["embeds"][0]["description"]
                    .as_str()
                    .unwrap()
                    .encode_utf16()
                    .count()
                    <= 4096
            );
        }
    }

    #[test]
    fn only_a_verified_running_card_offers_stop_and_latest_reply_uses_exact_receipt() {
        let mut view = entry("project", "Title", StatusKind::Question, 300);
        view.latest_url = Some("https://discord.com/channels/100/300/400".into());
        let rendered = card(&view);
        assert_eq!(
            rendered.payload["components"][0]["components"][0]["url"],
            view.latest_url.unwrap()
        );
        assert_eq!(
            rendered.payload["components"][0]["components"][2]["disabled"],
            true
        );
        view.kind = StatusKind::Running;
        view.latest_url = None;
        assert_eq!(
            card(&view).payload["components"][0]["components"][2]["disabled"],
            false
        );
        view.can_stop = false;
        assert_eq!(
            card(&view).payload["components"][0]["components"][2]["disabled"],
            true
        );
    }

    #[test]
    fn metadata_cannot_inject_dashboard_links_or_split_escapes() {
        let entry = entry(
            "project\n**",
            "[click](https://example.invalid)\\",
            StatusKind::Unknown,
            300,
        );
        let rendered = dashboard(&[entry]);
        let description = rendered[0].payload["embeds"][0]["description"]
            .as_str()
            .unwrap();
        assert!(description.contains("\\[click\\]\\(https://example.invalid\\)\\\\"));
        assert!(!description.contains("project\n"));
        assert_eq!(text("a\\", 2), "a");
        assert_eq!(text("𝄞", 1), "");
    }
}
