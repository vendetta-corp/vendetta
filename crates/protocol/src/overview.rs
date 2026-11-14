//! The Overview's lanes, read from the worker's `overview`: Needs you
//! (`attention`), Working (`running`), and Ready (`ready`), each in the
//! worker's order, a conversation counted once, in the first lane that holds
//! it. The dashboard plugin draws them and messaging's status Live Activity
//! counts them, so the two always agree.

use serde_json::Value;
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
    lanes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_conversation_counts_once_in_its_first_lane() {
        let overview = json!({
            "attention": [{"id": "a", "conversation_key": "c-a"}],
            "running": [
                {"id": "b", "conversation_key": "c-b", "muted": true},
                {"id": "a2", "conversation_key": "c-a"},
                {"id": "", "conversation_key": ""},
            ],
            "ready": [{"id": "d", "conversation_key": ""}, {"id": "e", "conversation_key": "c-e"}],
            "ended": [{"id": "x", "conversation_key": "c-b"}, {"id": "y", "conversation_key": "c-y"}],
        });
        let lanes = lanes(&overview);
        let ids = |lane: &[&Value]| {
            lane.iter()
                .map(|a| a["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&lanes.needs), ["a"]);
        assert_eq!(ids(&lanes.working), ["b"]);
        assert_eq!(ids(&lanes.ready), ["d", "e"]);
        assert_eq!(ids(&lanes.ended), ["y"]);
    }
}
