//! The chat engine for the web client: one `ChatEngine` the store owns, each
//! call answering with a report of what changed as JSON, in the shapes the
//! web client's `Message`, `Topic`, and `ProjectGroup` have
//! (`web/src/kit/models.ts`), so the store takes it with `JSON.parse` alone.
use crate::chat::{self, Chat, ChatReport, Effect};
use crate::log_view::LogLine;
use crate::models::{Delivery, Message, Picture, Topic};
use crate::rows;
use crate::wasm_log::KitLogBook;
use serde::Serialize;
use serde_json::{Map, Value, json};
use vendetta_app_wire as wire;
use wasm_bindgen::prelude::*;

fn skip<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebBlob<'a> {
    id: &'a str,
    mime: &'a str,
    size: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_rate: Option<f64>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    subtitles: &'a [wire::Subtitle],
}

fn blob(b: &wire::BlobRef) -> WebBlob<'_> {
    WebBlob {
        id: &b.id,
        mime: &b.mime,
        size: b.size,
        width: b.width,
        height: b.height,
        file_name: b.file_name.as_deref(),
        duration: b.duration,
        duration_ms: b.duration_ms,
        frame_rate: b.frame_rate,
        subtitles: &b.subtitles,
    }
}

#[derive(Serialize)]
struct WebTimer<'a> {
    id: &'a str,
    #[serde(rename = "endsMs")]
    ends_ms: i64,
    state: wire::TimerState,
}

#[derive(Serialize)]
struct WebChoice<'a> {
    text: &'a str,
    data: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<wire::ButtonRole>,
}

/// A message as the web client holds it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebMessage<'a> {
    id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    topic: Option<&'a str>,
    from: wire::Sender,
    ts: i64,
    kind: wire::Kind,
    text: &'a str,
    format: wire::TextFormat,
    bold: &'a [[u32; 2]],
    #[serde(skip_serializing_if = "Option::is_none")]
    responses: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<&'a [u32]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<&'a wire::Progress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress_update: Option<&'a wire::ProgressUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress_item: Option<&'a wire::ProgressItemRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    question: Option<&'a wire::Question>,
    #[serde(skip_serializing_if = "Option::is_none")]
    answered: Option<&'a wire::Answered>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval: Option<&'a wire::Approval>,
    #[serde(skip_serializing_if = "Option::is_none")]
    always: Option<&'a wire::AlwaysAllow>,
    #[serde(skip_serializing_if = "skip")]
    deny_words: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    secret: Option<&'a wire::SecretCard>,
    buttons: Vec<Vec<WebChoice<'a>>>,
    reply_prompt: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_to: Option<&'a str>,
    blobs: Vec<WebBlob<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    edited: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<Delivery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt: Option<wire::Receipt>,
    #[serde(skip_serializing_if = "skip")]
    cancellable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    unsent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal: Option<wire::Refusal>,
    #[serde(skip_serializing_if = "skip")]
    history: bool,
    #[serde(skip_serializing_if = "skip")]
    quiet: bool,
    #[serde(skip_serializing_if = "skip")]
    routine: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcript: Option<&'a str>,
    #[serde(skip_serializing_if = "skip")]
    interrupted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    links: Option<&'a [String]>,
    #[serde(skip_serializing_if = "skip")]
    rev: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    same: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alert: Option<wire::AlertSound>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timer: Option<WebTimer<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    anchor: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refs: Option<&'a [wire::Ref]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<&'a wire::Origin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    marks: Option<&'a [wire::Mark]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    marked: Option<Vec<WebMarked<'a>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spoken: Option<&'a [wire::Spoken]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page_marks: Option<&'a [wire::PageMarkShown]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mentions: Option<&'a [crate::mentions::Link]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'a wire::Note>,
    /// In a group's chat: who wrote it and whom it asks.
    #[serde(skip_serializing_if = "Option::is_none")]
    in_group: Option<&'a wire::InGroup>,
    /// A shown response's live code changes, in the order of its tool lines.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    edits: &'a [wire::LiveEdit],
    #[serde(skip_serializing_if = "Option::is_none")]
    edits_link: Option<&'a str>,
    /// A shown response's text, tool lines and edit cards, in order.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    parts: &'a [wire::Part],
    // What the kit works out of it.
    #[serde(skip_serializing_if = "skip")]
    is_own: bool,
    #[serde(skip_serializing_if = "skip")]
    offers_send_again: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    resend_text: Option<String>,
    #[serde(skip_serializing_if = "skip")]
    is_status: bool,
    #[serde(skip_serializing_if = "skip")]
    may_be_spoken: bool,
    /// One response of a running turn, as the chat shows it.
    #[serde(skip_serializing_if = "skip")]
    step: bool,
    /// A response that is the agent's thinking.
    #[serde(skip_serializing_if = "skip")]
    thought: bool,
    /// A text message without text, media, or buttons; a timer or an alert shows without text.
    #[serde(skip_serializing_if = "skip")]
    blank: bool,
    /// A question menu's title (`asked::title`), as a lone menu's card shows it;
    /// a resolved thread's carry every question's.
    #[serde(skip_serializing_if = "Option::is_none")]
    question_titles: Option<Vec<String>>,
    /// Drawn from the message log: what a reply names, `CHAT.KEY`.
    #[serde(skip_serializing_if = "Option::is_none")]
    row: Option<&'a str>,
    /// Said in a chat of the message log, which never got it.
    #[serde(skip_serializing_if = "skip")]
    unlogged: bool,
    /// Its agent writes it now (`Message::writing`).
    #[serde(skip_serializing_if = "skip")]
    writing: bool,
    /// UTF-16 units of `text` already present when the chat opened mid-reply.
    #[serde(skip_serializing_if = "skip")]
    writing_settled: u32,
    /// Its `source` has arrived while still drawn as `writing`.
    #[serde(skip_serializing_if = "skip")]
    writing_done: bool,
}

