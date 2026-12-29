//! A provider's permission dialog as both apps' card shows it: the tool and
//! what the call is for, its command folded to a few lines, an edit as the
//! lines it takes out and puts in, its other arguments, why the provider asks,
//! and once answered one quiet line saying how it ended. A card that can't show
//! all of the call says so, and its Allow asks first. Approvals in a row show
//! as one group in the chooser.
//! A card that can no longer be answered from its buttons says how it still
//! can be, or why not (`answerable_note`), as a question's card does.
use crate::markdown::{self, ToolKind};
use crate::secret_card::visible;
use serde::{Deserialize, Serialize};
use vendetta_app_wire::{
    AlwaysAllow, AnswerBy, Answerable, Approval, ApprovalDecision, UnanswerableReason,
};

/// An open dialog's line where only the agent's terminal can answer it.
pub const TERMINAL_NOTE: &str =
    "Answer it in the agent's terminal. Messages you send wait until its call is done.";

/// Lines a command or an edit shows before it is opened: what is allowed is
/// read whole wherever it can be.
pub const FOLDED_LINES: usize = 12;
/// Lines a fold hides at least: fewer show at once.
const LEAST_HIDDEN: usize = 3;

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
    /// The call's other arguments, `name: value` a line each.
    pub args: Option<String>,
    /// Its first lines, as `code_folded`.
    pub args_folded: Option<String>,
    /// The agent's plan, whole, in Markdown: its buttons approve or reject exactly this, and
    /// Reject takes the owner's words (its press's `value`).
    pub plan: Option<String>,
    /// Some of the call is not on the card: what it says of that, and what its Allow asks first.
    pub partial: Option<PartialWords>,
    /// Always allow, when the dialog offers it and can be answered here.
    pub always: Option<AlwaysWords>,
    /// Whether Deny (or a plan's Reject) takes the owner's words as its press's `value`.
    pub deny_words: bool,
    pub reason: Option<String>,
    /// The subagent whose call asks, by its task.
    pub agent: Option<String>,
    /// While the dialog is open; its buttons answer it, unless `note` says
    /// only the terminal does.
    pub open: bool,
    /// How it ended, as the folded line says: `Allowed · runs once`, `Denied`, `Closed`.
    pub outcome: Option<String>,
    /// How it can still be answered, or why not, once its buttons went
    /// without an answer from here.
    pub note: Option<String>,
}

impl ApprovalCard {
    /// Whether some of it shows only once the card is opened.
    pub fn folds(&self) -> bool {
        self.code_folded.is_some()
            || self.args_folded.is_some()
            || (self.diff_folded as usize) < self.diff.len()
    }
}

/// The words of a card that can't show all of its call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PartialWords {
    pub note: String,
    /// The question over Allow, once pressed; `note` stands beneath it.
    pub confirm: String,
}

/// Always allow on a permission dialog that offers it: its button's label,
/// what pressing it allows from then on, what its press sends, and the
/// question over confirming it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct AlwaysWords {
    /// The button's words ("Always allow").
    pub label: String,
    /// What is allowed from then on, and where that is saved: shown whole before confirming.
    pub says: String,
    /// What its press sends.
    pub data: String,
    /// The question over confirming it; names the partial call too when the card can't show all of it.
    pub confirm: String,
}

/// Where a message sits in a run of approvals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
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

/// An edit's lines: the ones it changes, with one kept line on each side. A last line's end is a
/// line of its own only where the edit adds it or takes it out.
pub fn diff<'a>(old: Option<&'a str>, new: Option<&'a str>) -> Vec<DiffLine> {
    let line = |sign: &str, text: &str| DiffLine {
        sign: sign.into(),
        text: text.into(),
    };
    let mut texts = [old, new].into_iter().flatten();
    let ended = texts.all(|text| text.ends_with('\n'));
    let lines = |text: &'a str| lines(text.strip_suffix('\n').filter(|_| ended).unwrap_or(text));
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

pub fn card(approval: &Approval, always: Option<&AlwaysAllow>, deny_words: bool) -> ApprovalCard {
    if approval.plan {
        let whole = Approval {
            tool: "Plan".into(),
            title: None,
            code: None,
            plan: false,
            ..approval.clone()
        };
        return ApprovalCard {
            kind: markdown::tool_kind(&approval.tool),
            plan: approval.code.as_deref().map(visible),
            outcome: approval.decision.map(|decision| {
                match decision {
                    ApprovalDecision::Allowed => "Approved",
                    ApprovalDecision::Denied => "Rejected",
                    ApprovalDecision::Closed => outcome(decision),
                }
                .to_owned()
            }),
            ..card(&whole, None, true)
        };
    }
    let text = |value: &Option<String>| {
        let value = value.as_deref().filter(|text| !text.trim().is_empty());
        value.map(visible)
    };
    let folded = |text: Option<&str>| {
        let lines = lines(text?);
        folds(lines.len()).then(|| lines[..FOLDED_LINES].join("\n"))
    };
    let code = text(&approval.code);
    let path = text(&approval.path);
    let args = text(&approval.args);
    let (old, new) = (
        approval.old.as_deref().map(visible),
        approval.new.as_deref().map(visible),
    );
    let diff = if old.is_some() || new.is_some() {
        diff(old.as_deref(), new.as_deref())
    } else {
        Vec::new()
    };
    let diff_folded = if folds(diff.len()) {
        FOLDED_LINES
    } else {
        diff.len()
    } as u32;
    let title = text(&approval.title)
        .or_else(|| path.as_deref().map(|path| file_name(path).to_owned()))
        .unwrap_or_else(|| visible(&approval.tool));
    let open = approval.decision.is_none();
    let note = if approval.terminal && open {
        Some(TERMINAL_NOTE.to_owned())
    } else {
        answerable_note(approval.answerable.as_ref())
    };
    let answerable = open && note.is_none();
    let always = always
        .filter(|_| answerable)
        .filter(|a| !a.data.is_empty() && !a.says.trim().is_empty())
        .map(|a| AlwaysWords {
            label: "Always allow".into(),
            says: visible(&a.says),
            data: a.data.clone(),
            confirm: if approval.partial {
                "Always allow a request you can't see all of?".into()
            } else {
                "Always allow this?".into()
            },
        });
    ApprovalCard {
        kind: markdown::tool_kind(&approval.tool),
        tool: visible(&approval.tool),
        title,
        code_folded: folded(code.as_deref()),
        code,
        path,
        diff,
        diff_folded,
        args_folded: folded(args.as_deref()),
        args,
        plan: None,
        partial: approval.partial.then(|| PartialWords {
            note: "Not all of this request is shown here. The agent's terminal shows it whole."
                .into(),
            confirm: "Allow a request you can't see all of?".into(),
        }),
        always,
        deny_words: answerable && deny_words,
        reason: text(&approval.reason),
        agent: text(&approval.agent),
        open,
        outcome: approval
            .decision
            .map(|decision| outcome(decision).to_owned()),
        note,
    }
}

fn folds(lines: usize) -> bool {
    lines >= FOLDED_LINES + LEAST_HIDDEN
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
