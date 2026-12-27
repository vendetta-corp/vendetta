//! What the chat lists ask of the engine across chats, in one call each:
//! every chat's unread count, the total the badge shows, the chats Mark as
//! Read would mark, and the messages a search finds with their snippets.
use crate::chat::{Chat, ROOT};
use crate::fold;
use crate::models::Message;
use crate::switcher::rank_hits;
use std::collections::HashMap;

/// A message a search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// Its chat; none for the root chat.
    pub topic: Option<String>,
    pub id: String,
    /// When it was sent, as hits rank.
    pub ts: i64,
    /// Its text around the query, plain, as the list previews it.
    pub snippet: String,
    /// The folded routine run holding it (its first card's ID), which a
    /// client expands to show it.
    pub run: Option<String>,
}

/// The routine run folding message `id` of a chat's `list`, found once per chat.
fn routine_run_of<'a>(
    runs: &mut HashMap<&'a str, Vec<crate::rows::RoutineRun>>,
    key: &'a str,
    list: &[Message],
    id: &str,
) -> Option<String> {
    if !list.iter().any(|m| m.routine) {
        return None;
    }
    let runs = runs
        .entry(key)
        .or_insert_with(|| crate::rows::routine_runs(list.to_vec()).1);
    runs.iter()
        .find(|run| {
            run.messages
                .iter()
                .any(|m| m.id == id || m.id.split_once('~').is_some_and(|(base, _)| base == id))
        })
        .map(|run| run.id.clone())
}

impl Chat {
    /// Each held chat's unread messages, by topic, those with any.
    pub fn unread_counts(&self) -> Vec<(String, usize)> {
        self.state
            .topics
            .keys()
            .filter_map(|id| {
                let n = self.unread(Some(id));
                (n > 0).then(|| (id.clone(), n))
            })
            .collect()
    }

    /// Unread across the chats that notify, as the app icon counts them:
    /// agent chats and Master, without muted ones; the root command chat is
    /// not shown.
    pub fn total_unread(&self) -> usize {
        self.state
            .topics
            .values()
            .filter(|t| !t.muted)
            .map(|t| self.unread(Some(&t.id)))
            .sum()
    }

    /// The chats with an agent message newer than what was read, as Mark as
    /// Read would mark them: of `among`, or every held chat.
    pub fn markable(&self, among: Option<&[&str]>) -> Vec<String> {
        let logged = |id: &str| self.line(Some(id)).is_some_and(|line| line.unread > 0);
        let marks = |id: &str| logged(id) || self.unread_upto(Some(id)).is_some();
        match among {
            Some(ids) => ids
                .iter()
                .filter(|id| self.state.topics.contains_key(**id) && marks(id))
                .map(|id| (*id).to_owned())
                .collect(),
            None => self
                .state
                .topics
                .keys()
                .filter(|id| marks(id))
                .cloned()
                .collect(),
        }
    }

    /// Messages whose text, transcript, or responses hold the query, ignoring
    /// case and diacritics: those in unmuted chats first, each newest first,
    /// at most `limit`; only `topic`'s chat when given (`Some(None)`: the root
    /// chat). A query shorter than 2 characters finds nothing.
    pub fn search(&self, query: &str, topic: Option<Option<&str>>, limit: usize) -> Vec<Hit> {
        let query = query.trim_matches([' ', '\t']);
        if query.chars().count() < 2 {
            return Vec::new();
        }
        let matcher = fold::Matcher::new(query);
        let mut found = Vec::new();
        for (key, list) in &self.state.messages {
            if key != ROOT && !self.state.topics.contains_key(key) {
                continue;
            }
            if let Some(only) = topic
                && key != only.unwrap_or(ROOT)
            {
                continue;
            }
            for message in list {
                if said(message).any(|text| matcher.matches(text)) {
                    found.push((key.as_str(), message));
                }
            }
        }
        let times: Vec<i64> = found.iter().map(|(_, m)| m.ts).collect();
        let muted: Vec<bool> = found
            .iter()
            .map(|(k, _)| self.state.topics.get(*k).is_some_and(|t| t.muted))
            .collect();
        let mut runs: HashMap<&str, Vec<crate::rows::RoutineRun>> = HashMap::new();
        rank_hits(&times, &muted, limit)
            .into_iter()
            .map(|i| {
                let (key, message) = found[i];
                let run = routine_run_of(&mut runs, key, self.list(key), &message.id);
                // The text that says it before one that only holds it, such as in a link's target.
                let mut texts = said(message).filter(|text| matcher.matches(text));
                let first = texts.clone().next().unwrap_or_default();
                let text = texts
                    .find(|text| matcher.matches(&plain(text)))
                    .unwrap_or(first);
                Hit {
                    topic: (key != ROOT).then(|| key.to_owned()),
                    run,
                    id: message.id.clone(),
                    ts: message.ts,
                    snippet: snippet(text, query),
                }
            })
            .collect()
    }
}

