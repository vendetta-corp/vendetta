//! What a person sees of a row of a chat shared with them: what is listed here, and nothing else.
//! The rest keeps its place alone, so that a reader finds no hole. A kind, or a field, that is new
//! stays with the sharer until it is listed.

use serde_json::{Map, Value};
use vendetta_message_log::Row;
use vendetta_protocol::{
    prompt_lines::{Own, read, without_notices},
    rpc::chat_log::{LogRow, WITHHELD},
};

/// Said alike of a chat that is not shared, or no longer, and of one there is none of.
pub const NOT_SHARED: &str = "share_none: this is not shared with you, or no longer";

/// What a person may read of a log: which conversations, by their keys, and a word for what is shared
/// with them, another once that is. Both are asked anew for each answer.
pub trait Shares {
    fn lets(&self, conversation: &str) -> bool;
    fn given(&self) -> String;
}

/// A chat's title, as a list says it.
pub(super) fn title(title: String) -> Option<String> {
    let title = without_notices(&title).unwrap_or(title);
    Some(title).filter(|title| !title.is_empty())
}

/// Takes what a list may not say of a message out of it; a team update stays one, which the list
/// passes over.
pub(super) fn empty(row: &mut Row) {
    if row.kind == vendetta_message_log::Kind::Message {
        row.files.clear();
        if !is_taken(row.state.map(|state| state.as_str())) {
            row.text.clear();
        }
        let is_update = read(&row.text) == Some(Own::TeamUpdate.origin());
        if let Some(rest) = without_notices(&row.text).filter(|_| !is_update) {
            row.text = rest;
        }
    }
}

/// Whether the agent has a message in this state: until then it is only its sender's.
fn is_taken(state: Option<&str>) -> bool {
    state.is_none_or(|state| state == "read")
}

pub(super) fn row(row: LogRow) -> LogRow {
    let withheld = LogRow {
        chat: row.chat.clone(),
        key: row.key,
        n: row.n,
        rev: row.rev,
        at_ms: row.at_ms,
        kind: WITHHELD.into(),
        ..LogRow::default()
    };
    let data = row.data.unwrap_or_default();
    let is = |name: &str| data[name] == true;
    let mut told = Map::new();
    let mut tell = |name: &str, value: Option<Value>| {
        if let Some(value) = value {
            told.insert(name.into(), value);
        }
    };
    let text = |name: &str| data[name].as_str().map(Value::from);
    let mut said = row.text;
    let mut files = Vec::new();
    match row.kind.as_str() {
        "message" => {
            if is("command") || is("unshown") || !is_taken(row.state.as_deref()) {
                return withheld;
            }
            let sender = &data["origin"];
            let team = [Own::TeamUpdate, Own::TeamChange].map(Own::name);
            if sender["kind"] == "worker" && team.iter().any(|name| sender["name"] == *name) {
                return withheld;
            }
            if let Some(rest) = without_notices(&said) {
                if rest.is_empty() {
                    return withheld;
                }
                said = rest;
            }
            tell("origin", origin(&data["origin"]));
        }
        "reply" => {
            for name in ["interim", "error"] {
                tell(name, is(name).then_some(true.into()));
            }
            files = row.files;
            files.retain(|file| file.media_type.starts_with("image/"));
        }
        "thinking" | "answer" => {}
        kind @ ("tool" | "question") => {
            tell("line", text("line"));
            tell("asked", text("asked").filter(|_| kind == "question"));
            tell("failed", data["failed"].as_bool().map(Value::from));
            tell("ended_ms", data["ended_ms"].as_i64().map(Value::from));
        }
        _ => return withheld,
    }
    LogRow {
        kind: row.kind,
        source: row
            .source
            .filter(|source| Some(source) != row.request.as_ref()),
        state: row.state,
        about: row.about,
        erased: row.erased,
        text: said,
        data: (!told.is_empty()).then_some(Value::Object(told)),
        files,
        ..withheld
    }
}

/// Who sent a message, without which conversation that was.
fn origin(origin: &Value) -> Option<Value> {
    let named = |of: &Value| -> Map<String, Value> {
        let fields = ["kind", "name"].into_iter();
        let fields = fields.filter_map(|name| Some((name.into(), of[name].as_str()?.into())));
        fields.collect()
    };
    origin["kind"].as_str()?;
    let mut sender = named(origin);
    if origin["via"]["kind"].is_string() {
        sender.insert("via".into(), Value::Object(named(&origin["via"])));
    }
    Some(Value::Object(sender))
}
