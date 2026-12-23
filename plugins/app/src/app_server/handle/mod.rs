//! A device's requests: each frame read and answered, and calls to the
//! worker run off the session's thread within bounds.
use super::*;

mod calls;
mod commands;
mod requests;

pub(super) use calls::{
    Busy, Calls, ToolReads, cancel_timer, explain, spawn_narration, spawn_reply, spawn_request,
    spawn_request_as, spawn_tool_detail,
};

/// The most chats one `read` marks.
pub(super) const MAX_READS: usize = 2000;
/// A queued reply the session replaces with the running turns' held live edits when it sends.
pub(super) const HELD_EDITS: &str = "held_edits";

/// What a queued reply sends, read under the lock its connection's waiting events are taken
/// under and sent after them: it neither holds what an event still to come reports as new, nor
/// undoes a later change.
pub(super) fn when_sent(state: &crate::app::State, connection: u64, payload: Value) -> Vec<Value> {
    match payload["type"].as_str() {
        // Only while the connection still has them on.
        Some(HELD_EDITS) if state.live_diffs(connection) => state.held_edit_frames(),
        Some(HELD_EDITS) => Vec::new(),
        // An `older` request, replaced by its page.
        Some("older") => serde_json::from_value(payload)
            .map(|request| state.older(request))
            .into_iter()
            .collect(),
        _ => vec![payload],
    }
}

/// Input for a chat another worker of the fleet runs, sent directly to this
/// one: read-only here (docs/app-protocol.md, "Workers").
pub(super) const ELSEWHERE: &str = "This chat's worker can't be reached from here.";

/// Refuses input for `topic` when it is another worker's chat on this
/// worker's own app; the coordinator's app reaches every worker.
fn refuse_elsewhere(shared: &Shared, topic: &str) -> Result<()> {
    if !super::coordinator::own_app() && shared.hub.lock().elsewhere(topic) {
        bail!("worker_unreachable: {ELSEWHERE}");
    }
    Ok(())
}

/// As [`refuse_elsewhere`], for a conversation named by its key, as a
/// history entry is: another worker's is wrapped with its id.
fn refuse_elsewhere_key(shared: &Shared, key: &str) -> Result<()> {
    if super::coordinator::own_app() {
        return Ok(());
    }
    let own = shared.hub.lock().worker_id.clone();
    if let (Some(own), Some((worker, _))) = (own, vendetta_protocol::worker_identity(key))
        && worker != own
    {
        bail!("worker_unreachable: {ELSEWHERE}");
    }
    Ok(())
}

/// The chats an `agents` request that changes something names: `topic`,
/// `topics`, `manager`, `members`, and `managers`.
fn named_chats(args: &Value) -> Vec<&str> {
    let mut chats: Vec<&str> = ["topic", "manager"]
        .into_iter()
        .filter_map(|field| args[field].as_str())
        .collect();
    for field in ["topics", "members", "managers"] {
        if let Some(list) = args[field].as_array() {
            chats.extend(list.iter().filter_map(Value::as_str));
        }
    }
    chats
}

/// A request's short ID: a string of 1 to 64 bytes.
fn short_field<'a>(value: Option<&'a str>, missing: &'static str) -> Result<&'a str> {
    value
        .filter(|id| !id.is_empty() && id.len() <= 64)
        .context(missing)
}

/// A request frame read as its wire type, refused as `what`.
pub(super) fn read_frame<T: serde::de::DeserializeOwned>(
    value: &Value,
    what: &'static str,
) -> Result<T> {
    serde_json::from_value(value.clone()).context(what)
}

/// The most a `transcribe` recording holds, and how much of it is heard.
const TRANSCRIBE_BYTES: usize = 1024 * 1024;
const TRANSCRIBE_SECONDS: u32 = 30;