/// The media marks name, as the wire has them.
type WebMarked<'a> = &'a wire::BlobRef;

fn message(m: &Message) -> WebMessage<'_> {
    WebMessage {
        id: &m.id,
        topic: m.topic.as_deref(),
        from: m.from,
        ts: m.ts,
        kind: m.kind,
        text: &m.text,
        format: m.format,
        bold: &m.bold,
        responses: m.responses.as_deref(),
        thinking: m.thinking.as_deref(),
        progress: m.progress.as_ref(),
        progress_update: m.progress_update.as_ref(),
        progress_item: m.progress_item.as_ref(),
        question: m.question.as_ref(),
        answered: m.answered.as_ref(),
        approval: m.approval.as_ref(),
        always: m.always.as_ref(),
        deny_words: m.deny_words,
        secret: m.secret.as_ref(),
        buttons: m
            .buttons
            .iter()
            .map(|row| {
                row.iter()
                    .map(|c| WebChoice {
                        text: &c.text,
                        data: &c.data,
                        role: c.role,
                    })
                    .collect()
            })
            .collect(),
        reply_prompt: m.reply_prompt,
        reply_to: m.reply_to.as_deref(),
        blobs: m.blobs.iter().map(blob).collect(),
        client_id: m.client_id.as_deref(),
        edited: m.edited,
        delivery: m.delivery,
        receipt: m.receipt,
        cancellable: m.cancellable,
        unsent: m.unsent.as_deref(),
        error: m.error.as_deref(),
        reason: m.reason.as_deref(),
        refusal: m.refusal,
        history: m.history,
        quiet: m.quiet,
        routine: m.routine,
        transcript: m.transcript.as_deref(),
        interrupted: m.interrupted,
        links: m.links.as_deref(),
        rev: m.rev,
        same: m.same.as_deref(),
        alert: m.alert,
        page: m.page.as_deref(),
        timer: m.timer.as_ref().map(|t| WebTimer {
            id: &t.id,
            ends_ms: t.ends_ms,
            state: t.state,
        }),
        anchor: m.anchor.as_deref(),
        refs: m.refs.as_deref(),
        origin: m.origin.as_ref(),
        marks: m.marks.as_deref(),
        marked: m.marked.as_ref().map(|list| list.iter().collect()),
        spoken: m.spoken.as_deref(),
        page_marks: m.page_marks.as_deref(),
        mentions: m.mentions.as_deref(),
        note: m.note.as_ref(),
        in_group: m.in_group.as_ref(),
        edits: &m.edits,
        edits_link: m.edits_link.as_deref(),
        parts: &m.parts,
        is_own: m.is_own(),
        offers_send_again: m.offers_send_again(),
        resend_text: m.resend_text(),
        is_status: m.is_status(),
        may_be_spoken: m.may_be_spoken(),
        step: m.step,
        thought: m.is_thinking,
        blank: m.is_blank(),
        question_titles: m
            .question
            .as_ref()
            .map(crate::asked::title)
            .map(|t| if t.is_empty() { vec![] } else { vec![t] }),
        row: m.row.as_deref(),
        unlogged: m.unlogged,
        writing: m.writing,
        writing_settled: {
            let settled = m.writing_settled as usize;
            if settled > 0 && settled <= m.text.len() && m.text.is_char_boundary(settled) {
                m.text[..settled].encode_utf16().count() as u32
            } else {
                0
            }
        },
        writing_done: m.writing_done,
    }
}

/// A message frame's payload as the engine reads it, as the web's `Message` JSON; none when it is not one.
pub(crate) fn message_json(m: &Message) -> String {
    serde_json::to_string(&message(m)).unwrap_or_default()
}

