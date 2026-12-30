//! A tool call as people read it: its name and the one input that says most.

use serde_json::Value;

/// A terminal-style line for one tool call: its own description in quotes, as in
/// `⏺ Bash “Run the tests”`, else what it was given, as in `⏺ Bash(cargo test)`.
/// The kit reads it back (`markdown::tool_call`).
pub fn tool_line(name: &str, input: &Value) -> String {
    if let Some(words) = description(input).and_then(one_line) {
        return format!("⏺ {} “{words}”", title(name));
    }
    match tool_call(name, input) {
        (title, Some(detail)) => format!("⏺ {title}({detail})"),
        (title, None) => format!("⏺ {title}"),
    }
}

/// What a call says of itself: agy's `toolSummary`, omp's intent beside the arguments, or a
/// `description` beside the command or prompt it describes. Any other tool's `description` is
/// what it was given, such as a ticket's text.
fn description(input: &Value) -> Option<&str> {
    let has = |key: &str| input.get(key).is_some();
    if let Some(summary) = input.get("toolSummary").and_then(Value::as_str) {
        // agy writes some as JSON of their own.
        return Some(summary.trim_matches('"'));
    }
    let key = if input.get("arguments").is_some_and(Value::is_object) {
        "intent"
    } else if ["command", "cmd", "prompt"].into_iter().any(has) {
        "description"
    } else {
        return None;
    };
    input.get(key)?.as_str()
}

/// One tool call's shown name and detail: only the most telling input field
/// survives, as a single shortened line.
pub fn tool_call(name: &str, input: &Value) -> (String, Option<String>) {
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
    (title(name), detail.as_deref().and_then(one_line))
}

fn title(name: &str) -> String {
    let mut title: String = name.chars().take(40).collect();
    if let Some(first) = title.chars().next().filter(char::is_ascii_lowercase) {
        title.replace_range(..1, &first.to_ascii_uppercase().to_string());
    }
    title
}

/// A text's first line with words, shortened; none when it has none.
fn one_line(text: &str) -> Option<String> {
    const LIMIT: usize = 100;
    let mut line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?
        .to_owned();
    if let Ok(home) = vendetta_instance::var("HOME")
        && !home.is_empty()
    {
        line = line.replace(&home, "~");
    }
    if line.chars().count() > LIMIT {
        line = line.chars().take(LIMIT - 1).collect::<String>() + "…";
    }
    Some(line)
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

    #[test]
    fn a_described_call_reads_as_its_description() {
        let count =
            json!({"command":"cd /x && wc -l a.rs","description":"Count the lines\nof a.rs"});
        assert_eq!(tool_line("Bash", &count), "⏺ Bash “Count the lines”");
        // What runs now still says its command.
        assert_eq!(
            tool_call("Bash", &count),
            ("Bash".into(), Some("cd /x && wc -l a.rs".into()))
        );
        for (name, input, line) in [
            (
                "Agent",
                json!({"description":"Fix the retry test","prompt":"Find why"}),
                "⏺ Agent “Fix the retry test”",
            ),
            (
                "run_command",
                json!({"CommandLine":"make all","toolSummary":"\"Build it\""}),
                "⏺ Run_command “Build it”",
            ),
            (
                "bash",
                json!({"id":"b","name":"bash","intent":"Listing","arguments":{"command":"ls"}}),
                "⏺ Bash “Listing”",
            ),
            (
                "Bash",
                json!({"command":"ls","description":" \n"}),
                "⏺ Bash(ls)",
            ),
            // Its description is what it was given.
            (
                "mcp__tickets__create",
                json!({"title":"Rows","description":"They read the same"}),
                "⏺ Mcp__tickets__create(They read the same)",
            ),
        ] {
            assert_eq!(tool_line(name, &input), line);
        }
        let long = tool_line(
            "Bash",
            &json!({"command":"ls","description":"x".repeat(300)}),
        );
        assert_eq!(long.chars().count(), "⏺ Bash “”".chars().count() + 100);
    }
}
