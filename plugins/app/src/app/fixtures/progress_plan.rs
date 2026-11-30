//! `fixtures/app/progress-plan.json`: one chat's Progress as the router and
//! the app hub show it, played by the real router over the hub. Besides
//! `frames` and `expect`, it has `steps`: the same frames in order, each
//! step with a `note`, what the strip shows then (`strip`), and for a reply
//! to an item, the `send` the client sent (`client`) and the prompt the agent
//! received (`agent_prompt`); and `plan`: the `vendetta agent plan set` words
//! (`cli`) that set one list (`snapshot`), with the `progress` the server
//! derives for it and for the all-done list (`all_done`); and the chat's
//! Progress as a snapshot holds it (`snapshot_progress`). Clock-based IDs are
//! renumbered so the file stays the same.
use super::*;
use std::collections::HashMap;

const LEAD: &str = "t-lead";
const LOGIN: &str = "vendetta://conversation/33522299dc9eb0fab539d7973e50fc54";
const TESTS: &str = "vendetta://conversation/bbfe1787f7781a2f7b02b27c5b567d44";
const DOCS: &str = "vendetta://conversation/20da6115d49be4de1668fee2849bbcf2";
const REPLY: &str = "/reply/fb7a19ec09d7f2c1";
const CHANGE: &str = "vendetta://page/diff/change-ab12cd34";

fn item(status: &str, text: &str, link: Option<&str>, change: Option<&str>) -> Value {
    let mut item = json!({"text": text, "status": status});
    if let Some(link) = link {
        item["link"] = json!(link);
    }
    if let Some(change) = change {
        item["change"] = json!(change);
    }
    item
}

fn list(items: Vec<Value>) -> Value {
    json!({"phases": [{"name": "Release", "items": items}]})
}

/// Gives clock-based IDs stable names, in the order they first appear.
#[derive(Default)]
struct Names {
    topic: String,
    messages: HashMap<String, String>,
    plans: HashMap<String, String>,
    plan_revs: HashMap<u64, u64>,
    message_revs: HashMap<u64, u64>,
    edits: i64,
}

impl Names {
    fn message(&mut self, id: &str) -> String {
        let next = 201 + self.messages.len();
        self.messages
            .entry(id.to_owned())
            .or_insert_with(|| next.to_string())
            .clone()
    }

    fn plan(&mut self, id: &str) -> String {
        let next = if self.plans.is_empty() {
            "p-7f3a".to_owned()
        } else {
            format!("p-{}", self.plans.len() + 1)
        };
        self.plans.entry(id.to_owned()).or_insert(next).clone()
    }

    fn rev(map: &mut HashMap<u64, u64>, rev: &Value) -> Value {
        let next = map.len() as u64 + 1;
        json!(*map.entry(rev.as_u64().unwrap()).or_insert(next))
    }

    /// A message's time follows its name: clock milliseconds can repeat.
    fn time(id: &str) -> Value {
        json!(1_700_000_000_000 + id.parse::<i64>().unwrap() * 1000)
    }

    /// Each edit's time, in order.
    fn edited(&mut self) -> Value {
        self.edits += 1;
        json!(1_700_000_500_000 + self.edits * 1000)
    }

    fn progress(&mut self, progress: &mut Value) {
        progress["id"] = json!(self.plan(progress["id"].as_str().unwrap()));
        progress["rev"] = Self::rev(&mut self.plan_revs, &progress["rev"]);
    }

    fn frame(&mut self, mut frame: Value) -> Value {
        if let Some(object) = frame.as_object_mut() {
            object.remove("seq");
        }
        if frame.get("topic").is_some_and(Value::is_string) {
            frame["topic"] = json!(LEAD);
        }
        if frame["type"] == "agent_progress" && frame.get("progress").is_some() {
            self.progress(&mut frame["progress"]);
        }
        if let Some(id) = frame.get("id").and_then(Value::as_str).map(str::to_owned) {
            frame["id"] = json!(self.message(&id));
        }
        if let Some(message) = frame.get_mut("message") {
            let id = self.message(message["id"].as_str().unwrap());
            message["id"] = json!(id);
            message["topic"] = json!(LEAD);
            message["ts"] = Self::time(&id);
            if message.get("rev").is_some() {
                message["rev"] = Self::rev(&mut self.message_revs, &message["rev"]);
            }
            if message.get("edited").is_some() {
                message["edited"] = self.edited();
            }
            if message.get("progress").is_some() {
                self.progress(&mut message["progress"]);
            }
            for key in ["progress_update", "progress_item"] {
                if let Some(plan) = message[key]["plan"].as_str().map(str::to_owned) {
                    message[key]["plan"] = json!(self.plan(&plan));
                }
            }
        }
        frame
    }
}