/// What a message says: its text, transcript, and responses.
fn said(message: &Message) -> impl Iterator<Item = &str> + Clone {
    std::iter::once(message.text.as_str())
        .chain(message.transcript.as_deref())
        .chain(message.responses.iter().flatten().map(String::as_str))
}

/// Markdown links and images as their labels.
fn link_labels(text: &str) -> String {
    if !text.contains("](") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let image = open > 0 && rest.as_bytes()[open - 1] == b'!';
        let after = &rest[open + 1..];
        let link = after.find(']').and_then(|close| {
            let label = &after[..close];
            let target = after[close + 1..].strip_prefix('(')?;
            let end = target.find(|c: char| c == ')' || c.is_whitespace())?;
            (target.as_bytes()[end] == b')').then(|| (label, close + 1 + 1 + end + 1))
        });
        match link {
            Some((label, used)) => {
                out.push_str(&rest[..if image { open - 1 } else { open }]);
                out.push_str(label);
                rest = &after[used..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A text on one line, as the chat list previews it: without link targets,
/// bold, code, or heading marks.
fn plain(text: &str) -> String {
    let labelled = link_labels(text).replace("**", "").replace('`', "");
    let lines: Vec<&str> = labelled
        .lines()
        .map(|line| line.trim_start_matches('#').trim())
        .collect();
    one_line(&lines.join(" "))
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where a folded query starts in a text, in characters.
fn place(chars: &[char], needle: &str) -> Option<usize> {
    // Fold char by char, keeping where each folded part came from.
    let mut folded = String::with_capacity(chars.len());
    let mut from = Vec::with_capacity(chars.len());
    for (i, c) in chars.iter().enumerate() {
        let part = fold::fold(c.encode_utf8(&mut [0; 4]));
        from.extend(std::iter::repeat_n(i, part.len()));
        folded.push_str(&part);
    }
    folded.find(needle).map(|byte| from[byte])
}

/// A found message's text around the query, `plain`, and from a word just
/// before the match when it comes later, so the match shows; as written where
/// the match is in what `plain` leaves out, such as a link's target. At most
/// 140 characters, and "…" when it starts later.
pub fn snippet(text: &str, query: &str) -> String {
    let needle = fold::fold(query.trim_matches([' ', '\t']));
    let plain: Vec<char> = plain(text).chars().collect();
    let prefix = |chars: &[char], from: usize| chars[from..].iter().take(140).collect::<String>();
    if needle.is_empty() {
        return prefix(&plain, 0);
    }
    let (chars, at) = match place(&plain, &needle) {
        Some(at) => (plain, at),
        None => {
            let written: Vec<char> = one_line(text).chars().collect();
            match place(&written, &needle) {
                Some(at) => (written, at),
                None => (plain, 0),
            }
        }
    };
    if at < 40 {
        return prefix(&chars, 0);
    }
    // Inside one long word there is no word to start from.
    let word = (at - 30..=at).find(|&i| chars[i - 1] == ' ');
    format!("…{}", prefix(&chars, word.unwrap_or(at - 30)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::AgentState;
    use serde_json::{Value, json};

    #[test]
    fn a_muted_chat_counts_only_what_sounds_despite_the_mute() {
        let topic = |id: &str, muted: bool| {
            json!({"id": id, "title": id, "state": "idle", "master": false, "manager": false,
                   "read": "0", "created_ms": 1, "muted": muted, "kept": false, "ephemeral": false,
                   "reload_pending": false})
        };
        let message = |id: &str, topic: &str| json!({"id": id, "topic": topic, "from": "agent", "ts": 1, "kind": "text", "text": "Done", "format": "plain"});
        let mut chat = Chat::new();
        chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
            "root_read": "0", "queues": [], "topics": [topic("loud", false), topic("quiet", true)],
            "messages": [message("1", "loud"), message("2", "quiet"), message("3", "quiet"),
                {"id": "4", "topic": "quiet", "from": "agent", "ts": 1, "kind": "text", "text": "Run?", "format": "plain",
                 "approval": {"answerable": {"by": "now"}, "code": "ls", "title": "List", "tool": "Bash"}}]}));
        let mut counts = chat.unread_counts();
        counts.sort();
        assert_eq!(counts, vec![("loud".into(), 1), ("quiet".into(), 1)]);
        assert_eq!(chat.total_unread(), 1);
    }

    #[test]
    fn a_hit_shows_the_text_that_says_what_was_found() {
        let mut chat = Chat::new();
        chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
            "root_read": "0", "queues": [],
            "topics": [{"id": "t", "title": "t", "state": "idle", "master": false, "manager": false, "read": "0",
                "created_ms": 1, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false}],
            "messages": [{"id": "1", "topic": "t", "from": "agent", "ts": 1, "kind": "text", "format": "markdown",
                "text": "See [the notes](https://example.com/lease)", "responses": ["The lease ends early."]}]}));
        let shown = |query: &str| {
            let hits = chat.search(query, None, 10);
            hits.into_iter().map(|h| h.snippet).collect::<Vec<_>>()
        };
        assert_eq!(shown("lease"), ["The lease ends early."]);
        assert_eq!(shown("notes"), ["See the notes"]);
        // Only a link's target holds it.
        assert_eq!(
            shown("example.com"),
            ["See [the notes](https://example.com/lease)"]
        );
        assert!(shown("absent").is_empty());
    }

    #[test]
    fn progress_quiet_and_routine_messages_neither_count_nor_mark_nor_set_the_row() {
        let topic = json!({"id": "t", "title": "t", "state": "idle", "master": false, "manager": true,
            "read": "0", "created_ms": 1, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false});
        let msg = |id: &str, ts: i64, extra: Value| {
            let mut m = json!({"id": id, "topic": "t", "from": "agent", "ts": ts, "kind": "text", "text": "x", "format": "markdown"});
            m.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            m
        };
        let mut chat = Chat::new();
        chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
            "root_read": "0", "queues": [], "topics": [topic],
            "messages": [
                msg("1", 10, json!({})),
                msg("2", 20, json!({"format": "progress", "text": "", "responses": ["a"]})),
                msg("3", 30, json!({"quiet": true, "routine": true})),
            ]}));
        assert_eq!(chat.unread(Some("t")), 1);
        assert_eq!(chat.unread_upto(Some("t")), Some(1));
        assert_eq!(chat.activity(&chat.state.topics["t"]), 20);
        chat.mark_all_read(Some("t"));
        assert_eq!(chat.unread(Some("t")), 0);
        assert!(chat.markable(None).is_empty());
    }

    #[test]
    fn a_search_names_the_folded_run_holding_a_hit() {
        let topic = json!({"id": "t", "title": "t", "state": "idle", "master": false, "manager": true,
            "read": "0", "created_ms": 1, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false});
        let card = json!({"id": "1", "topic": "t", "from": "owner", "ts": 1, "kind": "text", "text": "Vendetta team update", "format": "plain",
            "origin": {"kind": "worker", "name": "Team update"}});
        let reply = json!({"id": "2", "topic": "t", "from": "agent", "ts": 2, "kind": "text", "text": "Routine zebra reply.", "format": "markdown",
            "quiet": true, "routine": true});
        let open = json!({"id": "3", "topic": "t", "from": "agent", "ts": 3, "kind": "text", "text": "Flagged zebra.", "format": "markdown"});
        let mut chat = Chat::new();
        chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
            "root_read": "0", "queues": [], "topics": [topic], "messages": [card, reply, open]}));
        let hits = chat.search("zebra", Some(Some("t")), 10);
        let run = |id: &str| hits.iter().find(|h| h.id == id).unwrap().run.clone();
        assert_eq!(run("2").as_deref(), Some("1"));
        assert_eq!(run("3"), None);
    }

    #[test]
    fn a_hit_shows_the_words_that_were_found() {
        let topic = json!({"id": "t", "title": "t", "state": "running", "master": false, "manager": false,
            "read": "0", "created_ms": 1, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false});
        let turn = json!({"id": "1", "topic": "t", "from": "agent", "ts": 1, "kind": "text", "text": "", "format": "progress",
            "responses": ["Reading the tests.", "The lease ends before the timer."]});
        let answer = json!({"id": "2", "topic": "t", "from": "agent", "ts": 2, "kind": "text", "text": "Fixed.", "format": "markdown",
            "responses": ["Now I renew the lease first."]});
        let note = json!({"id": "3", "topic": "t", "from": "owner", "ts": 3, "kind": "voice", "text": "", "format": "plain",
            "transcript": "What about the lease?"});
        let mut chat = Chat::new();
        chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
            "root_read": "0", "queues": [], "topics": [topic], "messages": [turn, answer, note]}));
        let said: Vec<String> = chat
            .search("lease", None, 10)
            .into_iter()
            .map(|hit| hit.snippet)
            .collect();
        assert_eq!(
            said,
            [
                "What about the lease?",
                "Now I renew the lease first.",
                "The lease ends before the timer."
            ]
        );
    }

    #[test]
    fn a_routine_team_update_leaves_a_managers_row_time_and_preview_alone() {
        let topic = json!({"id": "t", "title": "t", "state": "idle", "master": false, "manager": true,
            "read": "0", "created_ms": 1, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false});
        let card = json!({"id": "3", "topic": "t", "from": "owner", "ts": 500, "kind": "text", "text": "Vendetta team update", "format": "plain",
            "origin": {"kind": "worker", "name": "Team update"}});
        let work = json!({"id": "4", "topic": "t", "from": "agent", "ts": 510, "kind": "text", "text": "", "format": "progress", "responses": ["a"]});
        let reply = json!({"id": "5", "topic": "t", "from": "agent", "ts": 520, "kind": "text", "text": "Routine.", "format": "markdown", "quiet": true, "routine": true});
        let earlier = json!({"id": "1", "topic": "t", "from": "agent", "ts": 100, "kind": "text", "text": "Earlier answer", "format": "markdown"});
        let mut chat = Chat::new();
        chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
            "root_read": "0", "queues": [], "topics": [topic], "messages": [earlier, card, work, reply]}));
        assert_eq!(chat.activity(&chat.state.topics["t"]), 100);
        let preview = chat.row_preview(Some("t"), AgentState::Idle).unwrap();
        assert!(preview.contains("Earlier answer"), "{preview}");
    }

    #[test]
    fn a_chat_holding_only_routine_updates_counts_from_the_oldest_held() {
        let topic = |id: &str| {
            json!({"id": id, "title": id, "state": "idle", "master": false, "manager": true,
            "read": "0", "created_ms": 1, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false})
        };
        let card = json!({"id": "3", "topic": "t", "from": "owner", "ts": 500, "kind": "text", "text": "Vendetta team update", "format": "plain",
            "origin": {"kind": "worker", "name": "Team update"}});
        let reply = json!({"id": "5", "topic": "t", "from": "agent", "ts": 520, "kind": "text", "text": "Routine.", "format": "markdown", "quiet": true, "routine": true});
        let mut chat = Chat::new();
        chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
            "root_read": "0", "queues": [], "topics": [topic("t"), topic("new")], "messages": [card, reply]}));
        assert_eq!(chat.activity(&chat.state.topics["t"]), 500);
        assert_eq!(chat.activity(&chat.state.topics["new"]), 1);
    }

    #[test]
    fn what_a_chat_asks_and_the_buttons_that_answer_it_are_one_messages() {
        let topic = json!({"id": "t", "title": "t", "state": "approval", "master": false, "manager": false,
            "read": "0", "created_ms": 1, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false});
        let approval = |id: &str, code: &str, decision: Option<&str>| {
            let buttons = match decision {
                Some(_) => json!([]),
                None => {
                    json!([[{"text": "Allow once", "data": format!("a:{id}:allow")}, {"text": "Deny", "data": format!("a:{id}:deny")}]])
                }
            };
            let mut approval = json!({"tool": "Bash", "code": code});
            if let Some(decision) = decision {
                approval["decision"] = json!(decision);
            }
            json!({"id": id, "topic": "t", "from": "agent", "ts": 1, "kind": "text", "text": "Approval needed", "format": "plain", "approval": approval, "buttons": buttons})
        };
        let question = |id: &str, prompt: &str, resolved: bool| {
            json!({"id": id, "topic": "t", "from": "agent", "ts": 1, "kind": "text", "text": prompt, "format": "question",
                "question": {"prompt": prompt, "review": false, "multi": false, "freeform": false, "options": [], "actions": [], "extras": [], "submits_on_pick": true, "resolved": resolved},
                "buttons": [[{"text": "1", "data": format!("q:{id}:1")}]]})
        };
        let said = |id: &str| json!({"id": id, "topic": "t", "from": "agent", "ts": 1, "kind": "text", "text": "By the way", "format": "markdown"});
        let of = |topic: Value, messages: Vec<Value>, state: AgentState| {
            let mut chat = Chat::new();
            chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
                "root_read": "0", "queues": [], "topics": [topic], "messages": messages}));
            chat.asking(Some("t"), state)
                .map(|asking| (asking.message, asking.text))
        };
        let asking = |messages, state| of(topic.clone(), messages, state);
        let found = |message: &str, text: &str| Some((Some(message.into()), Some(text.into())));
        use AgentState::{Approval, Question, Running};
        // The one open longest, with how many are, not the newest message or the newest approval.
        let two = |newer| {
            vec![
                approval("1", "git push", None),
                approval("2", "rm -r dist", newer),
            ]
        };
        assert_eq!(
            asking(two(None), Approval),
            found("1", "2 approvals \u{b7} Wants to run git push")
        );
        assert_eq!(
            asking(two(Some("allowed")), Approval),
            found("1", "Wants to run git push")
        );
        assert_eq!(
            asking(vec![approval("1", "git push", None), said("2")], Approval),
            found("1", "Wants to run git push")
        );
        assert_eq!(
            asking(
                vec![question("1", "Which port?", false), said("2")],
                Question
            ),
            found("1", "Which port?")
        );
        // Only its terminal answers: an approval's words are not the chat's last ones.
        assert_eq!(asking(vec![said("1")], Approval), Some((None, None)));
        // A subagent's says whose it is, its task in quotes.
        let mut subagents = approval("1", "git push", None);
        subagents["approval"]["agent"] = json!("Link check");
        assert_eq!(
            asking(vec![subagents], Approval),
            found(
                "1",
                "Subagent \u{201c}Link check\u{201d} wants to run git push"
            )
        );
        // A list's row leaves its name out, and of several that it is a subagent's.
        let mut chat = Chat::new();
        let mut older = approval("1", "git push", None);
        older["approval"]["agent"] = json!("Link check");
        chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
            "root_read": "0", "queues": [], "topics": [topic.clone()], "messages": [older]}));
        let row = |chat: &Chat| chat.asking(Some("t"), Approval).unwrap().row.unwrap();
        assert_eq!(row(&chat), "Subagent wants to run git push");
        chat.apply(&json!({"type": "message", "seq": 2, "message": approval("2", "ls", None)}));
        assert_eq!(row(&chat), "2 approvals \u{b7} Wants to run git push");
        // One its card tells of is named, with nothing to press.
        let told = |decision| {
            let mut told = approval("1", "mkdir -p exp", decision);
            told["approval"]["terminal"] = json!(true);
            told["buttons"] = json!([]);
            vec![told, said("2")]
        };
        assert_eq!(
            asking(told(None), Approval),
            Some((None, Some("Wants to run mkdir -p exp".into())))
        );
        // Beside one that can be answered here it counts, and that one stands.
        let mut beside = told(None);
        beside.push(approval("3", "git push", None));
        assert_eq!(
            asking(beside, Approval),
            found("3", "2 approvals \u{b7} Wants to run git push")
        );
        assert_eq!(asking(told(Some("closed")), Approval), Some((None, None)));
        let mut chat = Chat::new();
        chat.apply(&json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
            "root_read": "0", "queues": [], "topics": [topic.clone()], "messages": told(None)}));
        assert!(!chat.asking(Some("t"), Approval).unwrap().whole);
        assert_eq!(
            asking(
                vec![question("1", "Which port?", true), said("2")],
                Question
            ),
            Some((None, Some("By the way".into())))
        );
        assert_eq!(asking(two(None), Running), None);
        // In another person's chat an approval stays theirs, and a question waits for their computer.
        let theirs = |state: &str| {
            let mut topic = topic.clone();
            topic["shared"] = json!({"by": "Ana", "state": state});
            topic
        };
        let port = || vec![question("1", "Which port?", false)];
        let text = |text: &str| Some((None, Some(text.into())));
        assert_eq!(
            of(theirs("linked"), port(), Question),
            found("1", "Which port?")
        );
        assert_eq!(
            of(theirs("unreachable"), port(), Question),
            text("Which port?")
        );
        assert_eq!(
            of(
                theirs("linked"),
                vec![approval("1", "git push", None)],
                Approval
            ),
            text("Wants to run git push")
        );
    }

    #[test]
    fn snippets_match_the_fixture() {
        let cases: Value =
            serde_json::from_str(include_str!("../../../fixtures/kit/search.json")).unwrap();
        for case in cases["snippets"].as_array().unwrap() {
            let said = snippet(
                case["text"].as_str().unwrap(),
                case["query"].as_str().unwrap(),
            );
            assert_eq!(said, case["snippet"].as_str().unwrap(), "{case}");
        }
    }

    #[test]
    fn the_matcher_finds_what_foundation_finds() {
        let grid: Value =
            serde_json::from_str(include_str!("../../../fixtures/kit/search.json")).unwrap();
        let texts: Vec<&str> = grid["texts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap())
            .collect();
        for query in grid["queries"].as_array().unwrap() {
            let matcher = fold::Matcher::new(query["query"].as_str().unwrap());
            for (text, found) in texts.iter().zip(query["found"].as_array().unwrap()) {
                assert_eq!(
                    matcher.matches(text),
                    found.as_bool().unwrap(),
                    "{query} in {text}"
                );
            }
        }
    }

    #[test]
    fn link_labels_keep_the_label() {
        assert_eq!(
            link_labels("see [the docs](https://x.y/a) and ![pic](p.png)."),
            "see the docs and pic."
        );
        assert_eq!(link_labels("a [b] (c) [d](e f)"), "a [b] (c) [d](e f)");
        assert_eq!(link_labels("[a [b](c)"), "a [b");
    }
}
