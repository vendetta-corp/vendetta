//! What the message log keeps of omp's records beside its prompts and replies: the owner's own
//! commands, questions and their answers, what was noted meanwhile, and the files a session names.

use crate::records;
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Mutex,
};
use vendetta_harness::{
    HiddenInput, OtherForm,
    wire::{Asks, Decided, DecidedBy, Noted},
};

const ASK: &str = "ask";

/// The text of a content that is a string or blocks.
pub(crate) fn text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            let texts = blocks.iter().filter_map(|block| block["text"].as_str());
            texts.collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

/// What the owner ran with `!` and `$`, and another agent's message.
pub(crate) fn other_forms(value: &Value) -> Vec<OtherForm> {
    let message = &value["message"];
    let form = match (value["type"].as_str(), message["role"].as_str()) {
        (Some("message"), Some("bashExecution")) => message["command"]
            .as_str()
            .map(|command| OtherForm::Command(format!("!{command}"))),
        (Some("message"), Some("pythonExecution")) => message["code"]
            .as_str()
            .map(|code| OtherForm::Command(format!("${code}"))),
        (Some("custom_message"), _) if value["customType"] == "irc:incoming" => {
            Some(OtherForm::Told(text(&value["content"])))
        }
        _ => None,
    };
    form.into_iter().collect()
}

/// A skill the owner called, as typed.
pub(crate) fn command_typed(value: &Value) -> Option<String> {
    if value["type"] != "custom_message" || value["customType"] != "skill-prompt" {
        return None;
    }
    let details = &value["details"];
    if let Some(prompt) = details["prompt"].as_str().filter(|text| !text.is_empty()) {
        return Some(prompt.to_owned());
    }
    let arguments = details["args"].as_str().unwrap_or_default();
    let typed = format!("/skill:{} {arguments}", details["name"].as_str()?);
    Some(typed.trim_end().to_owned())
}

/// Most of omp's messages of its own are context beside a prompt, or a nudge in a turn at work.
pub(crate) fn noted(value: &Value, input: &HiddenInput) -> Option<Noted> {
    match input {
        HiddenInput::Interrupt | HiddenInput::StepStop => Some(Noted::Interrupted),
        HiddenInput::FollowUp(_) => Some(Noted::FollowUp),
        HiddenInput::Wake => match value["customType"].as_str()? {
            "launch-completion" => Some(Noted::FollowUp),
            "autoresearch-resume"
            | "goal-continuation"
            | "plan-yolo-handoff"
            | "prewalk-continue" => Some(Noted::Woken),
            _ => None,
        },
        HiddenInput::Owner | HiddenInput::Command => None,
    }
}

/// Whether a user's record that nothing was taken from has something in it.
pub(crate) fn holds_words(value: &Value) -> bool {
    records::reminder_content(value).is_some_and(|content| match content {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(blocks) => blocks.iter().any(|block| {
            block["type"] != "text"
                || block["text"]
                    .as_str()
                    .is_none_or(|text| !text.trim().is_empty())
        }),
        _ => true,
    })
}

/// The kinds of record that are nobody's words. One that is not known is not listed, nor one that
/// may say what the owner did.
pub(crate) fn quiet(value: &Value) -> bool {
    match value["type"].as_str().unwrap_or_default() {
        "session"
        | "title"
        | "title_change"
        | "branch_summary"
        | "compaction"
        | "credential_pin"
        | "model_change"
        | "model_usage"
        | "service_tier_change"
        | "thinking_level_change"
        | "ttsr_injection" => true,
        "custom" => matches!(
            value["customType"].as_str(),
            Some(
                "session_activation"
                    | "session_exit"
                    | "system-prompt-digest"
                    | "todo_hud_state"
                    | "tool_approval_requested"
                    | "tool_execution_start"
            )
        ),
        "custom_message" => matches!(
            value["customType"].as_str(),
            Some(
                "async-result"
                    | "checkpoint-active-reminder"
                    | "eval-state-context"
                    | "launch-completion"
                    | "lsp-late-diagnostic"
                    | "mid-run-todo-nudge"
                    | "resolve-reminder"
                    | "session-stop-continuation"
                    | "todo-error-reminder"
                    | "tool-roster-notice"
                    | "ttsr-injection"
                    | "xdev-mount-notice"
            )
        ),
        "message" => match value["message"]["role"].as_str() {
            Some("assistant") => true,
            Some("toolResult") => {
                value["message"]["toolName"] != ASK && !by_user(&text(&value["message"]["content"]))
            }
            _ => false,
        },
        _ => false,
    }
}

