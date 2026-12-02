//! `vendetta git-proxy status [--json]`: the worker's `git_login`, the hosts
//! it serves and each target's state and use; never a token.
use serde_json::Value;
use vendetta_git_proxy::status::ago;

pub fn command(json_output: bool) -> anyhow::Result<()> {
    vendetta_git_proxy::status::command("git-proxy-status", "git_login", json_output, describe)
}

/// The status as text: the hosts, then one line per target.
pub fn describe(status: &Value, now: u64) -> String {
    let mut out = String::new();
    if status["plugin"] == "unavailable" {
        out.push_str(
            "The git proxy is not running: add [plugins.git-proxy.hosts.\"HOST\"] and restart the worker.\n",
        );
        return out;
    }
    let hosts: Vec<&str> = status["source"]["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if hosts.is_empty() {
        out.push_str("Git login: no hosts configured\n");
    } else {
        out.push_str(&format!("Git login for {}\n", hosts.join(", ")));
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
        out.push_str(&format!(
            "  {:<40} {:<8} {}, {} requests, {} refused{}\n",
            target["id"].as_str().unwrap_or("?"),
            target["state"].as_str().unwrap_or("?"),
            used,
            target["requests"].as_u64().unwrap_or(0),
            target["refused"].as_u64().unwrap_or(0),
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
    fn the_status_reads_as_text() {
        let now = 10_000_000;
        let status = json!({"plugin": "running", "source": {"hosts": ["git.example.dev"]},
            "targets": [{"id": "sandbox:groceries", "state": "active", "last_used_ms": now - 60_000,
                         "requests": 4, "refused": 1, "error": null}]});
        let text = describe(&status, now);
        assert!(
            text.starts_with("Git login for git.example.dev\n"),
            "{text}"
        );
        assert!(
            text.contains("active   used 1m ago, 4 requests, 1 refused"),
            "{text}"
        );
        assert!(describe(&json!({"plugin": "unavailable"}), now).contains("not running"));
    }
}
