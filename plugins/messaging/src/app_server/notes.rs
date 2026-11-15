//! Notes between the people of a shared chat from the app (docs/app-protocol.md,
//! "Notes between people"): `people` lists who else sees a chat, for the
//! composer's `@`; `add` writes a note through this person's own worker, which
//! passes it to the sharer's. A note never reaches the agent.

use super::{CALL_TIMEOUT, Shared, chat_binding, client, spawn_request};
use crate::app_wire as wire;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::sync::Arc;

/// One `notes` request.
pub(super) fn request(
    shared: &Arc<Shared>,
    connection: u64,
    request: String,
    value: &Value,
) -> Result<()> {
    let action = value["action"].as_str().unwrap_or_default().to_owned();
    let args = &value["args"];
    let topic = args["topic"].as_str().context("Missing chat")?;
    let conversation = chat_binding(shared, topic)
        .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
        .context("not_shared: only a shared chat has notes between people")?;
    let call = match action.as_str() {
        "people" => ("chat_people", json!({"conversation_key": conversation})),
        "add" => {
            let mentions = match &args["mentions"] {
                Value::Array(names) if names.iter().all(Value::is_string) => names.clone(),
                _ => bail!("Missing mentions"),
            };
            (
                "add_person_note",
                json!({"conversation_key": conversation,
                    "text": args["text"].as_str().context("Missing text")?,
                    "mentions": mentions}),
            )
        }
        _ => bail!("Unknown notes action"),
    };
    let topic = topic.to_owned();
    spawn_request(
        shared,
        connection,
        "notes",
        request,
        action,
        move |worker| {
            let client = client(worker)?;
            let value = client.call_timeout(call.0, call.1, CALL_TIMEOUT)?;
            if call.0 != "chat_people" {
                return Ok(json!({"topic": topic}));
            }
            let me = client.call_timeout("people", json!({}), CALL_TIMEOUT)?["me"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let people: Vec<wire::NotePerson> =
                serde_json::from_value::<Vec<wire::NotePerson>>(value["people"].clone())
                    .context("Invalid people")?
                    .into_iter()
                    .filter(|person| {
                        person.name != me
                            && muxscope_protocol::valid_person_name(&person.name)
                            && muxscope_protocol::sharing::valid_display_name(&person.display_name)
                    })
                    .collect();
            Ok(json!({"topic": topic, "people": people}))
        },
    )
}
