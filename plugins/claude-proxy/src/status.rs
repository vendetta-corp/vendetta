//! `vendetta claude-proxy status [--json]`: the worker's `claude_login`, the
//! login's expiry and refresh and each target's state and use; never a token.
use serde_json::Value;
use vendetta_git_proxy::status::ago;

pub fn command(json_output: bool) -> anyhow::Result<()> {
    vendetta_git_proxy::status::command(
        "claude-proxy-status",
        "claude_login",
        json_output,
        describe,
    )
}

/// The status as text: the login, then one line per target.
pub fn describe(status: &Value, now: u64) -> String {
    let mut out = String::new();
    if status["plugin"] == "unavailable" {
        out.push_str(
            "The Claude proxy is not running: add [plugins.claude-proxy] and restart the worker.\n",
        );
        return out;
    }
    let source = &status["source"];
    if source["present"] == true {
        match source["expires_ms"].as_u64() {
            Some(expires) if expires > now => out.push_str(&format!(
                "Claude login: present, expires in {}m",
                (expires - now) / 60_000
            )),
            Some(_) => out.push_str("Claude login: present, expired"),
            None => out.push_str("Claude login: present"),
        }
    } else {
        out.push_str("Claude login: none (run /login in Claude)");
    }
    if let Some(refresh) = source["refresh"].as_str() {
        out.push_str(&format!("; last refresh {refresh}"));
        if let Some(at) = source["refreshed_ms"].as_u64() {
            out.push_str(&format!(" {}", ago(now, at)));
        }
    }
    out.push('\n');
    let targets = status["targets"].as_array().cloned().unwrap_or_default();
    if targets.is_empty() {
        out.push_str("No targets: no machines or instances use it yet.\n");
    }
    for target in targets {
        let used = target["last_used_ms"]
            .as_u64()
            .map_or("never used".to_owned(), |at| {
                format!("used {}", ago(now, at))
            });
        out.push_str(&format!(
            "  {:<40} {:<8} {}, {} requests, {} in / {} out tokens{}\n",
            target["id"].as_str().unwrap_or("?"),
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
    fn the_status_reads_as_text() {
        let now = 10_000_000;
        let status = json!({"plugin": "running",
            "source": {"present": true, "expires_ms": now + 3_600_000, "refreshed_ms": now - 120_000, "refresh": "ok"},
            "targets": [{"id": "machine:groceries", "state": "active", "last_used_ms": now - 5000,
                         "requests": 3, "input_tokens": 10, "output_tokens": 2, "error": null}]});
        let text = describe(&status, now);
        assert!(
            text.starts_with("Claude login: present, expires in 60m; last refresh ok 2m ago\n"),
            "{text}"
        );
        assert!(text.contains("machine:groceries"), "{text}");
        assert!(
            text.contains("active   used 5s ago, 3 requests, 10 in / 2 out tokens"),
            "{text}"
        );
        assert!(describe(&json!({"plugin": "unavailable"}), now).contains("not running"));
    }
}
