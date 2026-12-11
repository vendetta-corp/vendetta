//! Live Activities: what one shows on the iPhone's lock screen and in the
//! Dynamic Island, as a small typed set of elements an agent, a plugin, or
//! messaging's status activity fills in. The JSON is the activity's
//! `content-state` as APNs carries it and the widget decodes it with plain
//! `Codable`: every key is one lowercase word and every time is integer
//! milliseconds, so no key or date strategy is needed. Cases in
//! `fixtures/kit/live.json`, which VendettaKit's `LiveActivityTests` replays.

use serde::{Deserialize, Serialize};
pub use vendetta_app_wire::live::{
    Content, Counter, Progress, ProjectRow, Status, Summary, Timer, Tone, Update, Usage,
};

pub const MAX_TITLE: usize = 40;
pub const MAX_SOURCE: usize = 40;
pub const MAX_SUBTITLE: usize = 60;
pub const MAX_STATUS: usize = 20;
pub const MAX_COUNTER_LABEL: usize = 12;
pub const MAX_COUNTER_VALUE: usize = 8;
pub const MAX_COUNTERS: usize = 3;
pub const MAX_PROGRESS: u32 = 10_000;
pub const MAX_ICON: usize = 64;
/// The encoded content's limit, leaving room for the rest of a 4 KB push.
pub const MAX_BYTES: usize = 2048;
/// Project rows the status activity carries; the rest are `more`.
pub const MAX_PROJECTS: usize = 4;
pub const MAX_PROJECT_NAME: usize = 32;
/// Providers whose usage the status activity carries.
pub const MAX_USAGE: usize = 2;
pub const MAX_USAGE_NAME: usize = 12;
pub const MAX_USAGE_WINDOW: usize = 8;
/// Usage left under this many percent is low: drawn in the attention colour,
/// and crossing it pushes on its own.
pub const USAGE_LOW: u32 = 20;
/// Under this it is critical: the compact island shows it too.
pub const USAGE_CRITICAL: u32 = 10;
/// The furthest a timer may end or have started from now: Apple's 8 hours.
pub const MAX_TIMER_MS: i64 = 8 * 60 * 60 * 1000;

/// One limit as the worker's `agent_info` lists it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Limit {
    pub name: String,
    #[serde(default)]
    pub scope: Option<String>,
    pub used_percent: f64,
    #[serde(default)]
    pub window_minutes: Option<u32>,
    #[serde(default)]
    pub resets_at_ms: Option<i64>,
    /// When its harness last learned it.
    #[serde(default)]
    pub as_of_ms: Option<i64>,
}

/// A limit's window in a few letters, as the Overview's usage strip writes
/// it: "5h", "wk", "day"; its name without a window.
pub fn short_window(limit: &Limit) -> String {
    match limit.window_minutes {
        None | Some(0) => limit.name.clone(),
        Some(10_080) => "wk".into(),
        Some(1440) => "day".into(),
        Some(minutes) if minutes < 60 => format!("{minutes}m"),
        Some(minutes) if minutes < 1440 => format!("{}h", (f64::from(minutes) / 60.0).round()),
        Some(minutes) => format!("{}d", (f64::from(minutes) / 1440.0).round()),
    }
}

/// What a provider shows: its weekly window first, then its 5-hour one,
/// at most [`MAX_USAGE`], of the limits that bind all use (else of all);
/// without those, its shortest windows. The percent is the apps' own,
/// `used_percent` rounded. A status with several providers keeps only each
/// one's first.
pub fn usage(provider_name: &str, limits: &[Limit]) -> Vec<Usage> {
    let unscoped: Vec<&Limit> = limits
        .iter()
        .filter(|limit| limit.scope.is_none())
        .collect();
    let mut pool: Vec<&Limit> = if unscoped.is_empty() {
        limits.iter().collect()
    } else {
        unscoped
    };
    pool.sort_by_key(|limit| {
        (
            limit.window_minutes != Some(10_080),
            limit.window_minutes != Some(300),
            limit.window_minutes.unwrap_or(u32::MAX),
        )
    });
    let mut name: String = provider_name.chars().take(MAX_USAGE_NAME).collect();
    if name.trim().is_empty() {
        name = "Agent".into();
    }
    pool.into_iter()
        .take(MAX_USAGE)
        .map(|limit| {
            let window: String = short_window(limit).chars().take(MAX_USAGE_WINDOW).collect();
            Usage {
                name: name.clone(),
                left: 100 - limit.used_percent.round().clamp(0.0, 100.0) as u32,
                window: if window.trim().is_empty() {
                    "limit".into()
                } else {
                    window
                },
                resets: limit.resets_at_ms,
            }
        })
        .collect()
}

/// How low usage is: 0 at or over [`USAGE_LOW`], 1 under it, 2 under
/// [`USAGE_CRITICAL`].
pub fn usage_band(left: u32) -> u8 {
    if left < USAGE_CRITICAL {
        2
    } else if left < USAGE_LOW {
        1
    } else {
        0
    }
}