/// Whether a result's text may say what the owner decided.
fn by_user(text: &str) -> bool {
    text.to_lowercase().contains("user")
}

pub(crate) fn asks(name: &str) -> Option<Asks> {
    (name == ASK).then_some(Asks::Question)
}

/// The questions of an `ask` call: a list, or from omp 19 on a form in HTML, by its words.
pub(crate) fn asked(name: &str, input: &Value) -> Option<String> {
    asks(name)?;
    let asked = match input["questions"].as_array() {
        Some(questions) => {
            let questions = questions.iter().filter_map(|question| {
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
            questions.collect::<Vec<_>>().join("\n\n")
        }
        None => words_of(input["html"].as_str()?),
    };
    Some(asked).filter(|asked| !asked.trim().is_empty())
}

/// The text of HTML, a paragraph for each run of it between tags.
fn words_of(html: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    for piece in html.split('<') {
        // What comes before the first tag has none.
        let text = piece.split_once('>').map_or(piece, |(_, text)| text);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            words.push(text);
        }
    }
    let text = words.join("\n\n");
    [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&nbsp;", " "),
        ("&amp;", "&"),
    ]
    .iter()
    .fold(text, |text, (name, is)| text.replace(name, is))
}

/// What the owner answered, which omp keeps beside the words for the model. None of what omp chose
/// itself once its time was over, or when the owner would rather talk.
pub(crate) fn answer(value: &Value, id: &str) -> Option<String> {
    let message = &value["message"];
    if records::result_ids(value) != [id]
        || message["toolName"] != ASK
        || message["isError"] == true
    {
        return None;
    }
    let details = &message["details"];
    if details["chatRedirect"] == true || details["timedOut"] == true {
        return None;
    }
    let mut given: Vec<(&str, String)> = Vec::new();
    if let Some(answers) = details["answers"].as_array() {
        let notes = details["notes"].as_array();
        for answer in answers {
            let question = answer["question"].as_str().unwrap_or_default();
            let mut said = vec![answer["answer"].as_str().unwrap_or_default().to_owned()];
            let own = notes.into_iter().flatten();
            for note in own.filter(|note| note["name"] == answer["name"]) {
                let text = note["text"].as_str().unwrap_or_default();
                said.push(match note["option"].as_str() {
                    Some(option) if note["unchosen"] == true => format!("{option}: {text}"),
                    _ => text.to_owned(),
                });
            }
            given.push((question, lines(said)));
        }
    } else {
        let results = match details["results"].as_array() {
            Some(results) => results.iter().collect(),
            None => vec![details],
        };
        for result in results.into_iter().filter(|one| one["timedOut"] != true) {
            let chosen = result["selectedOptions"].as_array().into_iter().flatten();
            let chosen: Vec<&str> = chosen.filter_map(Value::as_str).collect();
            let own = |name: &str| result[name].as_str().unwrap_or_default().to_owned();
            let said = lines(vec![chosen.join(", "), own("customInput"), own("note")]);
            given.push((result["question"].as_str().unwrap_or_default(), said));
        }
    }
    given.retain(|(_, said)| !said.is_empty());
    match &given[..] {
        [] => None,
        [(_, said)] => Some(said.clone()),
        _ => {
            let lines = given.iter().map(|(asked, said)| format!("{asked} {said}"));
            Some(lines.collect::<Vec<_>>().join("\n"))
        }
    }
}

fn lines(mut said: Vec<String>) -> String {
    said.retain(|said| !said.trim().is_empty());
    said.join("\n")
}

/// A call the owner denied has these words alone for its result.
pub(crate) fn decided(value: &Value, id: &str) -> Option<Decided> {
    let message = &value["message"];
    let denied = format!(
        "Tool call denied by user: {}",
        message["toolName"].as_str()?
    );
    (records::result_ids(value) == [id]
        && message["isError"] == true
        && text(&message["content"]) == denied)
        .then_some(Decided {
            allowed: false,
            by: DecidedBy::Owner,
        })
}

/// What was found in a transcript up to an offset: omp writes one anew under another inode.
#[derive(Default)]
pub(crate) struct Scan {
    /// When it was last asked for, counted up.
    pub(crate) used: u64,
    inode: u64,
    to: u64,
    blobs: BTreeSet<String>,
}

/// The transcripts read for their pictures before, by path.
static SCANS: Mutex<Option<HashMap<PathBuf, Scan>>> = Mutex::new(None);
/// More than a computer's sessions are: a listing of more would find none of them kept.
const SCANS_KEPT: usize = 4096;

/// The folder beside a transcript, of its subagents and long outputs, and the pictures that these
/// and the transcript name in the store all sessions share.
pub(crate) fn session_files(transcript: &Path) -> (PathBuf, Vec<PathBuf>) {
    let folder = transcript.parent().unwrap_or(transcript);
    let own = transcript.with_extension("");
    let sessions = folder.parent();
    let root = sessions
        .filter(|sessions| sessions.file_name().is_some_and(|name| name == "sessions"))
        .and_then(Path::parent);
    let Some(root) = root else {
        return (folder.to_owned(), vec![own]);
    };
    let mut transcripts = vec![transcript.to_owned()];
    let mut folders = vec![own.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(path),
                Ok(kind) if kind.is_file() && path.extension().is_some_and(|x| x == "jsonl") => {
                    transcripts.push(path);
                }
                _ => {}
            }
        }
    }
    let mut blobs = BTreeSet::new();
    let mut scans = SCANS.lock().unwrap_or_else(|poison| poison.into_inner());
    let scans = scans.get_or_insert_default();
    let used = 1 + scans.values().map(|scan| scan.used).max().unwrap_or(0);
    for path in transcripts {
        let scan = scans.entry(path.clone()).or_default();
        scan.used = used;
        // What could not be read now is read on from there the next time.
        let _ = scan_blobs(&path, scan);
        blobs.extend(scan.blobs.iter().map(|hash| root.join("blobs").join(hash)));
    }
    drop_oldest(scans, SCANS_KEPT);
    (root.to_owned(), std::iter::once(own).chain(blobs).collect())
}