fn topic(t: &Topic) -> Value {
    let mut o = json!({
        "id": t.id, "title": t.title, "state": t.state.name(), "master": t.master, "manager": t.manager,
        "read": t.read, "createdMs": t.created_ms, "muted": t.muted, "kept": t.kept, "ephemeral": t.ephemeral, "reloadPending": t.reload_pending,
    });
    let map = o.as_object_mut().expect("an object");
    let mut set = |k: &str, v: Value| {
        if !v.is_null() {
            map.insert(k.to_owned(), v);
        }
    };
    set("group", json!(t.group));
    set("teamUpdates", json!(t.team_updates));
    if !t.managers.is_empty() {
        set("managers", json!(t.managers));
    }
    set("teamMember", json!(t.team_member));
    set("deletesMs", json!(t.deletes_ms));
    set("staleMs", json!(t.stale_ms));
    set("limitResetsMs", json!(t.limit_resets_ms));
    set("backgroundJobs", json!(t.background_jobs));
    set("backgroundSinceMs", json!(t.background_since_ms));
    set("runningJobs", json!(t.running_jobs));
    set("turnStartedMs", json!(t.turn_started_ms));
    set("permissionMode", json!(t.permission_mode));
    set("headless", json!(t.headless));
    set("choiceMs", json!(t.choice_ms));
    set("compactingMs", json!(t.compacting_ms));
    set("stoppingMs", json!(t.stopping_ms));
    set("staleBuild", json!(t.stale_build));
    set("deletion", json!(t.deletion_note()));
    set("lacks", json!(t.lacks));
    set("ended", json!(t.ended));
    set("sandbox", json!(t.sandbox));
    set("worker", json!(t.worker));
    set("checkout", json!(t.checkout));
    set("declared", json!(t.declared));
    set("shared", json!(t.shared));
    set("start", json!(t.start));
    set("conversation", json!(t.conversation));
    set("log", json!(t.log));
    set("groupChat", json!(t.group_chat));
    if t.group_chat.is_some() {
        set("counted", json!(t.counted().name()));
    }
    set("fleetKey", json!(t.fleet_key));
    set("provider", json!(t.provider));
    set("snoozedUntilMs", json!(t.snoozed_until_ms));
    set("settled", json!(t.settled));
    set("git", json!(t.git));
    set(
        "avatar",
        match &t.picture {
            Some(Picture::Emoji(e)) => json!({ "emoji": e }),
            Some(Picture::Image(i)) => json!({ "image": i }),
            Some(Picture::Generated(i)) => json!({ "image": i, "generated": true }),
            None => Value::Null,
        },
    );
    if !t.tools.is_empty() {
        let tools: Vec<Value> = t
            .tools
            .iter()
            .map(|c| {
                let mut call = json!({ "name": c.name });
                if let Some(detail) = &c.detail {
                    call["detail"] = json!(detail);
                }
                if c.done {
                    call["done"] = json!(true);
                }
                call
            })
            .collect();
        set("tools", tools.into());
    }
    if !t.subagents.is_empty() {
        set("subagents", json!(t.subagents));
    }
    if !t.pins.is_empty() {
        set("pins", json!(t.pins));
    }
    if !t.shares.is_empty() && t.shared.is_none() {
        set("shares", json!(t.shares));
    }
    o
}

fn effect(e: Effect) -> Value {
    crate::passed::json_of(e)
}

fn report(
    chat: &mut Chat,
    effects: Vec<Effect>,
    everything: bool,
    extra: Map<String, Value>,
) -> String {
    let mut changes = chat.take_changes();
    let state = &chat.state;
    if everything {
        changes.topics = state.topics.keys().cloned().collect();
        changes.groups = true;
        changes.queues = true;
        changes.progress = true;
        changes.list = true;
        changes.pinned = true;
        changes.messages = state
            .messages
            .iter()
            .map(|(k, list)| {
                let change = chat::ChatChange {
                    reordered: true,
                    updated: list.iter().map(|m| m.id.clone()).collect(),
                    ..Default::default()
                };
                (k.clone(), change)
            })
            .collect();
    }
    let f = &state.features;
    let mut out = extra;
    out.insert("effects".into(), effects.into_iter().map(effect).collect());
    out.insert(
        "scalars".into(),
        json!({
            "epoch": state.epoch, "seq": state.seq, "rootRead": state.root_read, "device": state.device,
            "personalHub": f.personal_hub, "narration": f.narration, "narrationAway": f.narration_away,
            "narrationRewrite": f.narration_rewrite, "transcription": f.transcription,
            "transcriptionAway": f.transcription_away, "voiceMaxSeconds": f.voice_max_seconds, "webPushKey": f.web_push_key,
            "admin": f.admin, "restartHeadless": f.restart_headless, "restartLogin": f.restart_login, "groupChats": f.groups, "awaitingCopies": state.awaiting.len(),
        }),
    );
    let (mut topics, mut removed) = (vec![], vec![]);
    for id in &changes.topics {
        match state.topics.get(id) {
            Some(t) => topics.push(topic(t)),
            None => removed.push(Value::from(id.clone())),
        }
    }
    out.insert("topics".into(), topics.into());
    out.insert("removedTopics".into(), removed.into());
    if changes.groups {
        let groups: Vec<Value> = state
            .groups
            .values()
            .map(|g| {
                let mut group = json!({ "id": g.id, "name": g.name });
                if let Some(by) = &g.shared_by {
                    group["sharedBy"] = json!(by);
                }
                if let Some(state) = &g.shared_state {
                    group["sharedState"] = json!(state);
                }
                if let Some(sandbox) = &g.sandbox {
                    group["sandbox"] = json!(sandbox);
                }
                if let Some(id) = &g.project_id {
                    group["projectId"] = json!(id);
                }
                group
            })
            .collect();
        out.insert("groups".into(), groups.into());
    }
    if changes.queues {
        out.insert("queues".into(), json!(state.queues));
    }
    if changes.progress {
        out.insert("progress".into(), json!(state.progress));
    }
    if changes.list {
        out.insert("list".into(), json!(state.list));
    }
    if changes.pinned {
        out.insert("pinned".into(), json!(state.pinned));
    }
    let chats: Vec<Value> = changes
        .messages
        .iter()
        .map(|(k, change)| match change.report(state, k) {
            ChatReport::Gone => json!({ "key": k, "gone": true }),
            ChatReport::Reordered { order, changed } => json!({
                "key": k,
                "order": order.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
                "changed": changed.into_iter().map(message).collect::<Vec<_>>(),
            }),
            ChatReport::InPlace { updated, appended } => json!({
                "key": k,
                "updated": updated.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
                "changed": updated.iter().map(|(_, m)| message(m)).chain(appended.iter().map(message)).collect::<Vec<_>>(),
                "appended": appended.len(),
            }),
        })
        .collect();
    out.insert("chats".into(), chats.into());
    serde_json::to_string(&out).unwrap_or_default()
}

