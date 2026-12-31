//! What each shown message's row shows, decided once for iOS and web: which
//! card or bubble it is, the day and run it heads or ends, the quote of the
//! message it replies to, how its text collapses, and its footer. Worked out
//! with the chat's rows (`rows::chat_rows`), when its messages change; the
//! apps draw it.
use crate::approval::ApprovalCard;
use crate::excerpt;
use crate::models::{Delivery, Format, Message, Sender, origin_label};
use crate::rows::{ChatRows, is_resolved_question, same_run};
use serde::Serialize;
use std::collections::HashMap;
use vendetta_app_wire as wire;

/// Which card or bubble a message's row draws, in the order it is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum RowKind {
    Note,
    /// A prompt the owner's agent, a schedule, a plugin or Vendetta sent in the owner's place.
    Origin,
    Thinking,
    Timer,
    Alert,
    Answered,
    /// A question that takes no more answers.
    Resolved,
    ProgressCard,
    ProgressUpdate,
    Secret,
    Approval,
    /// Text and media; a question's card under it, when it has one.
    Bubble,
}

/// How a long message's text collapses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[serde(rename_all = "camelCase")]
pub enum Collapse {
    /// Markdown: whole blocks from the start ([`excerpt::LIMIT`]).
    Start,
    /// A running turn's Markdown: whole blocks from the end ([`excerpt::PROGRESS_LIMIT`]).
    End,
}

/// One shown message's row.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct MessageLook {
    pub kind: RowKind,
    /// It starts or ends a run of one sender's messages.
    pub first: bool,
    pub last: bool,
    /// The one-line preview of the message it replies to, when the chat holds
    /// it ("Message" when that has none), and who wrote that.
    pub quote: Option<String>,
    pub quote_from: Option<String>,
    /// In a group's chat, over the first of a member's messages: which member (`group::writer`).
    /// On every card of a person, whom it names in place of its origin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writer: Option<crate::group::Writer>,
    /// In a group's chat, under its words: what of it is not to be had here (`group::marks`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
    pub collapse: Option<Collapse>,
    /// Its text other than Markdown, or a voice message's or spoken reply's transcript, as it
    /// shows collapsed, when it is long enough to collapse.
    pub short: Option<String>,
    /// Its time, delivery and receipt show under it.
    pub footer: bool,
    /// "edited" shows in its footer.
    pub edited: bool,
    /// A permission dialog's card (`approval::card`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalCard>,
    /// A question that takes no more answers: what it asked (`asked::title`),
    /// for its card when no thread stands for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked: Option<String>,
    /// A question's: how it can still be answered or why not, once it takes
    /// no answer from here (`approval::answerable_note`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked_note: Option<String>,
    /// Its buttons show, to whom `sharing::allows` lets take this action
    /// (`approve` or `answer`): none when it has none or takes no answer from
    /// here now (`question::shows_buttons`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buttons: Option<String>,
    /// A live question's options, numbered with the digit key that picks each
    /// (`question::options`); none when it shows no buttons.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<crate::question::NumberedOption>,
    /// Picking an option answers at once, as its digit key does.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub submits_on_pick: bool,
    /// An answered question's one line: "You answered *Per key or per IP?* · Per key".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<crate::question::Receipt>,
    /// Each of its files' sizes, by blob id, as its row shows them beside
    /// their names (`words::file_size`).
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub sizes: HashMap<String, String>,
}

/// A time's day, by the reader's local day starts (ms, ascending), as the
/// app's calendar works them out for the chat's messages: how many start at
/// or before it. Calendar days and time zones stay with the app.
pub fn day_of(starts: &[i64]) -> impl Fn(i64) -> i64 + '_ {
    move |ts| starts.partition_point(|&start| start <= ts) as i64
}

/// What a row shows of the day: it starts one, the row before it ending on another.
pub fn days(drawn: &ChatRows, day: impl Fn(i64) -> i64) -> Vec<bool> {
    let mut before: Option<i64> = None;
    drawn
        .rows
        .iter()
        .map(|row| {
            let first = day(drawn.shown[row.messages[0]].ts);
            let starts = before != Some(first);
            before = Some(day(drawn.shown[row.messages[row.messages.len() - 1]].ts));
            starts
        })
        .collect()
}

