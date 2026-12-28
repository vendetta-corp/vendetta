//! The transcripts Vendetta's plugin in OpenCode's terminals writes
//! (`integrations/.vendetta/transcript.ts`): where they are, and what their records say. They have
//! the shape of omp's (`vendetta-omp-records`), and here is only what differs.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{fs, io::BufRead, path::Path, path::PathBuf};
use vendetta_harness::{
    HiddenInput, MAX_IMAGE_BYTES, Message, OtherForm, ParseContext, SessionLayout, complete_line,
    fallback_id, header_identity, safe_session_id,
    wire::{Asks, Decided, DecidedBy, Noted},
};
use vendetta_protocol::{MAX_MESSAGE_ID_BYTES, MessageImage};

const QUESTION: &str = "question";

pub(crate) fn root() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("transcripts/opencode")
}

pub(crate) fn layout(id: &str) -> SessionLayout {
    SessionLayout {
        suffix: format!("{id}.jsonl"),
        exact_name: true,
        max_depth: 0,
        skip_directory: None,
    }
}

pub(crate) fn header(reader: &mut impl BufRead, id: &str) -> Option<(String, String)> {
    let header: Value = serde_json::from_str(&complete_line(reader)?).ok()?;
    if header["type"] != "session" {
        return None;
    }
    header_identity(
        header["id"].as_str()?,
        header["cwd"].as_str()?,
        id,
        safe_session_id,
    )
}

fn role(value: &Value) -> &str {
    value["message"]["role"].as_str().unwrap_or_default()
}

/// The words of a record's content.
pub(crate) fn text(value: &Value) -> String {
    let blocks = value["message"]["content"].as_array().into_iter().flatten();
    let texts = blocks.filter(|block| block["type"] == "text");
    let texts: Vec<&str> = texts.filter_map(|block| block["text"].as_str()).collect();
    texts.join("\n")
}

/// The name Vendetta gave the prompt when it sent it.
pub(crate) fn given_name(value: &Value) -> Option<String> {
    let name = value["vendetta"].as_str()?;
    (!name.is_empty() && name.len() <= MAX_MESSAGE_ID_BYTES).then(|| name.to_owned())
}

/// The pictures of a prompt, but those that can't be read: each is there before its record.
pub(crate) fn pictures(value: &Value, folder: Option<&Path>) -> Vec<MessageImage> {
    let content = vendetta_omp_records::reminder_content(value).and_then(Value::as_array);
    let blocks = content.into_iter().flatten();
    let pictures = blocks.filter(|block| block["type"] == "image");
    pictures
        .filter_map(|block| picture(block, folder?))
        .collect()
}

fn picture(block: &Value, folder: &Path) -> Option<MessageImage> {
    let name = block["data"].as_str()?;
    let (hash, ending) = name.split_once('.')?;
    let is_name = hash.len() == 64
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        && matches!(ending, "png" | "jpg" | "webp");
    let path = folder.join(name);
    let metadata = is_name.then(|| fs::symlink_metadata(&path).ok()).flatten();
    metadata.filter(|found| found.is_file() && found.len() <= MAX_IMAGE_BYTES as u64)?;
    Some(MessageImage {
        mime_type: block["mimeType"].as_str()?.to_owned(),
        data: STANDARD.encode(fs::read(path).ok()?),
    })
}

/// What the owner ran with `!`.
pub(crate) fn other_forms(value: &Value) -> Vec<OtherForm> {
    let command = (role(value) == "bashExecution").then(|| value["message"]["command"].as_str());
    let command = command.flatten().into_iter();
    command
        .map(|command| OtherForm::Command(format!("!{command}")))
        .collect()
}

pub(crate) fn hidden_input(value: &Value) -> Option<HiddenInput> {
    let message = &value["message"];
    match role(value) {
        "assistant" if message["stopReason"] == "aborted" => Some(HiddenInput::Interrupt),
        "skill" => Some(HiddenInput::Owner),
        "followUp" => {
            let job = message["job"].as_str().unwrap_or_default().to_owned();
            Some(HiddenInput::FollowUp(vec![job]))
        }
        _ => None,
    }
}

