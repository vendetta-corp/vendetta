//! What a tool call was given, as the fields the owner reads: each argument with
//! its value as written, short ones first, objects and arrays one level deeper.

use serde_json::{Map, Value};
use vendetta_protocol::relayed::{DETAIL_INPUT_BYTES, DETAIL_INPUT_FIELDS, FieldStyle, ToolField};

/// The longest value that sits beside its label, in characters.
const SHORT_CHARS: usize = 100;
/// Objects and arrays deeper than this read as JSON.
const MAX_DEPTH: u32 = 6;

/// Arguments naming the file a call works on, by name without `_` and case, as the
/// harnesses' tools have them.
const PATHS: &[&str] = &["filepath", "notebookpath", "path", "targetfile"];
/// A file's contents, when a path stands beside them.
const CONTENT: &[&str] = &["codecontent", "content", "filetext"];
/// What an edit replaces, and what it puts there: shown in that order.
const OLD: &[&str] = &["oldstr", "oldstring", "oldtext", "target", "targetcontent"];
const NEW: &[&str] = &[
    "newstr",
    "newstring",
    "newtext",
    "replacement",
    "replacementcontent",
];
/// Arguments that are a command, also when given as its words.
const COMMANDS: &[&str] = &["cmd", "command", "commandline"];
/// Other code and paths.
const CODE: &[&str] = &[
    "args",
    "argv",
    "code",
    "cwd",
    "diff",
    "expression",
    "function",
    "glob",
    "js",
    "patch",
    "paths",
    "pattern",
    "regex",
    "script",
    "sql",
    "uri",
    "url",
    "urls",
    "workdir",
];
/// Code that stands on its own lines however short, as commands and edits do.
const BLOCKS: &[&str] = &["code", "codecontent", "diff", "filetext", "patch", "script"];
/// Arguments holding words for someone to read.
const PROSE: &[&str] = &[
    "activeform",
    "body",
    "brief",
    "context",
    "description",
    "explanation",
    "header",
    "instructions",
    "justification",
    "label",
    "message",
    "note",
    "notes",
    "plan",
    "prompt",
    "question",
    "reason",
    "recommendation",
    "subject",
    "summary",
    "task",
    "text",
    "title",
];

/// The call's input as fields, and whether the bounds cut any of it.
pub(crate) fn input_fields(input: &Value) -> (Vec<ToolField>, bool) {
    let mut fields = Vec::new();
    match input {
        Value::Object(map) => object(map, 0, &mut fields),
        Value::Array(items) => array("", items, 0, &mut fields),
        Value::Null => {}
        // One string, such as a patch.
        Value::String(text) => {
            fields.push(field("", text.clone(), FieldStyle::Code, false, 0));
        }
        other => fields.push(field("", other.to_string(), FieldStyle::Code, false, 0)),
    }
    bounded(fields)
}

fn object(map: &Map<String, Value>, depth: u32, fields: &mut Vec<ToolField>) {
    let file = map.keys().any(|key| PATHS.contains(&plain(key).as_str()));
    let mut entries: Vec<(u8, Vec<ToolField>)> = map
        .iter()
        .map(|(name, value)| {
            let mut own = Vec::new();
            entry(name, value, file, depth, &mut own);
            let rank = match own.first() {
                Some(first) if first.short => 0,
                // What is replaced reads before what replaces it.
                _ if NEW.contains(&plain(name).as_str()) => 2,
                _ => 1,
            };
            (rank, own)
        })
        .collect();
    entries.sort_by_key(|(rank, _)| *rank);
    fields.extend(entries.into_iter().flat_map(|(_, own)| own));
}

fn entry(name: &str, value: &Value, file: bool, depth: u32, fields: &mut Vec<ToolField>) {
    match value {
        Value::Object(map) if !map.is_empty() && depth < MAX_DEPTH => {
            fields.push(field(name, String::new(), FieldStyle::Prose, false, depth));
            object(map, depth + 1, fields);
        }
        Value::Array(items) if !items.is_empty() && depth < MAX_DEPTH => {
            array(name, items, depth, fields);
        }
        Value::Object(map) if !map.is_empty() => fields.push(json(name, value, depth)),
        Value::Array(items) if !items.is_empty() => fields.push(json(name, value, depth)),
        Value::String(text) => fields.push(string(name, text, file, depth)),
        other => fields.push(field(
            name,
            other.to_string(),
            FieldStyle::Prose,
            true,
            depth,
        )),
    }
}