/// Each shown message's row, in `drawn.shown`'s order. `list` is the chat's
/// whole list, where replies find what they quote; `day` a time's calendar
/// day in the reader's zone ([`day_of`]); `group` is the group whose chat it is.
pub fn looks(
    list: &[Message],
    drawn: &ChatRows,
    day: impl Fn(i64) -> i64,
    group: Option<&wire::TopicGroup>,
) -> Vec<MessageLook> {
    let mut runs = vec![(false, false); drawn.shown.len()];
    // A folded routine run stands in its card's place: an open message beside
    // it is no part of its sender run.
    let folded = |message: &Message| drawn.routine.iter().any(|run| run.id == message.id);
    let same = |a: &Message, b: &Message| !folded(a) && !folded(b) && same_run(a, b, &day);
    for (index, row) in drawn.rows.iter().enumerate() {
        let at = row.messages[0];
        let message = &drawn.shown[at];
        let single = |row: Option<&crate::rows::Row>| row.map(|r| &drawn.shown[r.messages[0]]);
        let before = index.checked_sub(1).and_then(|i| single(drawn.rows.get(i)));
        let after = single(drawn.rows.get(index + 1));
        runs[at] = (
            before.is_none_or(|b| !same(b, message)),
            after.is_none_or(|a| !same(message, a)),
        );
    }
    let mut ids: Option<HashMap<&str, &Message>> = None;
    let looks: Vec<MessageLook> = drawn
        .shown
        .iter()
        .zip(runs)
        .map(|(message, (first, last))| {
            let target = message.reply_to.as_deref().and_then(|id| {
                ids.get_or_insert_with(|| list.iter().map(|m| (m.id.as_str(), m)).collect())
                    .get(id)
                    .copied()
            });
            let mut look = look(message, target, first, last);
            look.quote_from = target.map(|target| sender_name(target, group));
            let is_card = look.kind == RowKind::Origin;
            look.writer = group
                .filter(|_| first || is_card)
                .and_then(|group| crate::group::writer(group, message));
            look.marks = group.map_or_else(Vec::new, |group| crate::group::marks(group, message));
            let said = message.in_group.as_ref();
            if target.is_none() && said.is_some_and(|said| said.re_earlier) {
                look.quote = Some(crate::group::EARLIER.to_owned());
            }
            look
        })
        .collect();
    looks
}

/// A folded run's messages' rows, in `run.messages`' order, as a shown message's
/// (`looks`): grouped with their neighbours in the run.
pub fn run_looks(
    list: &[Message],
    run: &crate::rows::RoutineRun,
    day: impl Fn(i64) -> i64,
) -> Vec<MessageLook> {
    let messages = &run.messages;
    let mut ids: Option<HashMap<&str, &Message>> = None;
    messages
        .iter()
        .enumerate()
        .map(|(i, message)| {
            let first = i
                .checked_sub(1)
                .is_none_or(|b| !same_run(&messages[b], message, &day));
            let last = messages
                .get(i + 1)
                .is_none_or(|a| !same_run(message, a, &day));
            let target = message.reply_to.as_deref().and_then(|id| {
                ids.get_or_insert_with(|| list.iter().map(|m| (m.id.as_str(), m)).collect())
                    .get(id)
                    .copied()
            });
            look(message, target, first, last)
        })
        .collect()
}

/// The action a message's buttons take, while they show to someone: to the owner in their
/// own chat; `sharing::allows` says who else.
fn buttons(message: &Message) -> Option<String> {
    let action = if message.approval.is_some() {
        "approve"
    } else {
        "answer"
    };
    crate::question::takes_answer(message, None).then(|| action.to_owned())
}

/// A question's note: how it can still be answered or why not, once it
/// takes no answer from here (`MessageLook::asked_note`).
pub fn asked_note(message: &Message) -> Option<String> {
    message
        .question
        .as_ref()
        .and_then(|q| crate::approval::answerable_note(q.answerable.as_ref()))
}

/// One message's row, `target` the message it replies to.
pub fn look(message: &Message, target: Option<&Message>, first: bool, last: bool) -> MessageLook {
    let owner = message.from == Sender::Owner;
    let kind = kind(message);
    let resolved = (kind == RowKind::Resolved)
        .then_some(message.question.as_ref())
        .flatten();
    let buttons = buttons(message);
    let live = buttons
        .is_some()
        .then_some(message.question.as_ref())
        .flatten()
        .filter(|q| !q.resolved);
    MessageLook {
        kind,
        options: live.map(crate::question::options).unwrap_or_default(),
        submits_on_pick: live.is_some_and(|q| q.submits_on_pick),
        approval: message
            .approval
            .as_ref()
            .map(|a| crate::approval::card(a, message.always.as_ref(), message.deny_words)),
        receipt: message.answered.as_ref().map(crate::question::receipt),
        asked: resolved.map(crate::asked::title),
        asked_note: asked_note(message),
        buttons,
        sizes: message
            .blobs
            .iter()
            .map(|blob| (blob.id.clone(), crate::words::file_size(blob.size.into())))
            .collect(),
        first,
        last,
        quote: target.map(quote),
        quote_from: target.map(|target| sender_name(target, None)),
        writer: None,
        marks: Vec::new(),
        collapse: match message.format {
            Format::Markdown => Some(Collapse::Start),
            Format::Progress => Some(Collapse::End),
            _ => None,
        },
        short: match message.format {
            _ if matches!(message.kind, wire::Kind::Voice | wire::Kind::Speech) => {
                message.transcript.as_deref().and_then(|t| {
                    excerpt::short(t, excerpt::TRANSCRIPT_LIMIT, excerpt::TRANSCRIPT_SLACK)
                })
            }
            // Markdown cuts at its blocks (`excerpt::cuts`).
            Format::Markdown | Format::Progress => None,
            _ => excerpt::short(&message.text, excerpt::LIMIT, excerpt::SLACK),
        },
        // A prompt that needs the owner, or that the owner took back, shows
        // its mark wherever it is in a run.
        footer: last
            || matches!(
                message.receipt,
                Some(wire::Receipt::Dropped | wire::Receipt::Cancelled)
            )
            || (owner
                && matches!(
                    message.delivery,
                    Some(Delivery::Failed | Delivery::Rejected)
                )),
        edited: message.edited.is_some()
            && !matches!(
                message.format,
                Format::Progress | Format::ProgressUpdate | Format::ProgressCard
            )
            && message.timer.is_none(),
    }
}