/// Leaves the `kept` scans asked for last.
pub(crate) fn drop_oldest(scans: &mut HashMap<PathBuf, Scan>, kept: usize) {
    while scans.len() > kept {
        let oldest = scans.iter().min_by_key(|(_, scan)| scan.used);
        let Some(oldest) = oldest.map(|(path, _)| path.clone()) else {
            return;
        };
        scans.remove(&oldest);
    }
}

fn scan_blobs(path: &Path, scan: &mut Scan) -> std::io::Result<()> {
    const NAMED: &[u8] = b"blob:sha256:";
    const HASH: usize = 64;
    let mut file = File::open(path)?;
    let now = file.metadata()?;
    if now.ino() != scan.inode || now.len() < scan.to {
        *scan = Scan {
            used: scan.used,
            inode: now.ino(),
            ..Scan::default()
        };
    }
    file.seek(SeekFrom::Start(scan.to))?;
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = reader.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            return Ok(());
        }
        scan.to += count as u64;
        let mut rest = &line[..];
        while let Some(at) = memchr::memmem::find(rest, NAMED) {
            rest = &rest[at + NAMED.len()..];
            let hash = rest.get(..HASH).unwrap_or_default();
            if hash.len() == HASH
                && hash
                    .iter()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
            {
                scan.blobs
                    .insert(String::from_utf8_lossy(hash).into_owned());
            }
        }
    }
}
