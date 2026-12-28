//! Command mode, per connection: the device talks with the Master aloud. Its
//! sends to the Master carry the command marker, and it gets no pushes or
//! alert sounds for other chats; the worker's command feed tells the Master
//! of them instead.
use super::*;

/// How much of an agent's title the marker quotes.
const TITLE_CHARS: usize = 80;
/// How the command marker starts.
const MARKER_LEAD: &str = vendetta_protocol::prompt_lines::COMMAND_MODE;

/// A prompt without the command marker line it starts with and the command
/// feed's notice it ends with, as the chat shows the owner's words.
pub(crate) fn without_marker(prompt: &str) -> &str {
    let words = match prompt.split_once('\n') {
        Some((first, rest)) if first.starts_with(MARKER_LEAD) && first.ends_with(']') => rest,
        _ => return prompt,
    };
    let notice = format!(
        "\n\n{}",
        vendetta_protocol::rpc::agents::COMMAND_FEED_PENDING
    );
    words.rfind(&notice).map_or(words, |at| &words[..at])
}

impl State {
    /// Connection `connection` enters command mode looking at the agent
    /// whose chat's `fleet_key` is `looking_at`, or its `conversation`
    /// without one, or leaves it.
    pub(crate) fn set_command(&mut self, connection: u64, on: bool, looking_at: Option<String>) {
        if on {
            self.command.insert(connection, looking_at);
        } else {
            self.command.remove(&connection);
        }
        self.command_changed.ring();
    }

    /// Whether a chat is the Master's: its own, or the root chat, whose
    /// messages go to it.
    pub(crate) fn master_chat(&self, topic: Option<&str>) -> bool {
        match topic {
            None => true,
            Some(id) => self.has_master && self.masters.contains(id) && self.topic(id).is_some(),
        }
    }

    /// The paired devices in command mode now.
    pub(crate) fn command_devices(&self) -> std::collections::BTreeSet<String> {
        self.command
            .keys()
            .filter_map(|connection| self.devices.get(connection).cloned())
            .collect()
    }

    /// Whether connection `connection` is in command mode.
    pub(crate) fn in_command(&self, connection: u64) -> bool {
        self.command.contains_key(&connection)
    }

    /// The marker line a send from `connection` to `topic` starts with: only
    /// in command mode, to the Master's chat.
    pub(crate) fn command_marker(&self, connection: u64, topic: Option<&str>) -> Option<String> {
        let looking_at = self.command.get(&connection)?;
        if !self.master_chat(topic) {
            return None;
        }
        let mut marker = format!("{MARKER_LEAD}the owner hears your reply aloud.");
        if let Some(hash) = looking_at {
            let chat = self
                .chat_with_fleet_key(hash)
                .or_else(|| self.linked_chat(hash, None));
            let title = chat
                .and_then(|chat| self.topic(chat))
                .map(|meta| self.wire_topic(meta).title)
                .unwrap_or_default();
            let (link, place) = chat
                .and_then(|chat| self.named_for(chat))
                .unwrap_or_else(|| (hash.clone(), String::new()));
            marker.push_str(&format!(
                " Looking at {} ({}){place}.",
                quoted(&title, "Untitled"),
                vendetta_protocol::reference::link(&link, None)
            ));
        }
        marker.push(']');
        Some(marker)
    }

    /// The hash that names `chat`'s conversation to the Master: the one every
    /// link has, unless the session has a copy in another place. Then it is the
    /// chat's `fleet_key`, with the place in words, so the Master acts on this
    /// copy.
    fn named_for(&self, chat: &str) -> Option<(String, String)> {
        use vendetta_protocol::reference;
        let hash = reference::conversation_hash(self.conversation_keys.get(chat)?);
        let copied = self
            .links
            .get(&hash)
            .into_iter()
            .flatten()
            .any(|other| other != chat && self.topic(other).is_some() && !self.hidden(other));
        if !copied {
            return Some((hash, String::new()));
        }
        let shown = self.wire_topic(self.topic(chat)?);
        let mut place = match (&shown.sandbox, &shown.shared) {
            (Some(sandbox), _) => format!(" in sandbox {}", quoted(&sandbox.name, "")),
            (None, Some(shared)) => format!(" shared by {}", quoted(&shared.by, "")),
            (None, None) => " in no sandbox".to_owned(),
        };
        if let Some(worker) = &shown.worker {
            place.push_str(&format!(" on worker {}", quoted(&worker.name, "")));
        }
        Some((self.topic_fleet_key(chat)?, format!(", the copy{place}")))
    }
}