/// Which card or bubble it draws, as iOS chose it.
pub fn kind(message: &Message) -> RowKind {
    let owner = message.from == Sender::Owner;
    if message.note.is_some() {
        RowKind::Note
    } else if message.origin.is_some() && owner {
        RowKind::Origin
    } else if message.is_thinking {
        RowKind::Thinking
    } else if message.timer.is_some() && !owner {
        RowKind::Timer
    } else if message.alert.is_some() && !owner {
        RowKind::Alert
    } else if message.answered.is_some() {
        RowKind::Answered
    } else if is_resolved_question(message) {
        RowKind::Resolved
    } else if message.format == Format::ProgressCard && message.progress.is_some() {
        RowKind::ProgressCard
    } else if message.format == Format::ProgressUpdate && message.progress_update.is_some() {
        RowKind::ProgressUpdate
    } else if message.secret.is_some() {
        RowKind::Secret
    } else if message.approval.is_some() {
        RowKind::Approval
    } else {
        RowKind::Bubble
    }
}

/// What a reply's quote shows of the message it replies to: its preview,
/// "Message" when it has none.
pub fn quote(target: &Message) -> String {
    let preview = target.preview();
    if preview.is_empty() {
        "Message".to_owned()
    } else {
        preview
    }
}

/// Who wrote a message, as a reply's quote names it: in a group's chat by the group's name of it.
pub fn sender_name(message: &Message, group: Option<&wire::TopicGroup>) -> String {
    if let (Some(group), Some(message)) = (group, &message.in_group) {
        return crate::group::name_of(group, message.by).to_owned();
    }
    if message.from == Sender::Agent {
        return message
            .origin
            .as_ref()
            .and_then(|o| o.name.clone())
            .unwrap_or_else(|| "Agent".to_owned());
    }
    match &message.origin {
        Some(origin) => {
            let label = origin_label(origin);
            match label.name {
                Some(name) if origin.kind == wire::OriginKind::Agent => name,
                Some(name) => format!("{} {name}", label.lead),
                None => label.lead,
            }
        }
        None if message.from == Sender::Owner => "You".to_owned(),
        None => "Agent".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn message(fields: Value) -> Message {
        let mut wire = json!({"id": "1", "from": "owner", "ts": 1_000, "kind": "text", "text": "Hi", "format": "plain"});
        wire.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        Message::from_json(wire).unwrap()
    }

    #[test]
    fn a_live_question_that_takes_no_answer_here_says_why() {
        let page = |answerable: Value| {
            json!({"from": "agent", "format": "question", "text": "Which?", "question": {
                "step": 1, "steps": 1, "review": false, "prompt": "Which?", "multi": false, "freeform": false,
                "options": [], "actions": [], "extras": [], "submits_on_pick": false, "answerable": answerable,
            }})
        };
        let note = |fields| look(&message(fields), None, true, true).asked_note;
        assert_eq!(
            note(page(json!({"by": "message", "reason": "exited"}))).as_deref(),
            Some("The agent exited. Send a message to continue its conversation.")
        );
        assert_eq!(note(page(json!({"by": "now"}))), None);
        assert_eq!(note(json!({})), None);
    }

    #[test]
    fn a_quote_names_who_wrote_it() {
        let name = |fields| sender_name(&message(fields), None);
        assert_eq!(name(json!({})), "You");
        assert_eq!(
            name(json!({"origin": {"kind": "agent", "name": "Review agent"}})),
            "Review agent"
        );
        assert_eq!(
            name(json!({"origin": {"kind": "schedule", "name": "daily-seo"}})),
            "Schedule daily-seo"
        );
        assert_eq!(
            name(json!({"origin": {"kind": "worker", "name": "Team update"}})),
            "Team update"
        );
        assert_eq!(name(json!({"from": "agent"})), "Agent");
        assert_eq!(quote(&message(json!({"text": ""}))), "Message");
    }

    #[test]
    fn a_prompt_someone_else_sent_is_its_own_run() {
        let day = |ts: i64| ts.div_euclid(86_400_000);
        let mine = message(json!({}));
        let update = message(
            json!({"id": "2", "ts": 2_000, "origin": {"kind": "worker", "name": "Team update"}}),
        );
        let another = message(
            json!({"id": "3", "ts": 3_000, "origin": {"kind": "worker", "name": "Team update"}}),
        );
        assert!(!same_run(&mine, &update, day));
        assert!(same_run(&update, &another, day));
    }
}