pub(super) fn handle(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    value: &Value,
) -> Option<Value> {
    let kind = value["type"].as_str().unwrap_or_default();
    let result = (|| -> Result<Option<Value>> {
        match kind {
            "ping" => Ok(Some(wire::tagged("pong", &wire::Bare {}))),
            // A client's copy a `progress` event did not apply to.
            "get_message" => requests::handle_get_message(shared, value),
            "older" => requests::handle_older(shared, connection, value),
            "tool_detail" => requests::handle_tool_detail(shared, connection, value),
            "retry_history" => requests::handle_retry_history(shared, value),
            "send" => requests::handle_send(shared, connection, device, value),
            "upload_start" | "upload_chunk" => requests::handle_upload(shared, device, kind, value),
            "upload_cancel" => {
                let cancel: wire::UploadCancel = read_frame(value, "Invalid upload")?;
                shared.uploads().cancel(device, &cancel.upload);
                Ok(None)
            }
            "press" => requests::handle_press(shared, connection, device, value),
            "read" => requests::handle_read(shared, value),
            "fetch" => requests::handle_fetch(shared, value),
            "media" => requests::handle_media(shared, device, value),
            // The worker hears of it from the command mode thread.
            "command" => requests::handle_command(shared, connection, value),
            "live_diffs" => requests::handle_live_diffs(shared, connection, value),
            "presence" => {
                let presence: wire::Presence = read_frame(value, "Invalid presence")?;
                shared.hub.lock().set_foreground(
                    connection,
                    presence.foreground == Some(true),
                    presence.topic,
                );
                Ok(None)
            }
            "push_token" => requests::handle_push_token(shared, device, value),
            "live" => requests::handle_live(shared, device, value),
            "web_push_subscribe" => requests::handle_web_push_subscribe(shared, device, value),
            "web_push_unsubscribe" => requests::handle_web_push_unsubscribe(shared, device),
            "tasks" => Ok(Some(wire::tagged("tasks", &tasks(shared)))),
            "voice_start" | "voice_focus" | "voice_provider" | "voice_stop" => {
                handle_voice(shared, connection, kind, value)
            }
            "narrate" => requests::handle_narrate(shared, connection, value),
            // Words only: no agent, chat, or store gets the recording or its text.
            "transcribe" => requests::handle_transcribe(shared, connection, value),
            "queue" => requests::handle_queue(shared, device, value),
            "timer" => {
                cancel_timer(shared, connection, read_frame(value, "Invalid timer")?)?;
                Ok(None)
            }
            "page" => requests::handle_page(shared, connection, value),
            "ui_open" => {
                ui::open(
                    shared,
                    connection,
                    read_frame(value, "Invalid page request")?,
                )?;
                Ok(None)
            }
            "ui_close" => {
                ui::close(
                    shared,
                    connection,
                    read_frame(value, "Invalid page request")?,
                )?;
                Ok(None)
            }
            "ui_keys" => {
                ui::keys(shared, connection, read_frame(value, "Invalid keys")?)?;
                Ok(None)
            }
            "ui_action" => {
                ui::action(shared, connection, read_frame(value, "Invalid action")?)?;
                Ok(None)
            }
            "projects" => {
                let frame: wire::ActionRequest = read_frame(value, "Invalid request")?;
                let request =
                    short_field(frame.request.as_deref(), "Missing request ID")?.to_owned();
                people::request(shared, connection, request, frame)?;
                Ok(None)
            }
            "notes" => {
                let frame: wire::NotesRequest = read_frame(value, "Invalid request")?;
                let request =
                    short_field(frame.request.as_deref(), "Missing request ID")?.to_owned();
                notes::request(shared, connection, request, frame)?;
                Ok(None)
            }
            "schedule" | "task" | "agents" => {
                requests::handle_action(shared, connection, device, kind, value)
            }
            _ => bail!("Unsupported request"),
        }
    })();
    match result {
        Ok(reply) => reply,
        // Busy ran nothing, so a client may ask again; any other refusal is final.
        Err(error) => {
            let (reason, message) = explain(&error);
            Some(wire::tagged(
                "error",
                &wire::ErrorFrame {
                    code: if error.is::<Busy>() {
                        wire::ErrorCode::Busy
                    } else {
                        wire::ErrorCode::Request
                    },
                    request: Some(kind.to_owned()),
                    // As sent, though the frame may not read as its type.
                    id: Some(value["request"].clone()),
                    reason,
                    message,
                },
            ))
        }
    }
}

#[cfg(test)]
mod schema_tests {
    /// The app protocol's schema lists every request `handle` answers, and
    /// only those, with `pair` and `hello`, which open a connection.
    #[test]
    fn the_schema_lists_every_request() {
        let source = include_str!("mod.rs");
        let start = source.find("match kind {").unwrap();
        let mut handled = vec!["pair".to_owned(), "hello".to_owned()];
        for line in source[start..].lines().skip(1) {
            if line.starts_with("        }") {
                break;
            }
            if let Some(arm) = line.strip_prefix("            ") {
                let head = arm.split("=>").next().unwrap_or_default();
                if head.starts_with('"') {
                    handled.extend(head.split('"').skip(1).step_by(2).map(str::to_owned));
                }
            }
        }
        handled.sort();
        let mut listed: Vec<String> = vendetta_app_wire::schema::REQUESTS
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        listed.sort();
        assert_eq!(handled, listed, "vendetta_app_wire::schema::REQUESTS");
    }
}
