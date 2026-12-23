//! The Overview's lanes, read from the worker's `overview`: Needs you
//! (`attention`, and those out of usage), Working (`running`), and Ready
//! (`ready`), each in the worker's order, a conversation counted once, in the
//! first lane that holds it. Messaging's status Live Activity counts them,
//! and the dashboard plugin draws them, muted ones only when asked ([`quiet`]).

use serde_json::{Value, json};
use std::collections::HashSet;

/// The live lanes: agents as the overview lists them.
#[derive(Debug, Default, PartialEq)]
pub struct Lanes<'a> {
    pub needs: Vec<&'a Value>,
    pub working: Vec<&'a Value>,
    pub ready: Vec<&'a Value>,
    /// Ended in the last day, after the live lanes.
    pub ended: Vec<&'a Value>,
}

/// An agent's identity in the lanes: its conversation, else its id; empty
/// when it has neither, and then it is left out.
pub fn lane_key(agent: &Value) -> &str {
    match agent["conversation_key"].as_str() {
        Some(key) if !key.is_empty() => key,
        _ => agent["id"].as_str().unwrap_or_default(),
    }
}

/// The overview's lists, `attention`, `running`, `ready`, and `ended`.
pub const LISTS: [&str; 4] = ["attention", "running", "ready", "ended"];

/// The newest reply timestamp from an agent's `peek` messages: prefers a
/// completed final reply (`!owner && !response`), and when the agent is not
/// actively running falls back to any non-owner message with a timestamp.
pub fn reply_ms_from_peek<'a>(
    state: &str,
    messages: impl Iterator<Item = (bool, bool, &'a str, i64)> + Clone,
) -> Option<i64> {
    let final_reply = messages
        .clone()
        .filter(|(owner, response, text, ts)| {
            !owner && !response && !text.trim().is_empty() && *ts > 0
        })
        .map(|(_, _, _, ts)| ts)
        .last();
    if final_reply.is_some() {
        return final_reply;
    }
    if matches!(state, "running" | "starting" | "team_working") {
        return None;
    }
    messages
        .filter(|(owner, _, text, ts)| !owner && !text.trim().is_empty() && *ts > 0)
        .map(|(_, _, _, ts)| ts)
        .last()
}

/// Sort key for an overview agent within its lane: newest last reply or
/// finished turn first, then newest activity (`updated_ms`), then `key`.
pub fn order_key<'a>(
    state: &str,
    last_reply_ms: Option<i64>,
    has_peek: bool,
    updated_ms: i64,
    key: &'a str,
) -> (std::cmp::Reverse<i64>, std::cmp::Reverse<i64>, &'a str) {
    let reply_or_finish = match state {
        "question" | "approval" => last_reply_ms.unwrap_or(0).max(updated_ms),
        "exited" => last_reply_ms.unwrap_or(updated_ms),
        "running" | "starting" | "team_working" => last_reply_ms.unwrap_or(0),
        _ => match last_reply_ms {
            Some(ts) => ts,
            None if has_peek => 0,
            None => updated_ms,
        },
    };
    (
        std::cmp::Reverse(reply_or_finish),
        std::cmp::Reverse(updated_ms),
        key,
    )
}

/// Sort key for a JSON overview agent entry (`dashboard` plugin and helpers).
pub fn json_order_key(agent: &Value) -> (std::cmp::Reverse<i64>, std::cmp::Reverse<i64>, &str) {
    let state = agent["state"].as_str().unwrap_or_default();
    let peek = agent["peek"].as_array();
    let last_reply_ms = agent["last_reply_ms"]
        .as_i64()
        .filter(|ts| *ts > 0)
        .or_else(|| {
            let messages = peek.into_iter().flatten().map(|m| {
                (
                    m["owner"] == true,
                    m["response"] == true,
                    m["text"].as_str().unwrap_or_default(),
                    m["ts_ms"].as_i64().unwrap_or_default(),
                )
            });
            reply_ms_from_peek(state, messages)
        });
    order_key(
        state,
        last_reply_ms,
        peek.is_some(),
        agent["updated_ms"].as_i64().unwrap_or_default(),
        lane_key(agent),
    )
}

/// Whether the dashboard leaves an agent out until muted ones are asked for: a
/// muted one, unless an approval waits, which alerts the owner anyway. The
/// apps' list by state leaves the same ones out. Snoozed and settled are the
/// app's own: messaging leaves those out (`plugins/app/src/app_server/put_away.rs`).
pub fn quiet(agent: &Value) -> bool {
    agent["muted"] == true && agent["state"] != "approval"
}