/// Whether `value` is a conversation hash, as `looking_at` names one.
pub(crate) fn is_hash(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A name in a marker, quoted as one short line: `none` when it has no words.
fn quoted(name: &str, none: &str) -> String {
    let name = one_line(name, TITLE_CHARS);
    serde_json::to_string(if name.is_empty() { none } else { &name }).unwrap_or_default()
}

/// One line of an agent's title, without control characters, at most `limit`.
fn one_line(text: &str, limit: usize) -> String {
    let flat: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    flat.chars().take(limit).collect()
}

/// An event as a device in command mode gets it: a `message` or `edit` of
/// a chat other than the Master's loses its `alert`, so it plays no sound.
/// `None` when it is sent as it is.
pub(crate) fn without_alert(
    event: &str,
    master_chat: impl Fn(Option<&str>) -> bool,
) -> Option<String> {
    if !event.contains("\"alert\"") {
        return None;
    }
    let mut value: Value = serde_json::from_str(event).ok()?;
    let mut changed = false;
    let mut quiet = |frame: &mut Value| {
        if !matches!(frame["type"].as_str(), Some("message" | "edit")) {
            return;
        }
        let message = &mut frame["message"];
        if message.get("alert").is_some_and(|alert| !alert.is_null())
            && !master_chat(message["topic"].as_str())
            && let Some(fields) = message.as_object_mut()
        {
            fields.remove("alert");
            changed = true;
        }
    };
    if value["type"] == "events" {
        for frame in value["events"].as_array_mut().into_iter().flatten() {
            quiet(frame);
        }
    } else {
        quiet(&mut value);
    }
    changed.then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_device_loses_other_chats_alert_sounds_but_keeps_the_masters() {
        let master = |topic: Option<&str>| topic.is_none() || topic == Some("m");
        let other = json!({"type":"message","seq":3,"message":{"id":"1","topic":"t","alert":"ping","text":"Up"}})
            .to_string();
        let quiet: Value = serde_json::from_str(&without_alert(&other, master).unwrap()).unwrap();
        assert!(quiet["message"].get("alert").is_none());
        assert_eq!(quiet["message"]["text"], "Up");
        let mine =
            json!({"type":"edit","message":{"id":"1","topic":"m","alert":"ping"}}).to_string();
        assert!(without_alert(&mine, master).is_none());
        let root = json!({"type":"message","message":{"id":"1","alert":"bell"}}).to_string();
        assert!(without_alert(&root, master).is_none());
        let batch = json!({"type":"events","events":[
            {"type":"message","message":{"id":"1","topic":"t","alert":"ping"}},
            {"type":"message","message":{"id":"2","topic":"m","alert":"ping"}}
        ]})
        .to_string();
        let quiet: Value = serde_json::from_str(&without_alert(&batch, master).unwrap()).unwrap();
        assert!(quiet["events"][0]["message"].get("alert").is_none());
        assert_eq!(quiet["events"][1]["message"]["alert"], "ping");
        let plain = json!({"type":"message","message":{"id":"1","topic":"t"}}).to_string();
        assert!(without_alert(&plain, master).is_none());
    }

    #[test]
    fn the_chat_shows_a_marked_prompt_without_its_marker() {
        let marker = "[Vendetta command mode: the owner hears your reply aloud.]";
        assert_eq!(
            without_marker(&format!("{marker}\nTell it to go")),
            "Tell it to go"
        );
        assert_eq!(
            without_marker("[Vendetta is great]\nhi"),
            "[Vendetta is great]\nhi"
        );
        assert_eq!(without_marker(marker), marker);
        let pending = vendetta_protocol::rpc::agents::COMMAND_FEED_PENDING;
        assert_eq!(
            without_marker(&format!(
                "{marker}\nWhat's new?\n\n{pending}\n\n- \"Fix\" exited."
            )),
            "What's new?"
        );
        assert_eq!(
            without_marker(&format!("Plain\n\n{pending}")),
            format!("Plain\n\n{pending}")
        );
    }

    #[test]
    fn looking_at_takes_only_a_conversation_hash() {
        assert!(is_hash("0123456789abcdef0123456789ABCDEF"));
        assert!(!is_hash("0123456789abcdef"));
        assert!(!is_hash("0123456789abcdef0123456789abcdeg"));
    }
}
