//! Notes between the people of a shared chat from the app (docs/app-protocol.md,
//! "Notes between people"): `people` lists who else sees a chat, for the
//! composer's `@`; `add` writes a note through this person's own worker, which
//! passes it to the sharer's. A note never reaches the agent.

use super::{CALL_TIMEOUT, Lane, Shared, chat_binding, client, spawn_request};
use crate::app_wire as wire;
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::sync::Arc;

/// One `notes` request.
pub(super) fn request(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    request: String,
    frame: wire::NotesRequest,
) -> Result<()> {
    let action = frame.action.unwrap_or_default();
    let args = frame.args;
    let topic = args.topic.as_deref().context("Missing chat")?;
    let conversation = chat_binding(shared, topic)
        .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
        .context("not_shared: only a shared chat has notes between people")?;
    let call = match action.as_str() {
        "people" => ("chat_people", json!({"conversation_key": conversation})),
        "add" => {
            let mentions = args.mentions.as_ref().context("Missing mentions")?;
            (
                "add_person_note",
                json!({"conversation_key": conversation,
                    "text": args.text.as_deref().context("Missing text")?,
                    "mentions": mentions}),
            )
        }
        _ => bail!("Unknown notes action"),
    };
    let topic = topic.to_owned();
    spawn_request(
        shared,
        connection,
        (call.0 != "chat_people").then(|| Lane::of(device)),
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
                            && vendetta_protocol::valid_person_name(&person.name)
                            && vendetta_protocol::sharing::valid_display_name(&person.display_name)
                    })
                    .collect();
            Ok(json!({"topic": topic, "people": people}))
        },
    )
}