/// The top bar's verdict: how many need the owner and how many work, in the
/// words the apps' own screens use.
pub fn verdict(needs: usize, working: usize) -> String {
    let parts: Vec<String> = [
        (needs > 0).then(|| format!("{needs} {} you", if needs == 1 { "needs" } else { "need" })),
        (working > 0).then(|| format!("{working} working")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        "All quiet".into()
    } else {
        parts.join(" · ")
    }
}

/// What a project's row says of its agents: how many need the owner, work, and are ready, else
/// how many `ended` today. `counts` are in the lanes' order.
pub fn project_spans([needs, working, ready, ended]: [usize; 4]) -> Vec<Value> {
    let mut spans = Vec::new();
    if needs > 0 {
        let words = if needs == 1 { "needs you" } else { "need you" };
        spans.push(json!({"text": format!("{needs} {words}"), "tone": "ask"}));
    }
    if working > 0 {
        spans.push(json!({"text": format!("{working} working"), "tone": "ok"}));
    }
    if ready > 0 {
        spans.push(json!({"text": format!("{ready} ready")}));
    }
    if spans.is_empty() {
        let words = if ended > 0 {
            format!("{ended} ended today")
        } else {
            "No live agents".into()
        };
        spans.push(json!({"text": words, "faint": true}));
    }
    spans
}

/// How many projects there are, and how many have agents live, on the Overview.
pub fn projects_text(total: usize, active: usize) -> String {
    match (total, active) {
        (0, _) => "None yet".into(),
        (_, 0) => total.to_string(),
        _ => format!("{total} · {active} active"),
    }
}

/// The same, under the Projects page's title.
pub fn projects_subtitle(total: usize, active: usize) -> String {
    let projects = match total {
        0 => return "No projects yet".into(),
        1 => "1 project".to_owned(),
        _ => format!("{total} projects"),
    };
    if active > 0 {
        format!("{projects} · {active} active")
    } else {
        projects
    }
}

/// A conversation's key cut to 16 characters, always the same: FNV-1a.
pub fn short_key(key: &str) -> String {
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Where a project stands in the Overview's Project menu: Chats first, then those with an agent
/// that needs the owner, then by name.
pub fn project_option_key(name: &str, asks: bool) -> (bool, bool, String) {
    (name != crate::CHATS, !asks, name.to_owned())
}

/// The lane a narrow Overview opens on: Needs you while `needs` agents wait there.
pub fn open_lane(needs: usize) -> &'static str {
    if needs > 0 {
        "lane:needs"
    } else {
        "lane:working"
    }
}

/// The lanes. One out of usage waits on the owner, after those that ask.
pub fn lanes(overview: &Value) -> Lanes<'_> {
    let mut seen = HashSet::new();
    let mut lanes = Lanes::default();
    for name in LISTS {
        let lane = match name {
            "attention" => &mut lanes.needs,
            "running" => &mut lanes.working,
            "ready" => &mut lanes.ready,
            _ => &mut lanes.ended,
        };
        for agent in overview[name].as_array().into_iter().flatten() {
            let key = lane_key(agent);
            if !key.is_empty() && seen.insert(key.to_owned()) {
                lane.push(agent);
            }
        }
    }
    let (limited, ready): (Vec<&Value>, Vec<&Value>) = std::mem::take(&mut lanes.ready)
        .into_iter()
        .partition(|agent| agent["state"] == "limited");
    lanes.needs.extend(limited);
    lanes.ready = ready;
    lanes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_conversation_counts_once_in_its_first_lane() {
        let overview = json!({
            "attention": [{"id": "a", "conversation_key": "c-a"}],
            "running": [
                {"id": "b", "conversation_key": "c-b", "muted": true},
                {"id": "a2", "conversation_key": "c-a"},
                {"id": "", "conversation_key": ""},
            ],
            "ready": [{"id": "d", "conversation_key": ""}, {"id": "e", "conversation_key": "c-e"},
                {"id": "f", "conversation_key": "c-f", "state": "limited"}],
            "ended": [{"id": "x", "conversation_key": "c-b"}, {"id": "y", "conversation_key": "c-y"}],
        });
        let lanes = lanes(&overview);
        let ids = |lane: &[&Value]| {
            lane.iter()
                .map(|a| a["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&lanes.needs), ["a", "f"]);
        assert_eq!(ids(&lanes.working), ["b"]);
        assert_eq!(ids(&lanes.ready), ["d", "e"]);
        assert_eq!(ids(&lanes.ended), ["y"]);
    }
}
