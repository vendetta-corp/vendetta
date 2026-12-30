//! What the message log keeps of agy's records beside its prompts and replies: which call a step
//! answers, questions and their answers, what was refused, and the files of a conversation.

use crate::{index, jobs};
use serde_json::{Map, Value, json};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use vendetta_harness::{
    HiddenInput,
    wire::{Asks, Decided, DecidedBy, Noted},
};

const ASK: &str = "ask_question";
/// What agy says for the answer to a question that was passed over.
const SKIPPED: &str = "User Skipped";
const DENIED: &str = "user denied permission";
/// The most steps looked back over for the call one answers: more than a reply makes calls.
const MAX_STEPS: usize = 256;
/// Set on a step's record by [`placed`]: the id of the call it answers, and that call.
const CALL: &str = "vendetta_call";
const CALLED: &str = "vendetta_called";

/// The id of a reply, of which agy records none. A step's number alone names none: after a
/// `/rewind` agy goes on in the same file with the numbers from there again.
pub(crate) fn reply_id(reply: &Value) -> Option<String> {
    let at = reply["created_at"].as_str()?;
    let step = reply["step_index"].as_u64()?;
    Some(format!("agy-{at}-{step}"))
}

/// The name the words of a reply's row `id` have in the history: they come after its thoughts.
pub(crate) fn words_source(id: &str, row: &Value) -> String {
    let thinks = row["thinking"].as_str();
    let thoughts = usize::from(thinks.is_some_and(|text| !text.trim().is_empty()));
    vendetta_harness::wire::row_source(id, thoughts)
}

/// The id of a reply's call, of which agy records none either: the reply's, and the call's place.
pub(crate) fn call_id(reply: &Value, index: usize) -> String {
    let at = reply["created_at"].as_str().unwrap_or_default();
    let step = reply["step_index"].as_u64().unwrap_or_default();
    format!("agy-{at}-{step}-{index}")
}

/// A step's record with the call it answers, which only its place says: the steps of a reply's
/// calls follow it in their order. `before` reads the records before it, the nearest first.
pub(crate) fn placed(mut value: Value, before: &mut dyn FnMut() -> Option<Value>) -> Value {
    let Some(step) = value["step_index"]
        .as_u64()
        .filter(|_| value["type"] == "GENERIC")
    else {
        return value;
    };
    for back in 0..MAX_STEPS {
        let Some(mut earlier) = before() else { break };
        if earlier["type"] == "GENERIC" {
            continue;
        }
        let follows = earlier["step_index"].as_u64() == step.checked_sub(back as u64 + 1);
        if follows && !earlier["tool_calls"][back].is_null() {
            value[CALL] = call_id(&earlier, back).into();
            value[CALLED] = earlier["tool_calls"][back].take();
        }
        break;
    }
    value
}

pub(crate) fn answered(value: &Value) -> Option<&str> {
    value[CALL].as_str()
}

pub(crate) fn failed(value: &Value) -> bool {
    matches!(
        value["status"].as_str(),
        Some("ERROR" | "INVALID" | "CANCELED")
    ) || value["exit_code"].as_i64().is_some_and(|code| code != 0)
}

pub(crate) fn asks(name: &str) -> Option<Asks> {
    (name == ASK).then_some(Asks::Question)
}

fn questions(input: &Value) -> impl Iterator<Item = &str> {
    let questions = input["questions"].as_array().into_iter().flatten();
    questions.map(|question| question["question"].as_str().unwrap_or_default().trim())
}

pub(crate) fn asked(name: &str, input: &Value) -> Option<String> {
    asks(name)?;
    let options = |at: usize| input["questions"][at]["options"].as_array();
    let asked = questions(input).enumerate().map(|(at, question)| {
        let options = options(at).into_iter().flatten().filter_map(Value::as_str);
        let options: Vec<String> = options.map(|option| format!("- {option}")).collect();
        match options.is_empty() {
            true => format!("**{question}**"),
            false => format!("**{question}**\n\n{}", options.join("\n")),
        }
    });
    let asked = asked.collect::<Vec<_>>().join("\n\n");
    (!asked.is_empty()).then_some(asked)
}

/// What the owner answered, a line `A1: …` for each question; none of those passed over.
pub(crate) fn answer(value: &Value, id: &str) -> Option<String> {
    let called = &value[CALLED];
    if answered(value) != Some(id) || called["name"] != ASK || value["status"] != "DONE" {
        return None;
    }
    let content = format!("\n{}", value["content"].as_str()?);
    let (_, mut rest) = content.split_once("\nA1: ")?;
    let questions: Vec<&str> = questions(&called["args"]).collect();
    let mut given = Vec::new();
    for (at, question) in questions.iter().enumerate() {
        let next = format!("\nA{}: ", at + 2);
        // The last has all that is left: an answer may have lines of its own.
        let split = (at + 1 < questions.len())
            .then(|| rest.split_once(&next))
            .flatten();
        let (said, after) = split.unwrap_or((rest, ""));
        rest = after;
        let said = said.trim();
        if !said.is_empty() && said != SKIPPED {
            given.push((*question, said));
        }
    }
    match (&given[..], questions.len()) {
        ([], _) => None,
        ([(_, said)], 1) => Some((*said).to_owned()),
        _ => {
            let lines = given.iter().map(|(asked, said)| format!("{asked} {said}"));
            Some(lines.collect::<Vec<_>>().join("\n"))
        }
    }
}