/// A question thread as the web client draws it: its run becomes the shown
/// message's `questionRun`, its ending the `resolution`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebThread<'a> {
    id: &'a str,
    run: Vec<WebMessage<'a>>,
    ending: rows::Ending,
    /// Each question as last shown, with the ids of the owner's replies to it (`asked`).
    asked: Vec<WebAsked<'a>>,
    titles: Vec<String>,
    /// The answer's one line (`question::receipt`), when the thread has its receipt.
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt_line: Option<crate::question::Receipt>,
}

#[derive(Serialize)]
struct WebAsked<'a> {
    question: &'a wire::Question,
    replies: Vec<&'a str>,
}

fn threads(list: &[rows::QuestionThread]) -> Vec<WebThread<'_>> {
    list.iter()
        .map(|t| WebThread {
            id: &t.id,
            run: t.run.iter().map(message).collect(),
            ending: t.ending,
            asked: t
                .asked()
                .into_iter()
                .map(|a| WebAsked {
                    question: a.question,
                    replies: a.replies.iter().map(|r| r.id.as_str()).collect(),
                })
                .collect(),
            titles: t.titles(),
            receipt_line: t
                .receipt
                .as_ref()
                .and_then(|m| m.answered.as_ref())
                .map(crate::question::receipt),
        })
        .collect()
}

#[derive(Serialize)]
struct WebRow<'a> {
    id: &'a str,
    messages: &'a [usize],
    /// It starts a day, the row before it ending on another.
    day: bool,
}

/// What a chat draws (`rows::ChatRows`), in the web's shapes, and the `lines` between its rows.
pub(crate) fn rows_json(
    list: &[Message],
    day_starts: &[i64],
    drawn: &rows::ChatRows,
    lines: &[LogLine],
    group: Option<&wire::TopicGroup>,
) -> String {
    let day = crate::row_look::day_of(day_starts);
    let days = crate::row_look::days(drawn, &day);
    let mut out = json!({
        "start": drawn.start,
        "earlier": drawn.earlier,
        "shown": drawn.shown.iter().map(message).collect::<Vec<_>>(),
        "looks": crate::row_look::looks(list, drawn, &day, group),
        "rows": drawn.rows.iter().zip(days).map(|(r, day)| WebRow { id: &r.id, messages: &r.messages, day }).collect::<Vec<_>>(),
        "status": drawn.status.as_ref().map(message),
        "threads": threads(&drawn.threads),
        "routine": drawn.routine.iter().map(|run| json!({
            "id": run.id, "updates": run.updates, "title": run.title(),
            "messages": run.messages.iter().map(message).collect::<Vec<_>>(),
            "looks": crate::row_look::run_looks(list, run, &day),
        })).collect::<Vec<_>>(),
        "interrupted": drawn.interrupted,
    });
    if !lines.is_empty() {
        out["lines"] = json!(lines);
    }
    serde_json::to_string(&out).unwrap_or_default()
}

/// The store's one chat engine. Every call answers with a report, as JSON:
/// `{effects, scalars, topics, removedTopics, groups?, queues?, progress?,
/// chats: [{key, gone?, order?, changed, updated?, appended?}]}`.
#[wasm_bindgen(js_name = ChatEngine)]
pub struct WebChatEngine {
    pub(crate) chat: Chat,
}

