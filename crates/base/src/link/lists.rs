//! The lists a worker tells its coordinator beside its live agents, by the same
//! lines ([`super::agents`]): each whole once a link, then only the rows that
//! changed. The coordinator asks for none of them. A list whose entries are
//! many is told entry by entry, and what else its answer says as one row; a
//! small one is one row.

use super::agents::Entry;
use serde_json::{Map, Value, json};
use std::time::Duration;
use vendetta_protocol::{Event, Topic};

/// The first link protocol that tells them.
pub const PROTOCOL: u32 = 11;

pub struct List {
    /// The method that answers it.
    pub method: &'static str,
    /// The event topics after which it may be another.
    pub events: &'static [Topic],
    /// How long after its last answer it is looked at again at the soonest.
    pub least: Duration,
    /// The fields of the answer that hold entries, each a row.
    entries: &'static [&'static str],
}

const SOON: Duration = Duration::from_millis(500);

const fn small(method: &'static str, events: &'static [Topic]) -> List {
    List {
        method,
        events,
        least: SOON,
        entries: &[],
    }
}

pub const LISTS: &[List] = &[
    List {
        method: "list_history",
        events: &[Topic::History],
        least: SOON,
        entries: &["entries"],
    },
    List {
        method: "overview",
        events: &[
            Topic::Agents,
            Topic::History,
            Topic::Alerts,
            Topic::Live,
            Topic::Tasks,
            Topic::Schedules,
        ],
        // As often as the app reads it.
        least: Duration::from_secs(2),
        entries: &["attention", "running", "ready", "ended"],
    },
    small("list_projects", &[Topic::Projects]),
    small("project_files", &[Topic::ProjectFiles]),
    small("alerts", &[Topic::Alerts]),
    small("agent_notes", &[Topic::Notes]),
    small("live", &[Topic::Live]),
    small("notifications", &[Topic::Notifications]),
    List {
        method: "pictures",
        events: &[Topic::History],
        least: SOON,
        entries: &["pictures"],
    },
    small("plugin_offers", &[Topic::Services, Topic::Ui]),
    small("harnesses", &[Topic::Harnesses]),
];

/// Whether a list may be another after `event`.
pub fn changes(event: &Event) -> bool {
    let topic = event.topic();
    LISTS.iter().any(|list| list.events.contains(&topic))
}

pub fn list(method: &str) -> Option<&'static List> {
    LISTS.iter().find(|list| list.method == method)
}

/// The field of an entry's row that says which list of the answer it is in.
const IN: &str = "@in";
/// The field of the row that holds the rest of the answer.
const REST: &str = "@rest";
/// When the answer was made: another each time, and no news.
const MADE: &str = "as_of_ms";

impl List {
    /// What it is asked with: as many conversations as the app reads.
    pub fn arguments(&self) -> Value {
        match self.method {
            "list_history" => json!({"limit": 2000}),
            _ => json!({}),
        }
    }

    /// `answer` as rows.
    pub fn rows(&self, mut answer: Value) -> Value {
        let mut rows = Vec::new();
        for field in self.entries {
            let fields = answer.as_object_mut();
            let Some(Value::Array(entries)) = fields.and_then(|fields| fields.remove(*field))
            else {
                continue;
            };
            for mut entry in entries {
                if let Some(row) = entry.as_object_mut() {
                    row.insert(IN.into(), json!(field));
                    rows.push(entry);
                }
            }
        }
        if let Some(rest) = answer.as_object_mut() {
            rest.remove(MADE);
        }
        rows.push(json!({ REST: answer }));
        json!(rows)
    }

    /// The answer `rows` are of, but for when it was made and its entries'
    /// handles.
    pub fn answer<'a>(&self, rows: impl Iterator<Item = &'a Entry>) -> Value {
        let mut answer = Map::new();
        let mut lists: Vec<Vec<Value>> = self.entries.iter().map(|_| Vec::new()).collect();
        for row in rows {
            if let Some(Value::Object(rest)) = row.get(REST) {
                answer.extend(rest.clone());
                continue;
            }
            let field = row.get(IN).and_then(Value::as_str).unwrap_or_default();
            if let Some(at) = self.entries.iter().position(|entries| *entries == field) {
                let mut entry = row.clone();
                entry.remove(IN);
                lists[at].push(Value::Object(entry));
            }
        }
        for (field, entries) in self.entries.iter().zip(lists) {
            answer.insert((*field).to_owned(), Value::Array(entries));
        }
        Value::Object(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::super::agents::{Copy, Teller};
    use super::*;

    #[test]
    fn a_change_is_told_alone_and_the_answer_is_whole_again() {
        let history = list("list_history").unwrap();
        let (mut teller, mut copy) = (Teller::default(), Copy::default());
        let row = |key: &str, title: &str| json!({"process_key": key, "conversation_key": key, "title": title});
        let answer = |title: &str| {
            json!({"incomplete": true,
            "entries": [row("a", "one"), row("b", title)]})
        };
        copy.take(teller.line(&history.rows(answer("two")), true).unwrap());
        assert_eq!(history.answer(copy.last()), answer("two"));
        let line = teller.line(&history.rows(answer("three")), true).unwrap();
        assert_eq!(line.changed.len(), 1, "{line:?}");
        copy.take(line);
        assert_eq!(history.answer(copy.last()), answer("three"));
    }

    #[test]
    fn an_overview_made_anew_is_no_news_and_an_entry_that_moves_is() {
        let overview = list("overview").unwrap();
        let mut teller = Teller::default();
        let board = |made: i64, running: Value, ready: Value| {
            overview.rows(
                json!({"as_of_ms": made, "attention": [], "running": running,
                "ready": ready, "ended": [], "tasks": {"available": true}}),
            )
        };
        let one = json!([{"process_key": "p", "conversation_key": "c"}]);
        let first = teller.line(&board(1, one.clone(), json!([])), false);
        assert!(first.is_some_and(|line| line.changed.len() == 2));
        assert_eq!(teller.line(&board(2, one.clone(), json!([])), false), None);
        let moved = teller.line(&board(3, json!([]), one), false).unwrap();
        assert_eq!((moved.changed.len(), moved.gone.len()), (1, 0));
    }

    #[test]
    fn a_small_list_is_one_row_with_its_numbers() {
        let alerts = list("alerts").unwrap();
        let answer = json!({"alerts": [{"id": 5}, {"id": 6}]});
        let (mut teller, mut copy) = (Teller::default(), Copy::default());
        let line = teller.line(&alerts.rows(answer.clone()), false).unwrap();
        assert_eq!(line.changed.len(), 1);
        copy.take(line);
        assert_eq!(alerts.answer(copy.last()), answer);
    }
}