/// agy records only a refusal: a call that was allowed looks like one nobody was asked about.
pub(crate) fn decided(value: &Value, id: &str) -> Option<Decided> {
    (answered(value) == Some(id) && denied(value)).then_some(Decided {
        allowed: false,
        by: DecidedBy::Owner,
    })
}

/// `permission check failed for command "…": user denied permission …`, whose quoted part is the
/// agent's and may say anything.
fn denied(value: &Value) -> bool {
    let error = value["error"].as_str().unwrap_or_default();
    let error = error.lines().next().unwrap_or_default();
    let why = error.rsplit_once("\": ").map_or(error, |(_, why)| why);
    value["status"] == "ERROR" && why.starts_with(DENIED)
}

/// Whether a record is a reply the owner stopped while it was written.
pub(crate) fn stopped(value: &Value) -> bool {
    value["type"] == "PLANNER_RESPONSE"
        && value["status"] == "ERROR"
        && value["error"] == "context canceled by user"
}

/// Whether a record is a step or a reply that was cut short. The last of a conversation, it rests.
pub(crate) fn cut_short(value: &Value) -> bool {
    value["status"] == "CANCELED" || stopped(value)
}

fn is_hooks(value: &Value) -> bool {
    let content = value["content"].as_str().unwrap_or_default();
    content.contains("system message was injected by ")
        || content.contains("Stop hook blocked termination:")
}

/// agy cancels steps of its own too, and the turn goes on: only a cancelled reply says that the
/// owner stopped it. What a hook adds is context.
pub(crate) fn noted(value: &Value, input: &HiddenInput) -> Option<Noted> {
    match input {
        HiddenInput::Interrupt => Some(Noted::Interrupted),
        HiddenInput::FollowUp(_) => Some(Noted::FollowUp),
        HiddenInput::Wake if !is_hooks(value) => Some(Noted::Woken),
        _ => None,
    }
}

/// The records that are surely nobody's words. A message agy brings may be another agent's.
pub(crate) fn quiet(value: &Value) -> bool {
    match value["type"].as_str().unwrap_or_default() {
        "PLANNER_RESPONSE" | "CHECKPOINT" | "ERROR_MESSAGE" => true,
        "SYSTEM_MESSAGE" => is_hooks(value) || jobs::told_over(value).is_some(),
        "GENERIC" => answered(value).is_some() && value[CALLED]["name"] != ASK && !denied(value),
        _ => false,
    }
}

/// Whether a record nothing was taken from is of a kind not known here, and has something in it.
pub(crate) fn holds_words(value: &Value) -> bool {
    let known = [
        "PLANNER_RESPONSE",
        "CHECKPOINT",
        "ERROR_MESSAGE",
        "SYSTEM_MESSAGE",
        "GENERIC",
    ];
    let kind = value["type"].as_str().unwrap_or_default();
    let content = value["content"].as_str().unwrap_or_default();
    !known.contains(&kind) && !crate::request(content).trim().is_empty()
}

/// Its entry in the index all conversations share, as a file of its own in the folder agy gives
/// each to work in.
const ENTRY: &str = "scratch/.vendetta-index.json";

/// Beside the transcript: the plans and pictures agy made, those its records name, and its entry
/// in the index. Not the transcript's pieces and what tools gave back, which it has whole.
pub(crate) fn session_files(transcript: &Path, id: &str) -> (PathBuf, Vec<PathBuf>) {
    let Some(folder) = transcript.ancestors().nth(3) else {
        return (transcript.to_owned(), Vec::new());
    };
    let mut beside: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .collect();
    beside.push(folder.join(".system_generated/logs/media"));
    let entry = folder.join(ENTRY);
    let index = folder
        .ancestors()
        .nth(2)
        .map(|data| data.join(index::INDEX));
    let scratch = folder.join("scratch");
    let kind = |path: &Path| match fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found.file_type())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    // Its agent can put anything there: a link or a pipe is neither read, written nor copied.
    if !kind(&scratch).is_ok_and(|kind| kind.is_none_or(|kind| kind.is_dir()))
        || !kind(&entry).is_ok_and(|kind| kind.is_none_or(|kind| kind.is_file()))
    {
        return (folder.to_owned(), beside);
    }
    // One that cannot be read now stays as it was last.
    if let Some(Ok(Some(row))) = index.map(|index| index::row(&index, id)) {
        let row = json!(row.into_iter().collect::<Map<_, _>>()).to_string();
        let known = vendetta_safe_fs::read_regular_bytes(&entry, row.len() as u64);
        if known.ok().as_deref() != Some(row.as_bytes())
            && let Err(error) = write_entry(&entry, &row)
        {
            eprintln!("agy: a conversation's index entry could not be written: {error}");
        }
    }
    beside.push(entry);
    (folder.to_owned(), beside)
}

fn write_entry(path: &Path, row: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    vendetta_safe_fs::write_private(path, row.as_bytes())
}
