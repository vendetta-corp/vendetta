//! A provider's permission dialog as both apps' card shows it: the tool and
//! what the call is for, its command folded to a few lines, an edit as the
//! lines it takes out and puts in, why the provider asks, and once answered
//! one quiet line saying how it ended. Approvals in a row show as one group.
//! A card that can no longer be answered from its buttons says how it still
//! can be, or why not (`answerable_note`), as a question's card does.
use crate::markdown::{self, ToolKind};
use serde::{Deserialize, Serialize};
use vendetta_app_wire::{AnswerBy, Answerable, Approval, ApprovalDecision, UnanswerableReason};

/// Lines a command or an edit shows before it is opened.
pub const FOLDED_LINES: usize = 4;

/// One line of an edit: taken out (`-`), put in (`+`), or kept around them (` `).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct DiffLine {
    pub sign: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ApprovalCard {
    /// For the tool's icon.
    pub kind: ToolKind,
    pub tool: String,
    /// The card's headline: what the call is for, else its file's name, else
    /// the tool.
    pub title: String,
    /// The command or other argument, whole.
    pub code: Option<String>,
    /// Its first lines, when it has more than a folded card shows.
    pub code_folded: Option<String>,
    /// The file it touches.
    pub path: Option<String>,
    /// An edit's lines; a write's are all put in.
    pub diff: Vec<DiffLine>,
    /// How many of `diff` show before the card is opened; all when it is short.
    pub diff_folded: u32,
    pub reason: Option<String>,
    /// While the dialog is open, the owner can answer it.
    pub open: bool,
    /// How it ended, as the folded line says: `Allowed · runs once`, `Denied`, `Closed`.
    pub outcome: Option<String>,
    /// How it can still be answered, or why not, once its buttons went
    /// without an answer from here.
    pub note: Option<String>,
}

/// Where a message sits in a run of approvals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum GroupPlace {
    /// Not an approval.
    None,
    Alone,
    First,
    Middle,
    Last,
}

/// The line a question's or approval's card shows once it can no longer be
/// answered from its buttons: how it still can be, or why not. None while
/// it can be answered now.
pub fn answerable_note(answerable: Option<&Answerable>) -> Option<String> {
    let answerable = answerable?;
    let note = match (answerable.by, answerable.reason) {
        (AnswerBy::Now, _) => return None,
        (AnswerBy::Message, _) | (_, Some(UnanswerableReason::Exited)) => {
            "The agent exited. Send a message to continue its conversation."
        }
        (_, Some(UnanswerableReason::Restarted)) => "No longer answerable: the agent restarted.",
        (_, Some(UnanswerableReason::VendettaRestarted)) => {
            "No longer answerable: Vendetta restarted. One still open is asked again."
        }
        (_, Some(UnanswerableReason::Answered)) => "No longer answerable: it was answered already.",
        (_, Some(UnanswerableReason::Unreachable)) => {
            "No longer answerable from here: answer it in the agent's terminal."
        }
        (_, Some(UnanswerableReason::Closed) | None) => {
            "No longer answerable: it closed or changed in the agent's terminal."
        }
    };
    Some(note.to_owned())
}

pub fn outcome(decision: ApprovalDecision) -> &'static str {
    match decision {
        ApprovalDecision::Allowed => "Allowed · runs once",
        ApprovalDecision::Denied => "Denied",
        ApprovalDecision::Closed => "Closed",
    }
}

fn file_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

fn lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// An edit's lines: the ones it changes, with one kept line on each side.
pub fn diff(old: Option<&str>, new: Option<&str>) -> Vec<DiffLine> {
    let line = |sign: &str, text: &str| DiffLine {
        sign: sign.into(),
        text: text.into(),
    };
    let old = old.map(lines).unwrap_or_default();
    let new = new.map(lines).unwrap_or_default();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = Vec::new();
    if head > 0 {
        out.push(line(" ", old[head - 1]));
    }
    out.extend(
        old[head..old.len() - tail]
            .iter()
            .map(|text| line("-", text)),
    );
    out.extend(
        new[head..new.len() - tail]
            .iter()
            .map(|text| line("+", text)),
    );
    if tail > 0 {
        out.push(line(" ", old[old.len() - tail]));
    }
    out
}

pub fn card(approval: &Approval) -> ApprovalCard {
    let text = |value: &Option<String>| value.clone().filter(|text| !text.trim().is_empty());
    let code = text(&approval.code);
    let path = text(&approval.path);
    let code_folded = code.as_deref().and_then(|code| {
        let lines = lines(code);
        (lines.len() > FOLDED_LINES).then(|| lines[..FOLDED_LINES].join("\n"))
    });
    let diff = if approval.old.is_some() || approval.new.is_some() {
        diff(approval.old.as_deref(), approval.new.as_deref())
    } else {
        Vec::new()
    };
    let diff_folded = if diff.len() > FOLDED_LINES + 2 {
        FOLDED_LINES
    } else {
        diff.len()
    } as u32;
    let title = text(&approval.title)
        .or_else(|| path.as_deref().map(|path| file_name(path).to_owned()))
        .unwrap_or_else(|| approval.tool.clone());
    ApprovalCard {
        kind: markdown::tool_kind(&approval.tool),
        tool: approval.tool.clone(),
        title,
        code,
        code_folded,
        path,
        diff,
        diff_folded,
        reason: text(&approval.reason),
        open: approval.decision.is_none(),
        outcome: approval
            .decision
            .map(|decision| outcome(decision).to_owned()),
        note: answerable_note(approval.answerable.as_ref()),
    }
}

/// Where each message sits among approvals next to it: the flags say which
/// messages, in the order shown, are approvals.
pub fn group_places(approvals: &[bool]) -> Vec<GroupPlace> {
    (0..approvals.len())
        .map(|index| {
            if !approvals[index] {
                return GroupPlace::None;
            }
            let before = index > 0 && approvals[index - 1];
            let after = approvals.get(index + 1).copied().unwrap_or(false);
            match (before, after) {
                (false, false) => GroupPlace::Alone,
                (false, true) => GroupPlace::First,
                (true, true) => GroupPlace::Middle,
                (true, false) => GroupPlace::Last,
            }
        })
        .collect()
}
