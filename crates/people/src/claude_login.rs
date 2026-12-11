//! Settings' Logins page (docs/dev/plugin-ui-settings.md), which the
//! worker publishes as plugin `vendetta` from its `claude_login` status:
//! where targets get their logins by default (`[claude] login`), this
//! worker's own Claude, Codex, and Antigravity logins and the coordinator's, and one row
//! per target with where its logins come from, its state, and its use.
//! Never a token.

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const PAGE: &str = "claude-login";

/// The Settings row that opens the page, for the admin's advanced mode.
pub fn contribution() -> Value {
    json!({"id": PAGE, "slot": "settings", "label": "Logins",
        "icon": {"symbol": "key"}, "modes": ["advanced"], "on": {"page": PAGE}})
}

/// What the worker publishes now: nothing on a person's worker, nor on one
/// that runs no Claude proxy and joined no coordinator.
pub fn published() -> Option<(Value, (String, Value))> {
    if vendetta_base::settings::person::is_person() {
        return None;
    }
    let status = crate::claude_proxy::status();
    if status["plugin"] != "running" && status["coordinator"] == "off" {
        return None;
    }
    let names = display_names();
    let mut page = page(&status, &names);
    // Where `[claude] login` comes from, and moving it between the layers.
    let layers = vendetta_base::settings::shared::Layers::read(&crate::secrets::config_path())
        .unwrap_or_default();
    vendetta_base::settings::edit::mark(&mut page["nodes"]["default"], &layers, "claude.login");
    Some((contribution(), (PAGE.to_owned(), page)))
}

