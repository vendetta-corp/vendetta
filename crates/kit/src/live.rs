//! Live Activities: what one shows on the iPhone's lock screen and in the
//! Dynamic Island, as a small typed set of elements an agent, a plugin, or
//! messaging's status activity fills in. The JSON is the activity's
//! `content-state` as APNs carries it and the widget decodes it with plain
//! `Codable`: every key is one lowercase word and every time is integer
//! milliseconds, so no key or date strategy is needed. Cases in
//! `fixtures/kit/live.json`, which MuxscopeKit's `LiveActivityTests` replays.

use serde::{Deserialize, Serialize};

pub const MAX_TITLE: usize = 40;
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
/// The furthest a timer may end or have started from now: Apple's 8 hours.
pub const MAX_TIMER_MS: i64 = 8 * 60 * 60 * 1000;

/// The plugin UI's tones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Ask,
    Alarm,
    Ok,
    Accent,
    Muted,
}

/// What an activity shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Content {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// A short badge: "Rest", "Question".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    /// A countdown or count-up the phone runs itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer: Option<Timer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counters: Vec<Counter>,
    /// An SF Symbol name; the widget draws an unknown one as a plain square.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The accent of the island and the icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
    /// The status activity's counts; agents never set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Summary>,
    /// The status activity's projects with agents that need the owner or
    /// work, those needing the owner first, then the busiest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ProjectRow>,
    /// How many more such projects there are than `projects` lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<u32>,
    /// The chat a tap opens; messaging sets it, absent opens the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    pub value: u32,
    pub total: u32,
}

/// `ends` counts down to that instant; `starts` counts up from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counter {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub needs: u32,
    pub working: u32,
}

/// One project of the status activity: its name as the apps show it, its
/// colour (0 to 11, the apps' project colours), and its agents that need
/// the owner and work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRow {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    pub needs: u32,
    pub working: u32,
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
pub const ATTRIBUTES_TYPE: &str = "MuxscopeActivity";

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
    if let Some(topic) = &content.topic {
        text("topic", topic, 128, false)?;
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

/// The fields an update may change, and those it clears.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer: Option<Timer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counters: Option<Vec<Counter>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clear: Vec<String>,
}

/// Field names `Update::clear` takes.
pub const CLEARABLE: &[&str] = &[
    "subtitle", "status", "progress", "timer", "counters", "icon", "tone",
];
