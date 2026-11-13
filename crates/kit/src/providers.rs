//! Providers (docs/app-protocol.md, "Providers"): what a person can connect
//! or is given, rendered from the data alone. Nothing here names a provider;
//! statuses, actions, and flows the apps do not know are skipped or shown by
//! their `detail`, never refused.

/// A provider's status in words, with `detail` after it; an unknown status
/// is its `detail`, else "Unavailable".
pub fn status_line(status: &str, account: Option<&str>, detail: Option<&str>) -> String {
    let detail = detail.filter(|d| !d.is_empty());
    let base = match status {
        "not_connected" => "Not connected".to_owned(),
        "connecting" => "Connecting".to_owned(),
        "connected" => match account.filter(|a| !a.is_empty()) {
            Some(account) => format!("Connected as {account}"),
            None => "Connected".to_owned(),
        },
        "error" => "Error".to_owned(),
        "shared" => "On".to_owned(),
        "off" => "Off".to_owned(),
        "unavailable" => "Unavailable".to_owned(),
        "own" => "Theirs wins".to_owned(),
        _ => return detail.unwrap_or("Unavailable").to_owned(),
    };
    match detail {
        Some(detail) => format!("{base} · {detail}"),
        None => base,
    }
}

/// The admin's People screen line for a person's own provider: "Name: connected as octo".
pub fn person_line(
    name: &str,
    status: &str,
    account: Option<&str>,
    detail: Option<&str>,
) -> String {
    let line = status_line(status, account, detail);
    let mut chars = line.chars();
    let first: String = chars
        .next()
        .map(|c| c.to_lowercase().collect())
        .unwrap_or_default();
    format!("{name}: {first}{}", chars.as_str())
}

const ACTIONS: [&str; 7] = [
    "connect",
    "disconnect",
    "cancel",
    "submit",
    "share",
    "unshare",
    "reload",
];

/// The actions the apps know, in the order given, each once.
pub fn known_actions<'a>(actions: &[&'a str]) -> Vec<&'a str> {
    let mut seen: Vec<&str> = Vec::new();
    for action in actions {
        if ACTIONS.contains(action) && !seen.contains(action) {
            seen.push(action);
        }
    }
    seen
}

/// The buttons beside a provider: connect, disconnect, and cancel; a flow
/// shown carries its own Cancel. Providers from the admin have none.
pub fn buttons<'a>(origin: &str, actions: &[&'a str], showing_flow: bool) -> Vec<&'a str> {
    if origin == "admin" {
        return Vec::new();
    }
    known_actions(actions)
        .into_iter()
        .filter(|action| match *action {
            "connect" | "disconnect" => true,
            "cancel" => !showing_flow,
            _ => false,
        })
        .collect()
}

/// A switch the admin turns for a person: present when its actions say
/// `share` or `unshare`; on while it is `shared`.
pub fn switch_on(actions: &[&str], status: &str) -> Option<bool> {
    actions
        .iter()
        .any(|a| *a == "share" || *a == "unshare")
        .then_some(status == "shared")
}

/// Only web addresses are opened: a provider's data names no other scheme.
pub fn web_url(text: &str) -> Option<&str> {
    let (scheme, rest) = text.split_once("://")?;
    let web = scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http");
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    (web && !host.is_empty() && !text.contains(|c: char| c.is_whitespace() || c.is_control()))
        .then_some(text)
}

/// A provider's flow as it arrives.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlowIn<'a> {
    pub kind: &'a str,
    pub code: Option<&'a str>,
    pub url: Option<&'a str>,
    pub expires_ms: Option<i64>,
    pub label: Option<&'a str>,
    pub placeholder: Option<&'a str>,
    pub help_url: Option<&'a str>,
}

/// How to connect while `connecting`. A known kind missing what it needs, or
/// a kind the apps do not know, is `Unknown`: "Update the app to connect this".
#[derive(Clone, Debug, PartialEq)]
pub enum Flow {
    /// Show `code` with Copy, open `url`, and wait for the state to change.
    DeviceCode {
        code: String,
        url: String,
        expires_ms: Option<i64>,
    },
    /// Open `url`, and wait.
    OpenUrl {
        url: String,
        expires_ms: Option<i64>,
    },
    /// A password field labelled `label`, sent with `submit {secret}`.
    Secret {
        label: String,
        placeholder: Option<String>,
        help_url: Option<String>,
    },
    Unknown,
}

pub const UPDATE_NOTE: &str = "Update the app to connect this";

pub fn flow(input: &FlowIn) -> Flow {
    let url = input.url.and_then(web_url).map(str::to_owned);
    match input.kind {
        "device_code" => match (input.code.filter(|c| !c.is_empty()), url) {
            (Some(code), Some(url)) => Flow::DeviceCode {
                code: code.to_owned(),
                url,
                expires_ms: input.expires_ms,
            },
            _ => Flow::Unknown,
        },
        "open_url" => match url {
            Some(url) => Flow::OpenUrl {
                url,
                expires_ms: input.expires_ms,
            },
            None => Flow::Unknown,
        },
        "secret" => Flow::Secret {
            label: input
                .label
                .filter(|l| !l.is_empty())
                .unwrap_or("Secret")
                .to_owned(),
            placeholder: input.placeholder.map(str::to_owned),
            help_url: input.help_url.and_then(web_url).map(str::to_owned),
        },
        _ => Flow::Unknown,
    }
}