/// Which of the two activities: messaging's status or an agent's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Status,
    Agent,
}

/// The activity's fixed attributes, set when it starts: `attributes-type`
/// [`ATTRIBUTES_TYPE`]. `key` names this one activity, so its update token
/// comes back to the server under it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attributes {
    pub kind: Kind,
    pub key: String,
}

/// The Swift `ActivityAttributes` type both kinds use.
pub const ATTRIBUTES_TYPE: &str = "VendettaActivity";

fn text(field: &str, value: &str, limit: usize, empty: bool) -> Result<(), String> {
    if !empty && value.trim().is_empty() {
        return Err(format!("A live activity's {field} is empty"));
    }
    if value.chars().count() > limit {
        return Err(format!(
            "A live activity's {field} is at most {limit} characters"
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!(
            "A live activity's {field} is one line without control characters"
        ));
    }
    Ok(())
}

/// Checks bounds; `now_ms` bounds the timer to the activity's 8 hours.
pub fn validate(content: &Content, now_ms: i64) -> Result<(), String> {
    text("title", &content.title, MAX_TITLE, false)?;
    if let Some(subtitle) = &content.subtitle {
        text("subtitle", subtitle, MAX_SUBTITLE, false)?;
    }
    if let Some(status) = &content.status {
        text("status", &status.text, MAX_STATUS, false)?;
    }
    if let Some(Progress { value, total }) = content.progress
        && (total == 0 || total > MAX_PROGRESS || value > total)
    {
        return Err(format!(
            "A live activity's progress is a value of at most a total from 1 to {MAX_PROGRESS}"
        ));
    }
    if let Some(timer) = content.timer {
        match (timer.ends, timer.starts) {
            (Some(ends), None) if ends <= now_ms + MAX_TIMER_MS => {}
            (None, Some(starts))
                if starts >= now_ms - MAX_TIMER_MS && starts <= now_ms + 60_000 => {}
            _ => {
                return Err(
                    "A live activity's timer either ends or starts, within 8 hours of now".into(),
                );
            }
        }
    }
    if content.counters.len() > MAX_COUNTERS {
        return Err(format!(
            "A live activity shows at most {MAX_COUNTERS} counters"
        ));
    }
    for counter in &content.counters {
        text("counter label", &counter.label, MAX_COUNTER_LABEL, false)?;
        text("counter value", &counter.value, MAX_COUNTER_VALUE, false)?;
    }
    if let Some(icon) = &content.icon
        && (icon.is_empty()
            || icon.len() > MAX_ICON
            || !icon
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'.'))
    {
        return Err("A live activity's icon is an SF Symbol name, like figure.run".into());
    }
    if content.projects.len() > MAX_PROJECTS {
        return Err(format!(
            "A live activity lists at most {MAX_PROJECTS} projects"
        ));
    }
    for row in &content.projects {
        text("project name", &row.name, MAX_PROJECT_NAME, false)?;
        if row.color.is_some_and(|color| color >= 12) {
            return Err("A project's colour is 0 to 11".into());
        }
    }
    if content.usage.len() > MAX_USAGE {
        return Err(format!(
            "A live activity shows at most {MAX_USAGE} providers' usage"
        ));
    }
    for usage in &content.usage {
        text("usage name", &usage.name, MAX_USAGE_NAME, false)?;
        text("usage window", &usage.window, MAX_USAGE_WINDOW, false)?;
        if usage.left > 100 {
            return Err("A provider's usage left is 0 to 100 percent".into());
        }
    }
    if let Some(topic) = &content.topic {
        text("topic", topic, 128, false)?;
    }
    if let Some(source) = &content.source {
        text("source", source, MAX_SOURCE, false)?;
    }
    let bytes = serde_json::to_vec(content).map_or(usize::MAX, |json| json.len());
    if bytes > MAX_BYTES {
        return Err(format!(
            "A live activity's content is at most {MAX_BYTES} bytes encoded"
        ));
    }
    Ok(())
}

/// Applies an update: each field given replaces the one shown; `clear`
/// names fields to remove.
pub fn merge(base: &Content, update: &Update) -> Content {
    let mut next = base.clone();
    if let Some(title) = &update.title {
        next.title = title.clone();
    }
    macro_rules! field {
        ($name:ident) => {
            if update.$name.is_some() {
                next.$name = update.$name.clone();
            }
        };
    }
    field!(subtitle);
    field!(status);
    field!(progress);
    field!(timer);
    field!(icon);
    field!(tone);
    if let Some(counters) = &update.counters {
        next.counters = counters.clone();
    }
    for name in &update.clear {
        match name.as_str() {
            "subtitle" => next.subtitle = None,
            "status" => next.status = None,
            "progress" => next.progress = None,
            "timer" => next.timer = None,
            "counters" => next.counters.clear(),
            "icon" => next.icon = None,
            "tone" => next.tone = None,
            _ => {}
        }
    }
    next
}

/// Field names `Update::clear` takes.
pub const CLEARABLE: &[&str] = &[
    "subtitle", "status", "progress", "timer", "counters", "icon", "tone",
];
