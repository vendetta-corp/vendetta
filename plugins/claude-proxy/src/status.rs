//! `vendetta claude-proxy status [--json]`: the worker's `claude_login`, the
//! login's expiry and refresh and each target's state and use; never a token.
use serde_json::Value;
use vendetta_socket_proxy::status::ago;

pub fn command(json_output: bool) -> anyhow::Result<()> {
    vendetta_socket_proxy::status::command(
        "claude-proxy-status",
        "claude_login",
        json_output,
        describe,
    )
}

/// One side's Claude login and, when it serves them, its Codex and Antigravity logins.
fn side_lines(out: &mut String, side: &str, source: &Value, now: u64) {
    login_line(
        out,
        &format!("{side} Claude login"),
        source,
        "/login in Claude",
        now,
    );
    for (key, name, again) in [
        ("codex", "Codex", "codex login"),
        ("agy", "Antigravity", "agy and sign in"),
    ] {
        if source[key].is_object() {
            login_line(
                out,
                &format!("{side} {name} login"),
                &source[key],
                again,
                now,
            );
        }
    }
}

/// One login's line: present, plan, expiry, refresh.
fn login_line(out: &mut String, label: &str, source: &Value, again: &str, now: u64) {
    out.push_str(label);
    if source["present"] == true {
        if let Some(plan) = source["plan"].as_str() {
            out.push_str(&format!(" ({plan} plan)"));
        }
        match source["expires_ms"].as_u64() {
            Some(expires) if expires > now => out.push_str(&format!(
                ": present, expires in {}m",
                (expires - now) / 60_000
            )),
            Some(_) => out.push_str(": present, expired"),
            None => out.push_str(": present"),
        }
    } else {
        out.push_str(&format!(": none (run {again} there)"));
    }
    if let Some(refresh) = source["refresh"].as_str()
        && refresh != vendetta_protocol::rpc::ui::SIGNED_OUT
    {
        out.push_str(&format!("; last refresh {refresh}"));
        if let Some(at) = source["refreshed_ms"].as_u64() {
            out.push_str(&format!(" {}", ago(now, at)));
        }
    }
    out.push('\n');
}

/// The status as text: the default source, each side's login, then one
/// line per target with where its login comes from.
pub fn describe(status: &Value, now: u64) -> String {
    let mut out = String::new();
    let default = match status["default"]["login"].as_str() {
        Some("coordinator") => "the coordinator",
        _ => "this worker",
    };
    let setting = status["default"]["setting"].as_str().unwrap_or("auto");
    let host_differs = default == "the coordinator"
        && status["targets"].as_array().is_some_and(|targets| {
            (targets.iter()).any(|target| target["id"] == "host" && target["login"] == "own")
        });
    let host = if host_differs {
        "; this worker's own agents: this worker"
    } else {
        ""
    };
    out.push_str(&format!("Default source: {setting} ({default}{host})\n"));
    let sources = &status["sources"];
    if !sources["own"].is_null() {
        side_lines(&mut out, "This worker's", &sources["own"], now);
    } else {
        out.push_str("This worker's Claude proxy: not running\n");
    }
    match status["coordinator"].as_str() {
        Some("serving") if !sources["coordinator"].is_null() => {
            side_lines(&mut out, "Coordinator's", &sources["coordinator"], now);
        }
        Some("serving") => out.push_str("Coordinator: serving, no report yet\n"),
        Some("unreachable") => out.push_str("Coordinator: unreachable\n"),
        Some("no_proxy") => out.push_str("Coordinator: runs no Claude proxy\n"),
        _ => {}
    }
    if let (Some(label), Some(text)) = (
        status["reserve"]["label"].as_str(),
        status["reserve"]["text"].as_str(),
    ) {
        out.push_str(&format!("Reserve: {}. {text}\n", label.to_lowercase()));
    }
    let targets = status["targets"].as_array().cloned().unwrap_or_default();
    if targets.is_empty() {
        out.push_str("No targets: no sandboxes or instances use it yet.\n");
    }
    for target in targets {
        let used = target["last_used_ms"]
            .as_u64()
            .map_or("never used".to_owned(), |at| {
                format!("used {}", ago(now, at))
            });
        let from = match target["login"].as_str() {
            Some("coordinator") => "coordinator",
            _ => "own",
        };
        out.push_str(&format!(
            "  {:<40} {:<12} {:<11} {}, {} requests, {} in / {} out tokens{}\n",
            target["id"].as_str().unwrap_or("?"),
            from,
            target["state"].as_str().unwrap_or("?"),
            used,
            target["requests"].as_u64().unwrap_or(0),
            target["input_tokens"].as_u64().unwrap_or(0),
            target["output_tokens"].as_u64().unwrap_or(0),
            target["error"]
                .as_str()
                .map(|e| format!(" ({e})"))
                .unwrap_or_default(),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_status_reads_as_text_with_each_targets_source() {
        let now = 10_000_000;
        let status = json!({"plugin": "running",
            "default": {"setting": "auto", "login": "coordinator"},
            "coordinator": "unreachable",
            "sources": {"own": {"present": true, "expires_ms": now + 3_600_000,
                                "refreshed_ms": now - 120_000, "refresh": "ok",
                                "codex": {"present": true, "expires_ms": now + 7_200_000,
                                          "plan": "pro", "refresh": null}},
                        "coordinator": null},
            "reserve": {"state": "in_use", "label": "In use", "text": "On this login."},
            "targets": [{"id": "sandbox:groceries", "login": "own", "state": "active",
                         "last_used_ms": now - 5000, "requests": 3, "input_tokens": 10,
                         "output_tokens": 2, "error": null},
                        {"id": "host", "login": "coordinator", "state": "unavailable",
                         "error": "The coordinator is unreachable"}]});
        let text = describe(&status, now);
        assert!(
            text.starts_with("Default source: auto (the coordinator)\nThis worker's Claude login: present, expires in 60m; last refresh ok 2m ago\nThis worker's Codex login (pro plan): present, expires in 120m\nCoordinator: unreachable\nReserve: in use. On this login.\n"),
            "{text}"
        );
        assert!(text.contains("sandbox:groceries"), "{text}");
        assert!(
            text.contains("own          active      used 5s ago, 3 requests, 10 in / 2 out tokens"),
            "{text}"
        );
        assert!(
            text.contains("coordinator  unavailable never used, 0 requests, 0 in / 0 out tokens (The coordinator is unreachable)"),
            "{text}"
        );
    }

    #[test]
    fn the_hosts_own_login_shows_beside_the_coordinators_default() {
        let status = json!({"plugin": "running",
            "default": {"setting": "auto", "login": "coordinator"},
            "coordinator": "serving",
            "sources": {"own": {"present": true},
                        "coordinator": {"present": false, "refresh": "signed_out"}},
            "targets": [{"id": "host", "login": "own", "state": "ready"}]});
        let text = describe(&status, 1);
        assert!(
            text.starts_with("Default source: auto (the coordinator; this worker's own agents: this worker)\nThis worker's Claude login: present\nCoordinator's Claude login: none (run /login in Claude there)\n"),
            "{text}"
        );
    }
}