/// "Expires in 9 min", from `now_ms`; none without an expiry.
pub fn expiry(expires_ms: Option<i64>, now_ms: f64) -> Option<String> {
    let seconds = expires_ms? as f64 / 1000.0 - now_ms / 1000.0;
    Some(if seconds <= 0.0 {
        "Expired".to_owned()
    } else if seconds < 60.0 {
        format!("Expires in {} s", seconds.ceil() as i64)
    } else {
        format!("Expires in {} min", (seconds / 60.0).ceil() as i64)
    })
}

/// What a connected provider offers New project: its `project_source`
/// offer's label, else the provider's name.
pub fn project_source<'a>(
    status: &str,
    name: &'a str,
    offers: &[(&str, Option<&'a str>)],
) -> Option<&'a str> {
    if status != "connected" {
        return None;
    }
    let (_, label) = offers.iter().find(|(kind, _)| *kind == "project_source")?;
    Some(label.filter(|l| !l.is_empty()).unwrap_or(name))
}

/// One row of a provider (a skill or MCP server), as its screen reads it.
pub struct EntryIn<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub detail: Option<&'a str>,
    pub status: &'a str,
    pub actions: &'a [&'a str],
    pub everyone: bool,
}

/// A row's status in words; none for one the apps do not know, which its detail stands for.
pub fn entry_status(status: &str) -> Option<&'static str> {
    Some(match status {
        "shared" => "On",
        "off" => "Off",
        "unavailable" => "Unavailable",
        "own" => "Theirs wins",
        "error" => "Error",
        "connected" => "Connected",
        "not_connected" => "Not connected",
        "connecting" => "Connecting",
        _ => return None,
    })
}

/// The line under a row's title: its `detail`, and for an unknown status its
/// detail alone, or "Unavailable" with none.
pub fn entry_detail<'a>(status: &str, detail: Option<&'a str>) -> Option<&'a str> {
    let detail = detail.filter(|d| !d.is_empty());
    if entry_status(status).is_none() {
        return Some(detail.unwrap_or("Unavailable"));
    }
    detail
}

/// A row's switch, from `share` (off) or `unshare` (on); on while it is shared
/// with everyone. None: no switch.
pub fn entry_switch(actions: &[&str], everyone: bool) -> Option<bool> {
    if everyone || actions.contains(&"unshare") {
        return Some(true);
    }
    actions.contains(&"share").then_some(false)
}

/// "Share with everyone", from `share_all` (off) or `unshare_all` (on); none without either.
pub fn entry_everyone(actions: &[&str]) -> Option<bool> {
    if actions.contains(&"unshare_all") {
        return Some(true);
    }
    actions.contains(&"share_all").then_some(false)
}

/// The rows matching `query` (title, subtitle, or detail, ignoring case and
/// diacritics), grouped by subtitle in the order the groups first appear:
/// (group title, row indexes).
pub fn entry_groups(rows: &[EntryIn], query: &str) -> Vec<(Option<String>, Vec<usize>)> {
    let query = query.trim();
    let matcher = crate::fold::Matcher::new(query);
    let mut groups: Vec<(Option<String>, Vec<usize>)> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let fields = [
            row.title,
            row.subtitle.unwrap_or_default(),
            row.detail.unwrap_or_default(),
        ];
        if !query.is_empty() && !fields.iter().any(|field| matcher.matches(field)) {
            continue;
        }
        let title = row.subtitle.filter(|s| !s.is_empty()).map(str::to_owned);
        match groups.iter_mut().find(|(group, _)| *group == title) {
            Some((_, members)) => members.push(index),
            None => groups.push((title, vec![index])),
        }
    }
    groups
}

/// `reload`'s answer in words, from its sessions' states: "2 reloaded · 1 reloads when idle".
pub fn reload_summary(states: &[&str]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for state in states {
        match counts.iter_mut().find(|(s, _)| s == state) {
            Some((_, count)) => *count += 1,
            None => counts.push((state, 1)),
        }
    }
    if counts.is_empty() {
        return "No running conversations to reload".to_owned();
    }
    counts
        .iter()
        .map(|(state, count)| match *state {
            "reloaded" => format!("{count} reloaded"),
            "pending" => format!(
                "{count} {} when idle",
                if *count == 1 { "reloads" } else { "reload" }
            ),
            "by_hand" => format!("{count} started by hand, told to restart"),
            "uncertain" => format!("{count} uncertain"),
            "failed" => format!("{count} failed"),
            other => format!("{count} {}", other.replace('_', " ")),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}
