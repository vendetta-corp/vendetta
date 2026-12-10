//! A tool call as people read it: its name and the one input that says most.

use serde_json::Value;

/// A terminal-style line for one tool call, such as `⏺ Bash(cargo test)`.
pub fn tool_line(name: &str, input: &Value) -> String {
    match tool_call(name, input) {
        (title, Some(detail)) => format!("⏺ {title}({detail})"),
        (title, None) => format!("⏺ {title}"),
    }
}

/// One tool call's shown name and detail: only the most telling input field
/// survives, as a single shortened line.
pub fn tool_call(name: &str, input: &Value) -> (String, Option<String>) {
    const LIMIT: usize = 100;
    const KEYS: [&str; 14] = [
        "command",
        "cmd",
        "file_path",
        "pattern",
        "query",
        "url",
        "path",
        "description",
        "intent",
        "prompt",
        "notebook_path",
        "skill",
        "subject",
        "input",
    ];
    let shown = |value: &Value| -> Option<String> {
        match value {
            Value::String(text) => Some(text.clone()),
            Value::Array(items) if items.iter().all(Value::is_string) && !items.is_empty() => Some(
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        }
    };
    let detail = match input {
        Value::Object(fields) => KEYS
            .iter()
            .find_map(|key| fields.get(*key).and_then(shown))
            .or_else(|| fields.values().find_map(shown)),
        other => shown(other),
    };
    let mut title: String = name.chars().take(40).collect();
    if let Some(first) = title.chars().next().filter(char::is_ascii_lowercase) {
        title.replace_range(..1, &first.to_ascii_uppercase().to_string());
    }
    let Some(detail) = detail else {
        return (title, None);
    };
    let mut detail = detail
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned();
    if let Ok(home) = vendetta_instance::var("HOME")
        && !home.is_empty()
    {
        detail = detail.replace(&home, "~");
    }
    if detail.chars().count() > LIMIT {
        detail = detail.chars().take(LIMIT - 1).collect::<String>() + "…";
    }
    (title, Some(detail).filter(|detail| !detail.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_lines_read_like_claude_code() {
        assert_eq!(
            tool_line("Bash", &json!({"command":"cargo test\nmore","timeout":5})),
            "⏺ Bash(cargo test)"
        );
        assert_eq!(
            tool_line("Read", &json!({"file_path":"/x/src/a.rs","limit":3})),
            "⏺ Read(/x/src/a.rs)"
        );
        assert_eq!(
            tool_line("Grep", &json!({"pattern":"fn main","path":"src"})),
            "⏺ Grep(fn main)"
        );
        assert_eq!(
            tool_line("TodoWrite", &json!({"todos":[{"content":"a"}]})),
            "⏺ TodoWrite"
        );
        assert_eq!(tool_line("exec", &json!(["ls", "-la"])), "⏺ Exec(ls -la)");
        let long = tool_line("Bash", &json!({"command":"x".repeat(300)}));
        assert_eq!(long.chars().count(), "⏺ Bash()".chars().count() + 100);
        assert!(long.ends_with("…)"));
    }
}
