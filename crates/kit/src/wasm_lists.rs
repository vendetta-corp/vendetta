//! The lists' web exports where the apps' types differ (`wasm.rs`'s
//! pattern): times as `f64` milliseconds, structures as JSON.
use crate::chat::Pinned;
use crate::models::AgentState;
use crate::wasm_chat::WebChatEngine;
use crate::{chat_row, declared, list_view, overview, pins};
use wasm_bindgen::prelude::*;

/// A coming time as the overview words it; offsets are the zone's, in
/// milliseconds east of UTC, at `ms` and at `now`.
#[wasm_bindgen(js_name = overviewWhen)]
pub fn overview_when(ms: f64, now: f64, offset: f64, now_offset: f64) -> String {
    overview::when(ms as i64, now as i64, offset as i64, now_offset as i64)
}

/// When a task of today is due, from its wire `OverviewTask` fields.
#[wasm_bindgen(js_name = overviewTaskDue)]
pub fn overview_task_due(
    overdue: bool,
    deadline: bool,
    all_day: bool,
    due_ms: Option<f64>,
    now: f64,
    offset: f64,
    now_offset: f64,
) -> String {
    let due = overview::Due {
        overdue,
        deadline,
        all_day,
        due_ms: due_ms.map(|ms| ms as i64),
    };
    overview::task_due(due, now as i64, offset as i64, now_offset as i64)
}