/// A skill the owner called.
pub(crate) fn command_typed(value: &Value) -> Option<String> {
    let name = value["message"]["name"].as_str()?;
    (role(value) == "skill").then(|| format!("/{name}"))
}

pub(crate) fn noted(input: &HiddenInput) -> Option<Noted> {
    match input {
        HiddenInput::Interrupt => Some(Noted::Interrupted),
        HiddenInput::FollowUp(_) => Some(Noted::FollowUp),
        _ => None,
    }
}

/// Whether a prompt nothing was taken from has something in it, as a file that is no picture.
pub(crate) fn holds_words(value: &Value) -> bool {
    let content = vendetta_omp_records::reminder_content(value).and_then(Value::as_array);
    content.is_some_and(|blocks| !blocks.is_empty())
}

/// The records that are nobody's words.
pub(crate) fn quiet(value: &Value) -> bool {
    match role(value) {
        "assistant" | "followUp" => true,
        "toolResult" => {
            value["message"]["toolName"] != QUESTION && value["message"]["declined"] != true
        }
        _ => value["type"] == "session",
    }
}

pub(crate) fn asks(name: &str) -> Option<Asks> {
    (name == QUESTION).then_some(Asks::Question)
}

pub(crate) fn asked(name: &str, input: &Value) -> Option<String> {
    asks(name)?;
    let questions = input["questions"].as_array()?.iter();
    let asked = questions.filter_map(|question| {
        let mut asked = format!("**{}**", question["question"].as_str()?.trim());
        let options = question["options"].as_array().into_iter().flatten();
        for (at, option) in options.enumerate() {
            let break_ = if at == 0 { "\n\n" } else { "\n" };
            asked += &format!("{break_}- {}", option["label"].as_str()?);
            let more = option["description"].as_str().unwrap_or_default().trim();
            if !more.is_empty() {
                asked += &format!(": {more}");
            }
        }
        Some(asked)
    });
    let asked = asked.collect::<Vec<_>>().join("\n\n");
    (!asked.is_empty()).then_some(asked)
}

/// The answers of a question's result, a line for each question that got one.
pub(crate) fn answer(value: &Value, id: &str) -> Option<String> {
    if vendetta_omp_records::result_ids(value) != [id] {
        return None;
    }
    let given = value["message"]["answers"].as_array()?.iter();
    let given = given.map(|chosen| {
        let chosen = chosen.as_array().into_iter().flatten();
        let chosen: Vec<&str> = chosen.filter_map(Value::as_str).collect();
        chosen.join(", ")
    });
    let given: Vec<String> = given.filter(|chosen| !chosen.is_empty()).collect();
    (!given.is_empty()).then(|| given.join("\n"))
}

/// A call the owner declined says so; one allowed says nothing.
pub(crate) fn decided(value: &Value, id: &str) -> Option<Decided> {
    let declined = value["message"]["declined"] == true;
    (declined && vendetta_omp_records::result_ids(value) == [id]).then_some(Decided {
        allowed: false,
        by: DecidedBy::Owner,
    })
}

pub(crate) fn parse_final(value: &Value, context: &ParseContext<'_>) -> Option<Message> {
    if !vendetta_omp_records::is_final(value) {
        return None;
    }
    let blocks = value["message"]["content"].as_array()?.iter();
    let texts = blocks.filter(|block| block["type"] == "text");
    let text: String = texts.filter_map(|block| block["text"].as_str()).collect();
    if text.trim().is_empty() {
        return None;
    }
    let id = value["id"].as_str().filter(|id| !id.is_empty());
    let id = id.filter(|id| id.len() <= MAX_MESSAGE_ID_BYTES);
    Some(Message {
        id: id.map_or_else(
            || fallback_id("opencode", context.line_start, context.line_hash),
            str::to_owned,
        ),
        text,
        images: Vec::new(),
        image_refs: Vec::new(),
        final_reference: None,
        schedule_run: None,
        error: false,
        record: None,
    })
}
