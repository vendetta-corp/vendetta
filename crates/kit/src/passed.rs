//! What a frame that carries no chat state asks of the app, read once for
//! both apps: a refusal, a toast, a blob, a request's result, a narration's
//! audio, a registration. Lists the app parses itself (tasks) keep their
//! event's index.
use crate::chat::{Effect, RequestResult};
use serde::Deserialize;
use serde_json::{Value, json};
use vendetta_app_wire as wire;

fn text(frame: &Value, field: &str) -> Option<String> {
    frame.get(field)?.as_str().map(str::to_owned)
}

/// What a frame tells the owner in its `field`, without a cut link's code.
fn said(frame: &Value, field: &str) -> Option<String> {
    text(frame, field).map(|text| crate::agent_toasts::without_cut_code(&text))
}

fn flag(frame: &Value, field: &str) -> bool {
    frame.get(field).and_then(Value::as_bool) == Some(true)
}

/// A refusal the wire names, by its code; none for any other.
fn refusal(frame: &Value) -> Option<String> {
    let reason = frame.get("reason")?;
    wire::Refusal::deserialize(reason).ok()?;
    reason.as_str().map(str::to_owned)
}

/// `effects` with each passed frame of `frame` read: the event at its index
/// of a batch, else the frame itself.
pub fn expand(effects: Vec<Effect>, frame: &Value) -> Vec<Effect> {
    effects
        .into_iter()
        .flat_map(|effect| match effect {
            Effect::Pass(index) => {
                let event = match index {
                    Some(i) => frame
                        .get("events")
                        .and_then(|e| e.get(i))
                        .unwrap_or(&Value::Null),
                    None => frame,
                };
                read(
                    event.get("type").and_then(Value::as_str).unwrap_or(""),
                    event,
                    index,
                )
            }
            other => vec![other],
        })
        .collect()
}

/// The effects of `frame`, of type `kind`, the event at `index` of a batch or the frame.
pub fn read(kind: &str, frame: &Value, index: Option<usize>) -> Vec<Effect> {
    match kind {
        "error" => {
            let code = text(frame, "code").unwrap_or_else(|| "error".to_owned());
            let message = said(frame, "message").unwrap_or_else(|| "Request failed".to_owned());
            match (code.as_str(), text(frame, "id")) {
                // Refused before it ran: certainly not applied.
                ("request" | "busy", Some(request)) => vec![Effect::Result(RequestResult {
                    request,
                    ok: false,
                    message: Some(message),
                    uncertain: false,
                    busy: code == "busy",
                    reason: None,
                    value: Value::Null,
                })],
                ("request", None) => vec![Effect::RequestFailed {
                    request: text(frame, "request").unwrap_or_default(),
                    message,
                }],
                _ => vec![Effect::Rejected { code, message }],
            }
        }
        // A warning: the press it answers did nothing, or its outcome is unknown.
        "toast" => said(frame, "text")
            .map(|text| Effect::Toast {
                text,
                warning: flag(frame, "warning"),
            })
            .into_iter()
            .collect(),
        "blob" => match (text(frame, "blob"), text(frame, "data")) {
            (Some(id), Some(data)) => vec![Effect::Blob {
                id,
                mime: text(frame, "mime").unwrap_or_else(|| "application/octet-stream".to_owned()),
                data,
                file_name: text(frame, "file_name"),
            }],
            _ => vec![],
        },
        "tasks" => vec![Effect::Tasks(index)],
        "projects" => vec![Effect::Projects],
        "narration_part" => {
            let part = frame.get("index").and_then(Value::as_f64);
            match (text(frame, "request"), part, text(frame, "data")) {
                (Some(request), Some(part), Some(data)) => vec![Effect::NarrationPart {
                    request,
                    index: part as u32,
                    mime: text(frame, "mime").unwrap_or_else(|| "audio/mpeg".to_owned()),
                    data,
                    // The server's estimate of the whole reading's seconds at 1×.
                    length: frame
                        .get("length")
                        .and_then(Value::as_f64)
                        .filter(|l| *l > 0.0),
                }],
                _ => vec![],
            }
        }
        "push_registered" => vec![Effect::PushRegistered],
        "web_push_registered" => vec![Effect::WebPushRegistered],
        "web_push_unregistered" => vec![Effect::WebPushUnregistered],
        kind if kind.ends_with("_result") => result(kind, frame).into_iter().collect(),
        _ => vec![Effect::Pass(index)],
    }
}