impl Default for WebChatEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen(js_class = ChatEngine)]
impl WebChatEngine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> WebChatEngine {
        WebChatEngine { chat: Chat::new() }
    }

    /// Applies a frame as the server sent it, in JSON.
    pub fn apply(&mut self, frame: &str) -> String {
        let value: Value = serde_json::from_str(frame).unwrap_or_default();
        let effects = crate::passed::expand(self.chat.apply(&value), &value);
        report(&mut self.chat, effects, false, Map::new())
    }

    /// Everything held, as a report of every part.
    pub fn everything(&mut self) -> String {
        report(&mut self.chat, vec![], true, Map::new())
    }

    /// A local placeholder for a send: a wire message's sending fields in JSON.
    #[wasm_bindgen(js_name = addOutgoing)]
    pub fn add_outgoing(&mut self, client_id: &str, outgoing: &str) -> String {
        let value: Value = serde_json::from_str(outgoing).unwrap_or_default();
        self.chat.add_outgoing(client_id, &value);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// Notes that a send is written to the server (`Chat::went_to`).
    #[wasm_bindgen(js_name = wentTo)]
    pub fn went_to(&mut self, client_id: &str, now_ms: f64) -> String {
        self.chat.went_to(client_id, now_ms as i64);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// Keeps the `send`, in JSON, of a message just put in its chat (`Chat::keep_send`).
    #[wasm_bindgen(js_name = keepSend)]
    pub fn keep_send(&mut self, client_id: &str, frame: &str) -> String {
        let frame: Value = serde_json::from_str(frame).unwrap_or_default();
        self.chat.keep_send(client_id, &frame);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// Has a message wait for its server, if it was never written (`Chat::hold`).
    #[wasm_bindgen(js_name = hold)]
    pub fn hold(&mut self, client_id: &str) -> String {
        self.chat.hold(client_id);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// Has a message wait behind earlier ones that wait (`Chat::hold_behind`).
    #[wasm_bindgen(js_name = holdBehind)]
    pub fn hold_behind(&mut self, client_id: &str) -> String {
        self.chat.hold_behind(client_id);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// Has a waiting message say it waits for an earlier one (`Chat::hold_next`).
    #[wasm_bindgen(js_name = holdNext)]
    pub fn hold_next(&mut self, client_id: &str) -> String {
        self.chat.hold_next(client_id);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// A message that waited goes now, or fails: this browser then keeps it no longer (`Chat::go`).
    #[wasm_bindgen(js_name = go)]
    pub fn go(&mut self, client_id: &str, now_ms: f64) -> String {
        self.chat.go(client_id, now_ms as i64);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// Whether this browser still keeps a message (`Chat::keeps`).
    pub fn keeps(&self, client_id: &str) -> bool {
        self.chat.keeps(client_id)
    }

    /// Whether a message arrived, or was refused: nothing is kept of it (`Chat::is_settled`).
    #[wasm_bindgen(js_name = isSettled)]
    pub fn is_settled(&self, client_id: &str) -> bool {
        self.chat.is_settled(client_id)
    }

    /// Whether Send again may run a message twice (`Message::may_run_twice`).
    #[wasm_bindgen(js_name = mayRunTwice)]
    pub fn may_run_twice(&self, client_id: &str) -> bool {
        let message = self.chat.find_send(client_id);
        message.is_some_and(|m| m.may_run_twice())
    }

    /// How long ago a message was first written, for its `send` (`Chat::ago`).
    pub fn ago(&self, client_id: &str, now_ms: f64) -> Option<f64> {
        self.chat
            .ago(client_id, now_ms as i64)
            .map(|ago| ago as f64)
    }

    /// Whether Send again sends a message as a new one (`Chat::goes_anew`).
    #[wasm_bindgen(js_name = goesAnew)]
    pub fn goes_anew(&self, client_id: &str) -> bool {
        self.chat.goes_anew(client_id)
    }

    /// The owner sends a failed message again, as `new_id` where it goes anew; it still shows failed
    /// when too little is kept (`Chat::again`).
    pub fn again(&mut self, client_id: &str, new_id: &str, now_ms: f64) -> String {
        self.chat.again(client_id, new_id, now_ms as i64);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// One of the owner's messages, to save apart from its chat (`Chat::save_send`).
    #[wasm_bindgen(js_name = saveSend)]
    pub fn save_send(&self, client_id: &str) -> Option<String> {
        self.chat.save_send(client_id)
    }

    /// Takes what `saveSend` gave, after the chats are loaded (`Chat::load_send`).
    #[wasm_bindgen(js_name = loadSend)]
    pub fn load_send(&mut self, client_id: &str, json: Option<String>) -> String {
        self.chat.load_send(client_id, json.as_deref());
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// The messages that wait here for their server, in the order written, as JSON `[{clientId, topic?, frame}]`.
    pub fn held(&self) -> String {
        let held = self.chat.held().into_iter();
        let held =
            held.map(|h| json!({"clientId": h.client_id, "topic": h.topic, "frame": h.frame}));
        json!(held.collect::<Vec<_>>()).to_string()
    }

    /// Fails a send that did not leave this browser (`Chat::fail_local`).
    #[wasm_bindgen(js_name = failLocal)]
    pub fn fail_local(&mut self, client_id: &str, why: &str) -> String {
        self.chat.fail_local(client_id, why);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// What a reply to a message names (`Chat::replied`).
    pub fn replied(&self, topic: Option<String>, id: &str) -> String {
        self.chat.replied(topic.as_deref(), id)
    }

    /// Whether a send in a chat set aside still waits for Vendetta; none when it is in none.
    #[wasm_bindgen(js_name = asideSending)]
    pub fn aside_sending(&self, client_id: &str) -> Option<bool> {
        let message = self.chat.find_aside(client_id)?;
        Some(message.delivery == Some(Delivery::Sending))
    }

    /// Whether a send in a chat set aside waits in this browser (`Message::is_held`).
    #[wasm_bindgen(js_name = asideHeld)]
    pub fn aside_held(&self, client_id: &str) -> bool {
        self.chat.find_aside(client_id).is_some_and(|m| m.is_held())
    }

    /// Sends still unconfirmed fail; the report's `failed` lists their client IDs.
    #[wasm_bindgen(js_name = failUnconfirmed)]
    pub fn fail_unconfirmed(&mut self, keep: Vec<String>) -> String {
        let failed = self.chat.fail_unconfirmed_except(&keep);
        let mut extra = Map::new();
        extra.insert("failed".into(), json!(failed));
        report(&mut self.chat, vec![], false, extra)
    }

    pub fn remove(&mut self, topic: Option<String>, ids: Vec<String>) -> String {
        self.chat.remove(topic.as_deref(), &ids);
        report(&mut self.chat, vec![], false, Map::new())
    }

    pub fn discard(&mut self, client_id: &str) -> String {
        self.chat.discard(client_id);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// Asks for the chat's messages before the oldest held, as the owner
    /// scrolls up to it: an `older` effect, when the server holds older ones
    /// and none are on their way.
    #[wasm_bindgen(js_name = loadOlder)]
    pub fn load_older(&mut self, topic: Option<String>) -> String {
        let effects = self
            .chat
            .load_older(topic.as_deref())
            .map(|before| Effect::Older { topic, before })
            .into_iter()
            .collect();
        report(&mut self.chat, effects, false, Map::new())
    }

    /// Whether the server holds older messages of the chat than those held.
    #[wasm_bindgen(js_name = hasOlder)]
    pub fn has_older(&self, topic: Option<String>) -> bool {
        self.chat.has_older(topic.as_deref())
    }

    /// Whether the chat's older messages are on their way.
    #[wasm_bindgen(js_name = loadingOlder)]
    pub fn loading_older(&self, topic: Option<String>) -> bool {
        self.chat.loading_older(topic.as_deref())
    }

    #[wasm_bindgen(js_name = markRead)]
    pub fn mark_read(&mut self, topic: Option<String>, upto: f64) -> String {
        self.chat.mark_read(topic.as_deref(), upto as u64);
        report(&mut self.chat, vec![], false, Map::new())
    }

    /// Marks a chat read to its newest message; the report's `upto` is the marker to send, if it
    /// advanced, and `n` and `logChat` those of a chat of the message log (`Chat::mark_rows_read`),
    /// with `all` also past what is drawn of it.
    #[wasm_bindgen(js_name = markAllRead)]
    pub fn mark_all_read(&mut self, topic: Option<String>, all: bool) -> String {
        let (upto, rows) = self.chat.mark_shown_read(topic.as_deref(), all);
        let mut extra = Map::new();
        extra.insert("upto".into(), json!(upto));
        if let Some((n, log_chat)) = rows {
            extra.insert("n".into(), json!(n));
            extra.insert("logChat".into(), json!(log_chat));
        }
        report(&mut self.chat, vec![], false, extra)
    }

    #[wasm_bindgen(js_name = saveMeta)]
    pub fn save_meta(&self) -> String {
        self.chat.save_meta()
    }

    #[wasm_bindgen(js_name = saveChat)]
    pub fn save_chat(&self, key: &str) -> String {
        self.chat.save_chat(key)
    }

    /// The chats holding messages, by key.
    pub fn chats(&self) -> Vec<String> {
        self.chat.state.messages.keys().cloned().collect()
    }

    #[wasm_bindgen(js_name = loadMeta)]
    pub fn load_meta(&mut self, json: &str) -> bool {
        self.chat.load_meta(json)
    }

    #[wasm_bindgen(js_name = loadChat)]
    pub fn load_chat(&mut self, key: &str, json: &str) -> bool {
        self.chat.load_chat(key, json)
    }

    /// What a chat's row says under its title while its agent is in `state`;
    /// none while the chat holds no messages.
    #[wasm_bindgen(js_name = rowPreview)]
    pub fn row_preview(&self, topic: Option<String>, state: &str) -> Option<String> {
        let state = crate::models::AgentState::parse(state);
        self.chat.row_preview(topic.as_deref(), state)
    }

    /// When a chat was last active (`Chat::activity`); none for one not held.
    pub fn activity(&self, topic: &str) -> Option<f64> {
        let topic = self.chat.state.topics.get(topic)?;
        Some(self.chat.activity(topic) as f64)
    }

    /// What a chat waits on the owner for while its agent is in `state`, as JSON
    /// (`chat::Asking`); none in a state that asks nothing.
    pub fn asking(&self, topic: Option<String>, state: &str) -> Option<String> {
        let state = crate::models::AgentState::parse(state);
        serde_json::to_string(&self.chat.asking(topic.as_deref(), state)?).ok()
    }

    /// The cards above a chat's composer for messages sent while its agent works,
    /// as JSON (`queued::Queued`).
    pub fn queued(&self, topic: Option<String>, running: bool, delivers_now: bool) -> String {
        serde_json::to_string(&self.chat.queued(topic.as_deref(), running, delivers_now))
            .unwrap_or_default()
    }

    /// A chat's pinned plan as one bar, as JSON (`plan_bar::PlanBar`); none without a plan.
    #[wasm_bindgen(js_name = planBar)]
    pub fn plan_bar(&self, topic: Option<String>) -> Option<String> {
        serde_json::to_string(&self.chat.plan_bar(topic.as_deref())?).ok()
    }

    /// A shown message's one-line preview, as a quote or a notification shows it.
    pub fn preview(&self, topic: Option<String>, id: &str) -> Option<String> {
        self.chat.shown(topic.as_deref(), id).map(|m| m.preview())
    }

    /// What a reply's quote shows of a shown message, as JSON `{quote, quoteFrom}`
    /// (`row_look::quote`, `row_look::sender_name`).
    pub fn quote(&self, topic: Option<String>, id: &str) -> Option<String> {
        let message = self.chat.shown(topic.as_deref(), id)?;
        let quote = serde_json::json!({
            "quote": crate::row_look::quote(&message),
            "quoteFrom": crate::row_look::sender_name(&message, self.chat.group_of(topic.as_deref())),
        });
        Some(quote.to_string())
    }

    /// A group's chat as it stands now, as JSON (`group::GroupView`); none for another chat.
    #[wasm_bindgen(js_name = groupView)]
    pub fn group_view(&self, topic: &str, now_ms: f64) -> Option<String> {
        let group = self.chat.group_of(Some(topic))?;
        serde_json::to_string(&crate::group::view(group, now_ms as i64)).ok()
    }

    /// Whether `text`, a reply to the message `reply` or to none, asks no one of the group
    /// (`group::asks_nobody`); never of another chat.
    #[wasm_bindgen(js_name = groupAsksNobody)]
    pub fn group_asks_nobody(&self, topic: &str, text: &str, reply: Option<String>) -> bool {
        let replied = reply.and_then(|id| self.chat.shown(Some(topic), &id));
        self.chat
            .group_of(Some(topic))
            .is_some_and(|group| crate::group::asks_nobody(group, text, replied.as_ref()))
    }

    /// The places of those of `titles` that a group's `@` leaves out (`group::read_as_members`);
    /// none of another chat's.
    #[wasm_bindgen(js_name = groupReadAsMembers)]
    pub fn group_read_as_members(&self, topic: &str, titles: Vec<String>) -> Vec<u32> {
        let group = self.chat.group_of(Some(topic));
        group.map_or_else(Vec::new, |group| {
            crate::group::read_as_members(group, &titles)
        })
    }

    /// The picker's people as JSON (`group::invites`), of the answer `people` of `group_people`.
    #[wasm_bindgen(js_name = groupInvites)]
    pub fn group_invites(&self, topic: &str, people: &str) -> String {
        let people: wire::GroupPeople = serde_json::from_str(people).unwrap_or_default();
        let group = self.chat.group_of(Some(topic));
        let rows = group.map(|group| crate::group::invites(group, &people.people));
        serde_json::to_string(&rows.unwrap_or_default()).unwrap_or_default()
    }

    /// What adding the person called `name` means (`group::adding_person`).
    #[wasm_bindgen(js_name = groupAddingPerson)]
    pub fn group_adding_person(&self, topic: &str, name: &str, all: bool) -> String {
        let group = self.chat.group_of(Some(topic));
        group.map_or_else(String::new, |group| {
            crate::group::adding_person(group, name, all)
        })
    }

    /// The picker's agents as JSON (`group::joins`), for `group`'s chat or a new group, with the
    /// chats picked so far and the snapshot's `harnesses` as JSON.
    #[wasm_bindgen(js_name = groupJoins)]
    pub fn group_joins(&self, group: Option<String>, picked: &str, harnesses: &str) -> String {
        let picked: Vec<String> = serde_json::from_str(picked).unwrap_or_default();
        let picked: Vec<&str> = picked.iter().map(String::as_str).collect();
        let group = self.chat.group_of(group.as_deref());
        let harnesses = crate::harnesses::read(harnesses);
        let topics = self.chat.state.topics.values();
        serde_json::to_string(&crate::group::joins(topics, group, &picked, &harnesses))
            .unwrap_or_default()
    }

    /// What a chat draws of its messages, as JSON: `{start, earlier, shown,
    /// rows: [{id, folded, messages}], status, threads: [{id, run, ending}],
    /// interrupted, working, lines?}`, as `rows::chat_rows` works it out; days by the
    /// reader's local `day_starts` (`row_look::day_of`).
    pub fn rows(
        &self,
        topic: Option<String>,
        rows: u32,
        show_thinking: bool,
        show_tool_calls: bool,
        show_live_diffs: bool,
        running: bool,
        mode: &str,
        day_starts: Vec<f64>,
    ) -> String {
        let options = rows::RowsOptions {
            rows: rows as usize,
            show_thinking,
            show_tool_calls,
            show_live_diffs,
            running,
            mode: crate::transcript::ViewMode::parse(mode),
        };
        let list = self.chat.drawn(&chat::key(topic.as_deref()));
        let starts: Vec<i64> = day_starts.into_iter().map(|start| start as i64).collect();
        let drawn = rows::chat_rows(list, &options);
        let logged = self.chat.logged(topic.as_deref());
        let lines = logged.map_or_else(Vec::new, |logged| logged.lines(&drawn));
        rows_json(
            list,
            &starts,
            &drawn,
            &lines,
            self.chat.group_of(topic.as_deref()),
        )
    }

    /// The frame to send as this device begins to show the chat `topic`, or none any more, if the
    /// server takes it (`Chat::live_text_frame`).
    #[wasm_bindgen(js_name = liveTextFrame)]
    pub fn live_text_frame(&self, topic: Option<String>) -> Option<String> {
        let frame = self.chat.live_text_frame(topic.as_deref());
        frame.map(|frame| frame.to_string())
    }

    /// The link is gone (`Chat::unlinked`).
    pub fn unlinked(&mut self) {
        self.chat.unlinked();
    }

    /// Draws a chat of the message log anew (`Chat::draw_logged`): its rows, what a reply quotes and
    /// what is spoken are of the last drawing. How long until it is to be called again though nothing
    /// changed.
    #[wasm_bindgen(js_name = drawLogged)]
    pub fn draw_logged(&mut self, topic: &str, book: &mut KitLogBook, now_ms: f64) -> Option<f64> {
        let again_ms = self.chat.draw_logged(topic, &mut book.0, now_ms as i64);
        again_ms.map(|ms| ms as f64)
    }

    /// Whether a chat is drawn from its messages, with a `log` or without (`Chat::draws_messages`).
    #[wasm_bindgen(js_name = drawsMessages)]
    pub fn draws_messages(&self, topic: &str) -> bool {
        self.chat.draws_messages(topic)
    }

    /// How much text each message a chat draws has, oldest first.
    #[wasm_bindgen(js_name = drawnSizes)]
    pub fn drawn_sizes(&self, topic: Option<String>) -> Vec<u32> {
        let list = self.chat.drawn(&chat::key(topic.as_deref()));
        let units = |text: &str| text.encode_utf16().count() as u32;
        list.iter().map(|m| units(&m.text)).collect()
    }

    /// When the oldest and the newest of them were said; empty without any.
    #[wasm_bindgen(js_name = drawnSpan)]
    pub fn drawn_span(&self, topic: Option<String>) -> Vec<f64> {
        let span = self.chat.drawn_span(&chat::key(topic.as_deref()));
        span.map_or_else(Vec::new, |(from, to)| vec![from as f64, to as f64])
    }

    /// Where a message a chat draws stands among them.
    #[wasm_bindgen(js_name = drawnAt)]
    pub fn drawn_at(&self, topic: Option<String>, id: &str) -> Option<u32> {
        let at = self.chat.drawn_at(&chat::key(topic.as_deref()), id)?;
        Some(at as u32)
    }

    /// The messages a chat draws that have attachments, as JSON.
    #[wasm_bindgen(js_name = drawnMedia)]
    pub fn drawn_media(&self, topic: Option<String>) -> String {
        let list = self.chat.drawn(&chat::key(topic.as_deref())).iter();
        let media: Vec<_> = list.filter(|m| !m.blobs.is_empty()).map(message).collect();
        serde_json::to_string(&media).unwrap_or_default()
    }

    /// How many rows a chat's messages from `from` on draw.
    #[wasm_bindgen(js_name = rowCount)]
    pub fn row_count(
        &self,
        topic: Option<String>,
        from: u32,
        show_thinking: bool,
        show_tool_calls: bool,
        show_live_diffs: bool,
        mode: &str,
    ) -> u32 {
        let options = rows::RowsOptions {
            rows: 0,
            show_thinking,
            show_tool_calls,
            show_live_diffs,
            running: false,
            mode: crate::transcript::ViewMode::parse(mode),
        };
        let list = self.chat.drawn(&chat::key(topic.as_deref()));
        rows::row_count(list, from as usize, &options) as u32
    }

    /// A chat's newest `last` messages with each question's resolved menus
    /// as one thread, as JSON: `{shown, threads: [{id, run, ending}]}`.
    pub fn questions(&self, topic: Option<String>, last: u32) -> String {
        let list = self.chat.drawn(&chat::key(topic.as_deref()));
        let tail = list[list.len().saturating_sub(last as usize)..].to_vec();
        let (shown, folded) = rows::question_threads(tail);
        let out = json!({
            "shown": shown.iter().map(message).collect::<Vec<_>>(),
            "threads": threads(&folded),
        });
        serde_json::to_string(&out).unwrap_or_default()
    }

    /// The prose a message the chat shows reads aloud, by its ID or a
    /// running turn's response's `id~index`.
    #[wasm_bindgen(js_name = spokenText)]
    pub fn spoken_text(&self, topic: Option<String>, id: &str, tool_calls: bool) -> String {
        self.chat.spoken_text(topic.as_deref(), id, tool_calls)
    }
}