/// A command's words read as typed, and an array of one-line strings or numbers
/// as one field; any other item by item, each numbered.
fn array(name: &str, items: &[Value], depth: u32, fields: &mut Vec<ToolField>) {
    let typed = COMMANDS.contains(&plain(name).as_str());
    let lines: Option<Vec<String>> = items
        .iter()
        .map(|item| match item {
            Value::String(text) if typed || !text.contains('\n') => Some(text.clone()),
            Value::Number(_) | Value::Bool(_) => Some(item.to_string()),
            _ => None,
        })
        .collect();
    if let Some(lines) = lines {
        let text = lines.join(if typed { " " } else { "\n" });
        fields.push(string(name, &text, false, depth));
        return;
    }
    // An input that is an array itself has no header to go under.
    let depth = if name.is_empty() {
        depth
    } else {
        fields.push(field(name, String::new(), FieldStyle::Prose, false, depth));
        depth + 1
    };
    for (index, item) in items.iter().enumerate() {
        entry(&(index + 1).to_string(), item, false, depth, fields);
    }
}

fn string(name: &str, text: &str, file: bool, depth: u32) -> ToolField {
    let key = plain(name);
    let text = text.trim_end_matches(['\n', '\r']);
    if text.is_empty() {
        return field(name, "\"\"".to_owned(), FieldStyle::Code, true, depth);
    }
    let lines = text.contains('\n');
    let fits = !lines && text.chars().count() <= SHORT_CHARS;
    let named = |names: &[&str]| names.contains(&key.as_str());
    let block = named(COMMANDS) || named(OLD) || named(NEW) || named(BLOCKS);
    let code = block || named(PATHS) || named(CODE) || (file && named(CONTENT));
    let style = if code {
        FieldStyle::Code
    } else if named(PROSE) || key == "content" {
        FieldStyle::Prose
    // Unnamed: only a few words read as such. Anything else is shown as written,
    // never as Markdown: several lines, a long one, or one word like a path.
    } else if !fits || (!text.contains(char::is_whitespace) && text.contains(['/', '\\', '_', '.']))
    {
        FieldStyle::Code
    } else {
        FieldStyle::Prose
    };
    field(name, text.to_owned(), style, fits && !block, depth)
}

fn json(name: &str, value: &Value, depth: u32) -> ToolField {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    field(name, text, FieldStyle::Code, false, depth)
}

fn plain(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn field(label: &str, text: String, style: FieldStyle, short: bool, depth: u32) -> ToolField {
    ToolField {
        label: label.to_owned(),
        text,
        style,
        short,
        depth,
    }
}

/// A character's bytes of the cap: a control character is written as `\u00XX`.
fn cost(c: char) -> usize {
    if c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
        6
    } else {
        c.len_utf8()
    }
}