/// The list as a view shows it (`list_view::view`): `{list, chats: [{topic,
/// title, place, project, group, exited, starting, muted, unread}], query,
/// exited, sections?, once, dropEmpty}` in, the wire `list` out.
#[wasm_bindgen(js_name = listView)]
pub fn list_view(json: &str) -> String {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Chat {
        topic: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        place: String,
        #[serde(default)]
        project: String,
        #[serde(default)]
        group: Option<String>,
        #[serde(default)]
        exited: bool,
        #[serde(default)]
        starting: bool,
        #[serde(default)]
        muted: bool,
        #[serde(default)]
        unread: usize,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Input {
        #[serde(default)]
        list: vendetta_app_wire::ChatList,
        #[serde(default)]
        chats: Vec<Chat>,
        #[serde(default)]
        query: String,
        #[serde(default)]
        exited: bool,
        #[serde(default)]
        sections: Option<Vec<String>>,
        #[serde(default)]
        once: bool,
        #[serde(default)]
        drop_empty: bool,
    }
    let Ok(input) = serde_json::from_str::<Input>(json) else {
        return "{}".to_owned();
    };
    let chats: Vec<list_view::ViewChat> = input
        .chats
        .iter()
        .map(|c| list_view::ViewChat {
            topic: &c.topic,
            title: &c.title,
            place: &c.place,
            project: &c.project,
            group: c.group.as_deref(),
            exited: c.exited,
            starting: c.starting,
            muted: c.muted,
            unread: c.unread,
        })
        .collect();
    let ids: Option<Vec<&str>> = input
        .sections
        .as_ref()
        .map(|s| s.iter().map(String::as_str).collect());
    let options = list_view::ViewOptions {
        query: &input.query,
        exited: input.exited,
        sections: ids.as_deref(),
        once: input.once,
        drop_empty: input.drop_empty,
    };
    serde_json::to_string(&list_view::view(&input.list, &chats, &options)).unwrap_or_default()
}

/// The agents @ lists in a chat, by topic (`mentions::agents`): `list` the
/// wire list's JSON, `group` the chat's project, whose rows come first.
#[wasm_bindgen(js_name = mentionAgents)]
pub fn mention_agents(list: &str, topic: Option<String>, group: Option<String>) -> Vec<String> {
    let Ok(list) = serde_json::from_str::<vendetta_app_wire::ChatList>(list) else {
        return Vec::new();
    };
    crate::mentions::agents(&list, topic.as_deref(), group.as_deref())
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Change {
    Agent {
        agent: String,
        pinned: bool,
    },
    Project {
        project: String,
        pinned: bool,
        before: Option<String>,
    },
}

/// The pins after a change, as the server makes them: `{pins, change}` in,
/// where `change` is `{agent, pinned}` or `{project, pinned, before?}`; the
/// pins out.
#[wasm_bindgen(js_name = pinsWith)]
pub fn pins_with(json: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Input {
        #[serde(default)]
        pins: Pinned,
        change: Change,
    }
    let Ok(input) = serde_json::from_str::<Input>(json) else {
        return "{}".to_owned();
    };
    let change = match &input.change {
        Change::Agent { agent, pinned } => pins::PinChange::Agent {
            topic: agent,
            pinned: *pinned,
        },
        Change::Project {
            project,
            pinned,
            before,
        } => pins::PinChange::Project {
            project,
            pinned: *pinned,
            before: before.as_deref(),
        },
    };
    serde_json::to_string(&pins::with_pin(&input.pins, &change)).unwrap_or_default()
}

/// The list as a pin moves its row at once: `{list, topic, pinned, band}`
/// in, the wire `list` out.
#[wasm_bindgen(js_name = listPinMoved)]
pub fn list_pin_moved(json: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Input {
        list: vendetta_app_wire::ChatList,
        topic: String,
        pinned: bool,
        band: vendetta_app_wire::ListBand,
    }
    let Ok(input) = serde_json::from_str::<Input>(json) else {
        return "{}".to_owned();
    };
    serde_json::to_string(&pins::pin_moved(
        &input.list,
        &input.topic,
        input.pinned,
        input.band,
    ))
    .unwrap_or_default()
}

#[wasm_bindgen(js_class = ChatEngine)]
impl WebChatEngine {
    /// A chat's unread messages, as the badge counts them.
    pub fn unread(&self, topic: Option<String>) -> u32 {
        self.chat.unread(topic.as_deref()) as u32
    }

    /// The marker that marks a chat read, when its newest agent message is past the current one.
    #[wasm_bindgen(js_name = unreadUpto)]
    pub fn unread_upto(&self, topic: Option<String>) -> Option<f64> {
        self.chat.unread_upto(topic.as_deref()).map(|u| u as f64)
    }

    /// Every chat with unread messages and how many, as `{topic: count}` JSON.
    #[wasm_bindgen(js_name = unreadCounts)]
    pub fn unread_counts(&self) -> String {
        let counts: std::collections::HashMap<String, usize> =
            self.chat.unread_counts().into_iter().collect();
        serde_json::to_string(&counts).unwrap_or_default()
    }

    /// Unread across the chats that notify.
    #[wasm_bindgen(js_name = totalUnread)]
    pub fn total_unread(&self) -> u32 {
        self.chat.total_unread() as u32
    }

    /// The chats Mark as read would mark: of `among`, or every chat.
    pub fn markable(&self, among: Option<Vec<String>>) -> Vec<String> {
        let ids: Option<Vec<&str>> = among
            .as_ref()
            .map(|a| a.iter().map(String::as_str).collect());
        self.chat.markable(ids.as_deref())
    }

    /// Messages a search finds, ranked, as JSON `[{topic?, id, snippet, run?}]`:
    /// with `scoped`, only `topic`'s chat (none: the root chat).
    #[wasm_bindgen(js_name = searchMessages)]
    pub fn search_messages(
        &self,
        query: &str,
        scoped: bool,
        topic: Option<String>,
        limit: u32,
    ) -> String {
        #[derive(serde::Serialize)]
        struct Hit<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            topic: Option<&'a str>,
            id: &'a str,
            snippet: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            run: Option<&'a str>,
        }
        let scope = scoped.then_some(topic.as_deref());
        let hits = self.chat.search(query, scope, limit as usize);
        let out: Vec<Hit> = hits
            .iter()
            .map(|h| Hit {
                topic: h.topic.as_deref(),
                id: &h.id,
                snippet: &h.snippet,
                run: h.run.as_deref(),
            })
            .collect();
        serde_json::to_string(&out).unwrap_or_default()
    }
}

#[derive(serde::Deserialize)]
struct Placing {
    #[serde(default)]
    rows: Vec<declared::Chat>,
    #[serde(default)]
    files: Vec<declared::File>,
    #[serde(default)]
    keys: std::collections::HashMap<String, String>,
    #[serde(default)]
    elsewhere: Vec<declared::Chat>,
}

/// A project's Agents with its declared agents placed (`declared::place`):
/// `{rows: [{id, folder?, worker?, declared?, depth}], files: [{folder, worker?, agents:
/// [{id, manager?, conversation_key?, superseded, manages}]}], keys: {key: topic},
/// elsewhere}` in, `[{kind: "chat", index, depth} | {kind: "declared", file,
/// agent, depth, manager_chat, manager_agent, manages}]` out.
#[wasm_bindgen(js_name = placeDeclared)]
pub fn place_declared(json: &str) -> String {
    let Ok(p) = serde_json::from_str::<Placing>(json) else {
        return "[]".into();
    };
    let keys = p
        .keys
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    serde_json::to_string(&declared::place(&p.rows, &p.files, &keys, &p.elsewhere))
        .unwrap_or_default()
}

/// A chat's row (`chat_row::look`): `RowFacts` in JSON in, `RowLook` out.
#[wasm_bindgen(js_name = rowLook)]
pub fn row_look(json: &str) -> String {
    let facts: chat_row::RowFacts = serde_json::from_str(json).unwrap_or_default();
    serde_json::to_string(&chat_row::look(&facts)).unwrap_or_default()
}

#[derive(serde::Deserialize)]
struct Summaries {
    sections: Vec<(String, Vec<AgentState>)>,
    #[serde(default)]
    ended: Vec<chat_row::Ended>,
    #[serde(default)]
    held: Vec<String>,
}

/// Each project's header counts (`chat_row::summary`): `{sections: [[name,
/// [state]]], ended: [{project, topic?}], held: [topic]}` in, `[Summary]` out.
#[wasm_bindgen(js_name = projectSummaries)]
pub fn project_summaries(json: &str) -> String {
    let Ok(s) = serde_json::from_str::<Summaries>(json) else {
        return "[]".into();
    };
    let held = s.held.iter().map(String::as_str).collect();
    let out: Vec<chat_row::Summary> = s
        .sections
        .iter()
        .map(|(name, states)| chat_row::summary(name, states, &s.ended, &held))
        .collect();
    serde_json::to_string(&out).unwrap_or_default()
}