fn display_names() -> BTreeMap<String, String> {
    let state = vendetta_protocol::state_directory();
    crate::people::members::registry::Store::peek(&state)
        .map(|registry| {
            registry
                .instances
                .into_iter()
                .filter_map(|instance| {
                    let display = instance.display_name.clone()?;
                    Some((instance.name, display))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A login's row: present, expiry, refresh; `again` says how to sign in again.
fn login_row(source: &Value, title: &str, missing: &str, again: &str) -> Value {
    let present = source["present"].as_bool();
    let refresh = source["refresh"].as_str();
    let (status, tone) = match (present, refresh) {
        (Some(false), _) => (missing, "alarm"),
        (None, _) => ("Unknown", "muted"),
        (Some(true), Some("failed")) => (again, "alarm"),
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
    let mut row = json!({"kind": "toggle_row", "title": title, "status": status, "tone": tone, "spans": spans});
    if let Some(plan) = source["plan"].as_str().filter(|_| present == Some(true)) {
        row["detail"] = json!(format!("{plan} plan"));
    }
    row
}

const CLAUDE_AGAIN: &str = "Refresh failed: run /login in Claude there";
/// The logins served beside Claude's (#298, #299): the report's key, the
/// name, and how to log in again.
const BESIDE: [(&str, &str, &str); 2] = [
    ("codex", "Codex", "codex login"),
    ("agy", "Antigravity", "agy and sign in"),
];

/// The default's words: what `[claude] login` says, and what it gives now.
fn default_words(status: &Value) -> (String, String) {
    let now = match status["default"]["login"].as_str() {
        Some("coordinator") => "the coordinator",
        _ => "this worker",
    };
    let status_text = match status["default"]["setting"].as_str() {
        Some("own") => "This worker".to_owned(),
        Some("coordinator") => "Coordinator".to_owned(),
        _ => format!("Automatic: {now}"),
    };
    (
        status_text,
        "For every target without its own choice in People. Set it with [claude] login in the config: auto, own, or coordinator.".to_owned(),
    )
}

/// The page for `status` (`claude_login`), naming each person by `names`
/// (account to display name).
pub fn page(status: &Value, names: &BTreeMap<String, String>) -> Value {
    let mut nodes = Map::new();
    let (default_status, default_detail) = default_words(status);
    let coordinator = status["coordinator"].as_str().unwrap_or("off");
    let own = &status["sources"]["own"];
    let header = if status["plugin"] == "running" {
        format!(
            "From {}",
            default_status
                .to_lowercase()
                .trim_start_matches("automatic: ")
        )
    } else {
        "Not served".to_owned()
    };
    nodes.insert(
        "header".into(),
        json!({"kind": "header", "title": "Logins", "subtitle": header}),
    );
    nodes.insert(
        "default".into(),
        json!({"kind": "toggle_row", "title": "Default source", "status": default_status,
            "tone": "muted", "detail": default_detail}),
    );
    let mut logins = vec!["default".to_owned()];
    if !own.is_null() {
        nodes.insert(
            "own".into(),
            login_row(
                own,
                "This worker's Claude login",
                "Not logged in. Run /login in Claude here.",
                CLAUDE_AGAIN,
            ),
        );
        logins.push("own".into());
        // Codex's and agy's logins go wherever Claude's goes (#298, #299).
        for (key, name, again) in BESIDE {
            if !own[key].is_null() {
                nodes.insert(
                    format!("own_{key}"),
                    login_row(
                        &own[key],
                        &format!("This worker's {name} login"),
                        &format!("Not logged in. Run {again} here."),
                        &format!("Refresh failed: run {again} there"),
                    ),
                );
                logins.push(format!("own_{key}"));
            }
        }
    }
    let coordinator_row = match coordinator {
        "serving" => login_row(
            &status["sources"]["coordinator"],
            "Coordinator's Claude login",
            "Not logged in on the coordinator",
            CLAUDE_AGAIN,
        ),
        "unreachable" => json!({"kind": "toggle_row", "title": "Coordinator's Claude login",
            "status": "Unreachable", "tone": "alarm",
            "detail": "Targets that take it fail until it is back; this worker's keep working."}),
        "no_proxy" => json!({"kind": "toggle_row", "title": "Coordinator's Claude login",
            "status": "Runs no Claude proxy", "tone": "muted"}),
        _ => Value::Null,
    };
    if !coordinator_row.is_null() {
        nodes.insert("coordinator".into(), coordinator_row);
        logins.push("coordinator".into());
    }
    for (key, name, again) in BESIDE {
        let source = &status["sources"]["coordinator"][key];
        if coordinator == "serving" && !source.is_null() {
            nodes.insert(
                format!("coordinator_{key}"),
                login_row(
                    source,
                    &format!("Coordinator's {name} login"),
                    "Not logged in on the coordinator",
                    &format!("Refresh failed: run {again} there"),
                ),
            );
            logins.push(format!("coordinator_{key}"));
        }
    }
    nodes.insert(
        "note".into(),
        json!({"kind": "text", "style": "caption",
            "text": "Sandboxes and people use a login through a proxy; its tokens stay on the host that holds it. A target's Codex and Antigravity logins come from where its Claude login does."}),
    );
    logins.push("note".into());
    nodes.insert(
        "login".into(),
        json!({"kind": "section", "title": "Login", "children": logins}),
    );
    let mut rows = Vec::new();
    for (index, target) in status["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let key = format!("target:{index}");
        let state = target["state"].as_str().unwrap_or_default();
        let tone = match state {
            "refused" | "error" | "unavailable" => "alarm",
            "active" => "ok",
            _ => "muted",
        };
        let mut row = json!({"kind": "toggle_row", "title": title(target, names),
            "status": state_label(state), "tone": tone});
        let from = match target["login"].as_str() {
            Some("coordinator") => "From the coordinator",
            _ => "From this worker",
        };
        let detail = [
            Some(from.to_owned()),
            target["detail"].as_str().map(str::to_owned),
            usage(target),
            target["error"].as_str().map(str::to_owned),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        row["detail"] = json!(detail);
        if let Some(used) = target["last_used_ms"].as_i64() {
            row["spans"] = json!([{"text": "used"}, {"time": used, "style": "age"}]);
        }
        nodes.insert(key.clone(), row);
        rows.push(key);
    }
    if rows.is_empty() {
        nodes.insert(
            "none".into(),
            json!({"kind": "empty", "title": "No sandbox or person uses it yet"}),
        );
        rows.push("none".into());
    }
    nodes.insert(
        "targets".into(),
        json!({"kind": "section", "title": "Who uses it", "children": rows}),
    );
    nodes.insert(
        "root".into(),
        json!({"kind": "stack", "axis": "column", "children": ["header", "login", "targets"]}),
    );
    json!({"page": PAGE, "version": 1, "title": "Logins", "root": "root", "nodes": nodes})
}

/// A target's name: "groceries", "Ana", or "Ana · garden".
fn title(target: &Value, names: &BTreeMap<String, String>) -> String {
    let person = target["instance"]
        .as_str()
        .filter(|person| !person.is_empty())
        .map(|person| names.get(person).map_or(person, String::as_str));
    let sandbox = target["sandbox"]
        .as_str()
        .filter(|sandbox| !sandbox.is_empty());
    if target["id"] == vendetta_base::proxies::HOST {
        return "Your agents here".to_owned();
    }
    match (person, sandbox) {
        (Some(person), Some(sandbox)) => format!("{person} · {sandbox}"),
        (Some(person), None) => person.to_owned(),
        (None, Some(sandbox)) => sandbox.to_owned(),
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
        "unavailable" => "Unavailable".to_owned(),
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
    fn the_page_shows_the_default_both_logins_and_each_targets_source() {
        let status = json!({
            "plugin": "running",
            "default": {"setting": "auto", "login": "coordinator"},
            "coordinator": "serving",
            "sources": {
                "own": {"present": true, "expires_ms": 1_800_000_000_000_i64,
                    "refreshed_ms": 1_799_990_000_000_i64, "refresh": "ok"},
                "coordinator": {"present": true, "expires_ms": 1_800_000_000_000_i64,
                    "codex": {"present": true, "expires_ms": 1_800_000_000_000_i64, "plan": "pro"},
                    "agy": {"present": false}},
            },
            "targets": [
                {"id": "sandbox:m1", "kind": "sandbox", "instance": null, "sandbox": "groceries",
                 "login": "own", "state": "active", "last_used_ms": 1_799_999_000_000_i64,
                 "requests": 42, "input_tokens": 120_000, "output_tokens": 8_000, "error": null},
                {"id": "instance:ana/sandbox:garden", "kind": "sandbox", "instance": "ana",
                 "sandbox": "garden", "login": "coordinator", "state": "unavailable",
                 "last_used_ms": null, "requests": 0, "input_tokens": 0, "output_tokens": 0,
                 "error": "The coordinator is unreachable"},
                {"id": "host", "kind": "worker", "instance": null, "sandbox": null,
                 "login": "own", "state": "ready", "detail": "Their own Claude login on this host"},
            ],
        });
        let names = BTreeMap::from([("ana".to_owned(), "Ana".to_owned())]);
        let page = page(&status, &names);
        assert_eq!(
            node(&page, "default")["status"],
            "Automatic: the coordinator"
        );
        assert_eq!(node(&page, "own")["status"], "Logged in");
        assert_eq!(
            node(&page, "coordinator")["title"],
            "Coordinator's Claude login"
        );
        // The Codex login beside it (#298); this worker's reports none.
        let codex = node(&page, "coordinator_codex");
        assert_eq!(
            (&codex["title"], &codex["status"], &codex["detail"]),
            (
                &json!("Coordinator's Codex login"),
                &json!("Logged in"),
                &json!("pro plan")
            )
        );
        assert!(node(&page, "own_codex").is_null());
        let agy = node(&page, "coordinator_agy");
        assert_eq!(
            (&agy["title"], &agy["status"]),
            (
                &json!("Coordinator's Antigravity login"),
                &json!("Not logged in on the coordinator")
            )
        );
        let first = node(&page, "target:0");
        assert_eq!(first["title"], "groceries");
        assert_eq!(
            first["detail"],
            "From this worker · 42 requests · 120k in · 8k out"
        );
        let second = node(&page, "target:1");
        assert_eq!(second["title"], "Ana · garden");
        assert_eq!(second["tone"], "alarm");
        assert_eq!(
            second["detail"],
            "From the coordinator · The coordinator is unreachable"
        );
        assert_eq!(node(&page, "target:2")["title"], "Your agents here");
        assert!(!page.to_string().contains("token\""));
    }

    #[test]
    fn an_unreachable_coordinator_and_a_missing_login_say_so() {
        let status = json!({"plugin": "running", "default": {"setting": "own", "login": "own"},
            "coordinator": "unreachable", "sources": {"own": {"present": false}, "coordinator": null},
            "targets": []});
        let page = page(&status, &BTreeMap::new());
        assert_eq!(node(&page, "own")["tone"], "alarm");
        assert_eq!(node(&page, "coordinator")["status"], "Unreachable");
        assert_eq!(node(&page, "default")["status"], "This worker");
        assert_eq!(node(&page, "targets")["children"], json!(["none"]));
    }
}
