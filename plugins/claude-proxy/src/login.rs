//! The admin's Claude login as machines and people use it, as a Settings
//! page (docs/dev/plugin-ui-settings.md): the login's expiry and refresh, and
//! one row per target with its state and use. Built from this plugin's own
//! report whenever it changes; never a token.

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const PAGE: &str = "claude-login";

/// The Settings row that opens the page, for the admin's advanced mode.
pub fn contribution() -> Value {
    json!({"id": PAGE, "slot": "settings", "label": "Claude Login",
        "icon": {"symbol": "key"}, "modes": ["advanced"], "on": {"page": PAGE}})
}

/// The page for `report` (what `proxy_report` sends), naming each person by
/// `names` (account to display name).
pub fn page(report: &Value, names: &BTreeMap<String, String>) -> Value {
    let mut nodes = Map::new();
    let source = &report["source"];
    let present = source["present"].as_bool();
    let refresh = source["refresh"].as_str();
    let (status, tone) = match (present, refresh) {
        (Some(false), _) => ("Not logged in. Run /login in your own Claude.", "alarm"),
        (None, _) => ("Unknown", "muted"),
        (Some(true), Some("failed")) => ("Refresh failed: run /login in your own Claude", "alarm"),
        (Some(true), Some("running")) => ("Refreshing", "muted"),
        (Some(true), _) => ("Logged in", "ok"),
    };
    let mut spans = Vec::new();
    if present == Some(true) {
        if let Some(expires) = source["expires_ms"].as_i64() {
            spans.push(json!({"text": "expires"}));
            spans.push(json!({"time": expires, "style": "due"}));
        }
        if let Some(refreshed) = source["refreshed_ms"].as_i64().filter(|ms| *ms > 0) {
            spans.push(json!({"text": "refreshed"}));
            spans.push(json!({"time": refreshed, "style": "age"}));
        }
    }
    nodes.insert(
        "header".into(),
        json!({"kind": "header", "title": "Claude Login", "subtitle": status}),
    );
    nodes.insert(
        "source".into(),
        json!({"kind": "toggle_row", "title": "Your Claude login", "status": status,
            "tone": tone, "spans": spans}),
    );
    nodes.insert(
        "note".into(),
        json!({"kind": "text", "style": "caption",
            "text": "Machines and people use it through a proxy here; the tokens never leave this computer."}),
    );
    nodes.insert(
        "login".into(),
        json!({"kind": "section", "title": "Login", "children": ["source", "note"]}),
    );
    let mut rows = Vec::new();
    for (index, target) in report["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let key = format!("target:{index}");
        let state = target["state"].as_str().unwrap_or_default();
        let tone = match state {
            "refused" | "error" => "alarm",
            "active" => "ok",
            _ => "muted",
        };
        let mut row = json!({"kind": "toggle_row", "title": title(target, names),
            "status": state_label(state), "tone": tone});
        let detail = [usage(target), target["error"].as_str().map(str::to_owned)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        if !detail.is_empty() {
            row["detail"] = json!(detail);
        }
        if let Some(used) = target["last_used_ms"].as_i64() {
            row["spans"] = json!([{"text": "used"}, {"time": used, "style": "age"}]);
        }
        nodes.insert(key.clone(), row);
        rows.push(key);
    }
    if rows.is_empty() {
        nodes.insert(
            "none".into(),
            json!({"kind": "empty", "title": "No machine or person uses it yet"}),
        );
        rows.push("none".into());
    }
    nodes.insert(
        "targets".into(),
        json!({"kind": "section", "title": "Machines and people", "children": rows}),
    );
    nodes.insert(
        "root".into(),
        json!({"kind": "stack", "axis": "column", "children": ["header", "login", "targets"]}),
    );
    json!({"page": PAGE, "version": 1, "title": "Claude Login", "root": "root", "nodes": nodes})
}

/// A target's name: "groceries", "Ana", or "Ana · garden".
fn title(target: &Value, names: &BTreeMap<String, String>) -> String {
    let person = target["instance"]
        .as_str()
        .filter(|person| !person.is_empty())
        .map(|person| names.get(person).map_or(person, String::as_str));
    let machine = target["machine"]
        .as_str()
        .filter(|machine| !machine.is_empty());
    match (person, machine) {
        (Some(person), Some(machine)) => format!("{person} · {machine}"),
        (Some(person), None) => person.to_owned(),
        (None, Some(machine)) => machine.to_owned(),
        (None, None) => target["id"].as_str().unwrap_or_default().to_owned(),
    }
}

fn state_label(state: &str) -> String {
    match state {
        "waiting" => "Waiting".to_owned(),
        "ready" => "Ready".to_owned(),
        "active" => "Active".to_owned(),
        "refused" => "Refused a connection".to_owned(),
        "error" => "Error".to_owned(),
        other => {
            let mut chars = other.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

/// "42 requests · 120k in · 8k out", once it was used.
fn usage(target: &Value) -> Option<String> {
    let requests = target["requests"]
        .as_i64()
        .filter(|requests| *requests > 0)?;
    let input = target["input_tokens"].as_i64().unwrap_or(0);
    let output = target["output_tokens"].as_i64().unwrap_or(0);
    Some(format!(
        "{requests} request{} · {} in · {} out",
        if requests == 1 { "" } else { "s" },
        tokens(input),
        tokens(output)
    ))
}

fn tokens(count: i64) -> String {
    let short = |value: f64, unit: &str| {
        let text = if value < 100.0 {
            format!("{value:.1}")
        } else {
            format!("{value:.0}")
        };
        format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
    };
    if count < 1000 {
        count.to_string()
    } else if count < 1_000_000 {
        short(count as f64 / 1000.0, "k")
    } else {
        short(count as f64 / 1_000_000.0, "M")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node<'a>(page: &'a Value, key: &str) -> &'a Value {
        &page["nodes"][key]
    }

    #[test]
    fn the_page_shows_the_login_and_each_target_and_never_a_token() {
        let report = json!({
            "source": {"present": true, "expires_ms": 1_800_000_000_000_i64,
                "refreshed_ms": 1_799_990_000_000_i64, "refresh": "ok"},
            "targets": [
                {"id": "m1", "kind": "machine", "instance": null, "machine": "groceries",
                 "state": "active", "last_used_ms": 1_799_999_000_000_i64, "requests": 42,
                 "input_tokens": 120_000, "output_tokens": 8_000, "error": null},
                {"id": "i1", "kind": "instance", "instance": "ana", "machine": "garden",
                 "state": "refused", "last_used_ms": null, "requests": 0,
                 "input_tokens": 0, "output_tokens": 0, "error": "Wrong peer"},
            ],
        });
        let names = BTreeMap::from([("ana".to_owned(), "Ana".to_owned())]);
        let page = page(&report, &names);
        assert_eq!(node(&page, "source")["status"], "Logged in");
        assert_eq!(
            node(&page, "source")["spans"][1],
            json!({"time": 1_800_000_000_000_i64, "style": "due"})
        );
        let first = node(&page, "target:0");
        assert_eq!(first["title"], "groceries");
        assert_eq!(first["status"], "Active");
        assert_eq!(first["detail"], "42 requests · 120k in · 8k out");
        assert_eq!(first["spans"][1]["style"], "age");
        let second = node(&page, "target:1");
        assert_eq!(second["title"], "Ana · garden");
        assert_eq!(second["tone"], "alarm");
        assert_eq!(second["detail"], "Wrong peer");
        assert!(second.get("spans").is_none());
        assert!(!page.to_string().contains("token\""));
    }

    #[test]
    fn a_missing_or_failing_login_says_to_log_in_again() {
        let none = json!({"source": {"present": false}, "targets": []});
        let page = page(&none, &BTreeMap::new());
        assert_eq!(node(&page, "source")["tone"], "alarm");
        assert_eq!(node(&page, "targets")["children"], json!(["none"]));
        let failed = json!({"source": {"present": true, "refresh": "failed"}, "targets": []});
        let page = super::page(&failed, &BTreeMap::new());
        assert!(
            node(&page, "source")["status"]
                .as_str()
                .unwrap()
                .contains("/login")
        );
    }
}