/// The fields within the count and byte caps: the first whole, the one crossing
/// them cut, the rest left out.
fn bounded(mut fields: Vec<ToolField>) -> (Vec<ToolField>, bool) {
    let mut left = DETAIL_INPUT_BYTES;
    let mut kept = 0;
    let mut truncated = false;
    for field in fields.iter_mut().take(DETAIL_INPUT_FIELDS) {
        let header = field.text.is_empty();
        let Some(room) = left.checked_sub(field.label.len()) else {
            break;
        };
        let mut used = 0;
        let over = field.text.char_indices().find(|(_, c)| {
            used += cost(*c);
            used > room
        });
        if let Some((end, _)) = over {
            field.text.truncate(end);
            truncated = true;
            // An emptied value would read as a header.
            if !header && !field.text.is_empty() {
                kept += 1;
            }
            break;
        }
        left = room - used;
        kept += 1;
    }
    truncated |= kept < fields.len();
    fields.truncate(kept);
    // A header whose parts were all left out says nothing.
    while truncated && fields.last().is_some_and(|field| field.text.is_empty()) {
        fields.pop();
    }
    (fields, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Each field as `depth label style short: text`.
    fn read(input: Value) -> Vec<String> {
        input_fields(&input)
            .0
            .into_iter()
            .map(|f| {
                let style = match f.style {
                    FieldStyle::Prose => "prose",
                    FieldStyle::Code => "code",
                };
                let short = if f.short { " short" } else { "" };
                format!("{} {} {style}{short}: {}", f.depth, f.label, f.text)
            })
            .collect()
    }

    #[test]
    fn short_arguments_come_first_and_a_prompt_keeps_its_lines_and_quotes() {
        let prompt = "Implement the fix (\"Project page\").\n\nSetup: repo";
        assert_eq!(
            read(json!({"prompt": prompt, "description": "Fix issue", "effort": "medium"})),
            [
                "0 description prose short: Fix issue".to_owned(),
                "0 effort prose short: medium".to_owned(),
                format!("0 prompt prose: {prompt}"),
            ]
        );
    }

    #[test]
    fn commands_paths_and_edits_are_code() {
        assert_eq!(
            read(json!({"command": "ls -la\n", "timeout": 5})),
            ["0 timeout prose short: 5", "0 command code: ls -la"]
        );
        assert_eq!(read(json!({"cmd": ["ls", "-la"]})), ["0 cmd code: ls -la"]);
        assert_eq!(
            read(json!({"new_string": "b", "file_path": "/a.rs", "old_string": "a"})),
            [
                "0 file_path code short: /a.rs",
                "0 old_string code: a",
                "0 new_string code: b",
            ]
        );
        assert_eq!(
            read(json!({"file_path": "/a", "content": "one\ntwo"})),
            ["0 file_path code short: /a", "0 content code: one\ntwo"]
        );
        assert_eq!(
            read(json!({"where": "src/a.rs", "what": "the lease"})),
            [
                "0 what prose short: the lease",
                "0 where code short: src/a.rs"
            ]
        );
    }

    #[test]
    fn other_harnesses_names_read_as_code_and_only_named_words_as_markdown() {
        assert_eq!(
            read(json!({"CommandLine": "cargo test"})),
            ["0 CommandLine code: cargo test"]
        );
        assert_eq!(
            read(json!({"command": ["bash", "-lc", "cd web\nbun test"]})),
            ["0 command code: bash -lc cd web\nbun test"]
        );
        assert_eq!(
            read(json!({"TargetFile": "/a.py", "Content": "__init__\n"})),
            [
                "0 Content code short: __init__",
                "0 TargetFile code short: /a.py"
            ]
        );
        assert_eq!(
            read(json!({"Replacement": "b", "Target": "a"})),
            ["0 Target code: a", "0 Replacement code: b"]
        );
        let query = "select * from a ".repeat(10);
        assert_eq!(
            read(json!({"query": query})),
            [format!("0 query code: {query}")]
        );
    }

    #[test]
    fn control_characters_count_as_their_escapes() {
        let (fields, cut) = input_fields(&json!({"content": "\u{1}".repeat(DETAIL_INPUT_BYTES)}));
        assert!(cut && serde_json::to_string(&fields).unwrap().len() < DETAIL_INPUT_BYTES + 200);
    }

    #[test]
    fn objects_and_arrays_read_one_level_deeper() {
        assert_eq!(
            read(
                json!({"questions": [{"question": "Which?", "multi": false}], "tags": ["a", "b"]})
            ),
            [
                "0 questions prose: ",
                "1 1 prose: ",
                "2 multi prose short: false",
                "2 question prose short: Which?",
                "0 tags code: a\nb",
            ]
        );
        assert_eq!(
            read(json!({"empty": {}, "none": [], "blank": ""})),
            [
                "0 blank code short: \"\"",
                "0 empty prose short: {}",
                "0 none prose short: []",
            ]
        );
    }

    #[test]
    fn an_input_that_is_one_string_is_one_code_field() {
        assert_eq!(
            read(json!("*** Begin Patch\n*** End Patch")),
            ["0  code: *** Begin Patch\n*** End Patch"]
        );
    }

    #[test]
    fn the_caps_keep_the_first_fields_and_cut_on_a_character() {
        let (fields, cut) = input_fields(&json!({
            "description": "d",
            "prompt": "é".repeat(DETAIL_INPUT_BYTES),
            "trailer": "x\ny",
        }));
        let bytes: usize = fields.iter().map(|f| f.label.len() + f.text.len()).sum();
        assert!(cut && bytes <= DETAIL_INPUT_BYTES);
        assert_eq!(
            fields.iter().map(|f| f.label.as_str()).collect::<Vec<_>>(),
            ["description", "prompt"]
        );
        let many: Vec<Value> = (0..500).map(|n| json!({"n": n})).collect();
        let (fields, cut) = input_fields(&json!({"items": many}));
        assert!(cut && fields.len() <= DETAIL_INPUT_FIELDS);
        assert!(!fields.last().unwrap().text.is_empty());
    }
}