/// What the strip shows of a plan: its counts and the items it names.
fn strip(progress: &Value) -> Value {
    let summary = &progress["summary"];
    let text = |key: &str| summary[key]["text"].clone();
    let mut shown = json!({"done": summary["done"], "total": summary["total"],
        "now": text("now"), "next": text("next")});
    if summary.get("last_done").is_some() {
        shown["last_done"] = text("last_done");
    }
    shown
}

pub(super) fn progress_plan() -> Value {
    let (_directory, harness, hub, mut router) = crate::router_tests::app_fixture("idle");
    router.tick().unwrap();
    let chat_topic = hub.lock().snapshot_json()["topics"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    {
        // The chats the items' links name, as the router reports them.
        let mut state = hub.lock();
        for (link, chat) in [(LOGIN, "t-login"), (TESTS, "t-tests"), (DOCS, "t-docs")] {
            let hash = vendetta_protocol::reference::parse(link).unwrap().hash;
            state.chats.insert(hash, chat.into());
        }
    }
    let mut names = Names {
        topic: chat_topic,
        ..Names::default()
    };
    let mut seen = hub.lock().seq;
    let mut frames = Vec::new();
    let mut steps = Vec::new();
    let mut take = |names: &mut Names, frames: &mut Vec<Value>| -> Vec<Value> {
        let state = hub.lock();
        let events: Vec<Value> = state
            .recorded()
            .into_iter()
            .filter(|(seq, _)| *seq > seen)
            .map(|(_, event)| serde_json::from_str(&event).unwrap())
            .collect();
        seen = state.seq;
        drop(state);
        let ours = names.topic.clone();
        let chosen: Vec<Value> = events
            .into_iter()
            .filter(|event| {
                let topic = event["topic"]
                    .as_str()
                    .or(event["message"]["topic"].as_str());
                topic == Some(ours.as_str())
                    && matches!(
                        event["type"].as_str(),
                        Some("agent_progress" | "message" | "edit" | "outcome")
                    )
            })
            .map(|event| names.frame(event))
            .collect();
        frames.extend(chosen.iter().cloned());
        chosen
    };
    let mut step = |note: &str,
                    todos: Option<Value>,
                    names: &mut Names,
                    frames: &mut Vec<Value>,
                    router: &mut vendetta_chat_router::router::Router| {
        if let Some(todos) = todos {
            harness.lock().todos = Some(todos);
        }
        router.tick().unwrap();
        let chosen = take(names, frames);
        let mut step = json!({"note": note, "frames": chosen});
        if let Some(progress) = chosen
            .iter()
            .rev()
            .find(|frame| frame["type"] == "agent_progress")
            && let Some(progress) = progress.get("progress")
        {
            step["strip"] = strip(progress);
        }
        step
    };

    let created = list(vec![
        item("in_progress", "Fix login token refresh", Some(LOGIN), None),
        item("pending", "Tests for expired tokens", Some(TESTS), None),
        item("pending", "Update the auth docs", Some(DOCS), None),
        item("pending", "Review the members' changes", None, None),
        item("pending", "Ship to the phone build", None, None),
    ]);
    steps.push(step(
        "Created: the strip and the card.",
        Some(created),
        &mut names,
        &mut frames,
        &mut router,
    ));
    let login = format!("{LOGIN}{REPLY}");
    let changed = list(vec![
        item(
            "done",
            "Fix login token refresh",
            Some(&login),
            Some(CHANGE),
        ),
        item("in_progress", "Tests for expired tokens", Some(TESTS), None),
        item("pending", "Update the auth docs", Some(DOCS), None),
        item("pending", "Review the members' changes", None, None),
        item("pending", "Ship to the phone build", None, None),
    ]);
    let changed_step = step(
        "Changed: login done with its reply and change; tests started.",
        Some(changed.clone()),
        &mut names,
        &mut frames,
        &mut router,
    );
    let plan = changed_step["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["type"] == "agent_progress")
        .map(|frame| frame["progress"].clone());
    steps.push(changed_step);

    // Something else posts: the owner's message, so the next change posts anew.
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "c-8".into(),
        device: None,
        topic: Some(names.topic.clone()),
        text: Some("Go on".into()),
        reply_to: None,
        progress_item: None,
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    })
    .unwrap();
    let added = list(vec![
        item(
            "done",
            "Fix login token refresh",
            Some(&login),
            Some(CHANGE),
        ),
        item("in_progress", "Tests for expired tokens", Some(TESTS), None),
        item("pending", "Update the auth docs", Some(DOCS), None),
        item("pending", "Migrate stored sessions", None, None),
        item("pending", "Review the members' changes", None, None),
        item("pending", "Ship to the phone build", None, None),
    ]);
    steps.push(step(
        "Something else posted after the first update; an item added posts a new update.",
        Some(added),
        &mut names,
        &mut frames,
        &mut router,
    ));
    let edited = list(vec![
        item(
            "done",
            "Fix login token refresh",
            Some(&login),
            Some(CHANGE),
        ),
        item("done", "Tests for expired tokens", Some(TESTS), None),
        item("pending", "Migrate stored sessions", None, None),
        item("pending", "Review the members' changes", None, None),
        item("pending", "Ship to the phone build", None, None),
    ]);
    steps.push(step(
        "Still the newest: the next change (tests done, docs removed) edits it, its changes counted from the list before it.",
        Some(edited),
        &mut names,
        &mut frames,
        &mut router,
    ));
    let done = list(vec![
        item(
            "done",
            "Fix login token refresh",
            Some(&login),
            Some(CHANGE),
        ),
        item("done", "Tests for expired tokens", Some(TESTS), None),
        item("done", "Migrate stored sessions", None, None),
        item("done", "Review the members' changes", None, None),
        item("done", "Ship to the phone build", None, None),
    ]);
    let all_done = step(
        "All done: the strip stays, and the newest update is edited again.",
        Some(done.clone()),
        &mut names,
        &mut frames,
        &mut router,
    );
    let done_progress = all_done["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["type"] == "agent_progress")
        .map(|frame| frame["progress"].clone());
    steps.push(all_done);

    // The owner replies to item 1 from the strip.
    let plan_id = hub.lock().progress.get(&names.topic).unwrap().id.clone();
    let text = "Did you also cover the expired-token case?";
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "c-9".into(),
        device: None,
        topic: Some(names.topic.clone()),
        text: Some(text.into()),
        reply_to: None,
        progress_item: Some(wire::ProgressItemTarget {
            plan: plan_id.clone(),
            item: "1".into(),
        }),
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    })
    .unwrap();
    let mut reply = step(
        "The owner replies to item 1 from the strip.",
        None,
        &mut names,
        &mut frames,
        &mut router,
    );
    reply["client"] = json!({"type": "send", "client_id": "c-9", "topic": LEAD, "text": text,
        "progress_item": {"plan": names.plan(&plan_id), "item": "1"}});
    reply["agent_prompt"] = mutations(&harness).last().unwrap().1["text"].clone();
    steps.push(reply);
    steps.push(step(
        "Cleared (or the conversation changed): the strip goes; the chat posts nothing.",
        Some(Value::Null),
        &mut names,
        &mut frames,
        &mut router,
    ));

    let lead = topic(LEAD, "✓ vendetta / Lead", Some("g1"), 0);
    let mut all = vec![snapshot("a", 10, vec![lead], Vec::new())];
    all.extend(
        frames
            .iter()
            .enumerate()
            .map(|(index, frame)| event(11 + index as u64, frame.clone())),
    );
    let chat: Vec<Value> = frames
        .iter()
        .filter(|frame| matches!(frame["type"].as_str(), Some("message")))
        .map(|frame| {
            let message = &frame["message"];
            let mut shown = json!({"id": message["id"], "from": message["from"],
                "text": message["text"], "history": false});
            if message["from"] == "owner" {
                shown["delivery"] = json!("accepted");
            }
            shown
        })
        .collect();
    let chat: Vec<Value> = chat
        .into_iter()
        .map(|mut shown| {
            // A message edited later shows its newest text.
            if let Some(edit) = frames
                .iter()
                .rev()
                .find(|frame| frame["type"] == "edit" && frame["message"]["id"] == shown["id"])
            {
                shown["text"] = edit["message"]["text"].clone();
            }
            shown
        })
        .collect();
    json!({
        "description": "One chat's Progress, played by the router over the app hub: the card once a plan is created, the strip's agent_progress after each change, a short update (done and started), an owner message, a new update (added), that update edited in place while newest (done, added, removed), the all-done plan, an owner reply to an item with the prompt the agent receives, and the clearing agent_progress. Cards and updates notify no one and count as read.",
        "frames": all,
        "expect": {
            "topics": [{"id": LEAD, "title": "Lead", "state": "idle", "read": 0}],
            "messages": {LEAD: chat},
            "queues": {},
            "unread": {LEAD: 0},
        },
        "steps": steps,
        "snapshot_progress": [{"topic": LEAD, "progress": plan.clone()}],
        "plan": {
            "cli": ["vendetta", "agent", "plan", "set", "--phase", "Release",
                format!("done:Fix login token refresh {login} {CHANGE}"),
                format!("in_progress:Tests for expired tokens {TESTS}"),
                format!("Update the auth docs {DOCS}"),
                "Review the members' changes",
                "Ship to the phone build"],
            "snapshot": changed,
            "progress": plan,
            "all_done": {"snapshot": done, "progress": done_progress},
        },
    })
}