fn result(kind: &str, frame: &Value) -> Option<Effect> {
    let request = text(frame, "request")?;
    // A queue change, a media grant and a tool call's detail answer whole: the
    // app reads the frame (a call that can no longer be read has no `detail`).
    let ok =
        matches!(kind, "queue_result" | "media_result" | "tool_detail_result") || flag(frame, "ok");
    let whole = matches!(
        kind,
        "narration_result"
            | "queue_result"
            | "media_result"
            | "tool_detail_result"
            | "transcribe_result"
    );
    let value = if whole {
        let mut frame = frame.clone();
        if let Some(message) = said(&frame, "message") {
            frame["message"] = message.into();
        }
        frame
    } else if kind == "page_result" {
        // A page's saved state, or a pin; absent when nothing was saved.
        frame.get("data").cloned().unwrap_or(Value::Null)
    } else {
        frame.get("value").cloned().unwrap_or(Value::Null)
    };
    // A sandbox refusal never reached the sandbox: certainly not applied.
    let reason = if ok { None } else { refusal(frame) };
    Some(Effect::Result(RequestResult {
        request,
        ok,
        message: (!ok)
            .then(|| said(frame, "message").unwrap_or_else(|| "Request failed".to_owned())),
        uncertain: reason.is_none() && flag(frame, "uncertain"),
        busy: false,
        reason,
        value,
    }))
}

/// An effect as the web client reads it: `{kind, …}` with camelCase fields.
pub fn json_of(e: Effect) -> Value {
    match e {
        Effect::Pass(index) => json!({ "kind": "pass", "index": index }),
        Effect::ProjectFiles(index) => json!({ "kind": "project_files", "index": index }),
        Effect::Tasks(index) => json!({ "kind": "tasks", "index": index }),
        Effect::Paired { device, token } => {
            json!({ "kind": "paired", "device": device, "token": token })
        }
        Effect::Connected => json!({ "kind": "connected" }),
        Effect::Resynced => json!({ "kind": "resynced" }),
        Effect::Sent { client_id, id } => {
            json!({ "kind": "sent", "clientId": client_id, "id": id })
        }
        Effect::SendFailed {
            client_id,
            message,
            reason,
        } => {
            let mut effect =
                json!({ "kind": "send_failed", "clientId": client_id, "message": message });
            if let Some(reason) = reason {
                effect["reason"] = json!(reason);
            }
            effect
        }
        Effect::Incoming { topic, id } => json!({ "kind": "incoming", "topic": topic, "id": id }),
        Effect::Alerted { topic, id } => json!({ "kind": "alerted", "topic": topic, "id": id }),
        Effect::GetMessage { topic, id } => {
            json!({ "kind": "get_message", "topic": topic, "id": id })
        }
        Effect::Older { topic, before } => json!({ "kind": "older", "topic": topic, "id": before }),
        Effect::Unshared { topic, project, by } => {
            json!({ "kind": "unshared", "topic": topic, "project": project, "by": by })
        }
        Effect::Rejected { code, message } => {
            json!({ "kind": "rejected", "code": code, "message": message })
        }
        Effect::Toast { text, warning } => {
            json!({ "kind": "toast", "text": text, "warning": warning })
        }
        Effect::Blob {
            id,
            mime,
            data,
            file_name,
        } => {
            json!({ "kind": "blob", "id": id, "mime": mime, "data": data, "fileName": file_name })
        }
        Effect::RequestFailed { request, message } => {
            json!({ "kind": "request_failed", "request": request, "message": message })
        }
        Effect::Result(r) => json!({
            "kind": "result", "request": r.request, "ok": r.ok, "message": r.message,
            "uncertain": r.uncertain, "busy": r.busy, "reason": r.reason, "value": r.value,
        }),
        Effect::NarrationPart {
            request,
            index,
            mime,
            data,
            length,
        } => json!({
            "kind": "narration_part", "request": request, "index": index, "mime": mime, "data": data, "length": length,
        }),
        Effect::PushRegistered => json!({ "kind": "push_registered" }),
        Effect::WebPushRegistered => json!({ "kind": "web_push_registered" }),
        Effect::WebPushUnregistered => json!({ "kind": "web_push_unregistered" }),
        Effect::Projects => json!({ "kind": "projects" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every case in `fixtures/kit/passed.json`: a frame, and the effects it
    /// asks of the app as `crates/kit/src/wasm_chat.rs` gives them to the web.
    #[test]
    fn the_message_logs_answer_reaches_who_asked() {
        let frame = json!({
            "type": "log_result", "request": "r1", "action": "page", "ok": true,
            "value": { "rows": [] },
        });
        let effects = expand(crate::chat::Chat::new().apply(&frame), &frame);
        let [Effect::Result(answer)] = &effects[..] else {
            panic!("{effects:?}");
        };
        assert!(answer.ok && answer.request == "r1");
        assert_eq!(answer.value, json!({ "rows": [] }));
    }

    #[test]
    fn every_case_reads_its_effects() {
        let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/kit/passed.json");
        let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut wrong = Vec::new();
        for case in fixture["cases"].as_array().unwrap() {
            let frame = &case["frame"];
            let kind = frame["type"].as_str().unwrap();
            let got: Vec<Value> = read(kind, frame, None).into_iter().map(json_of).collect();
            if Value::from(got.clone()) != case["effects"] {
                wrong.push(format!(
                    "{}\n  want: {}\n  got:  {}",
                    case["name"],
                    case["effects"],
                    Value::from(got)
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} cases differ:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }
}
