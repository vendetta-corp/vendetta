//! Gives the copy of a conversation to another of the owner's own computers, on which it is to go on:
//! how whole it is, and its files as they are stored. Which workers may ask is said in `policy.rs`,
//! before any call comes here.

use super::{MessageLogs, Session, read, reading::known};
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use vendetta_message_log::Error;

/// The packed bytes of one answer.
const MOST: usize = 512 * 1024;

#[derive(Deserialize)]
struct Of {
    /// Whose copy.
    worker: String,
    #[serde(flatten)]
    of: Session,
    #[serde(default)]
    name: String,
    #[serde(default)]
    from: u64,
}

pub(super) fn answer(logs: &MessageLogs, method: &str, params: Value) -> Result<Value> {
    let Of {
        worker,
        of,
        name,
        from,
    } = read(params, method)?;
    known(logs, &worker)?;
    Ok(match method {
        "log_copy_of" => {
            let whole = match logs.with(&worker, |copied| copied.whole(&of.chat)) {
                Err(Error::NoChat | Error::Gone) => None,
                whole => Some(whole?),
            };
            json!({ "copy": whole })
        }
        "log_copy_pieces" => {
            let pieces = logs.with(&worker, |copied| copied.session_pieces(of.owner(), &name))?;
            json!({ "pieces": pieces })
        }
        _ => {
            let part = logs.with(&worker, |copied| {
                match copied.session_part(of.owner(), &name, from, MOST) {
                    // Written anew since, or gone: it is asked of again.
                    Err(Error::NotNext | Error::NoRow) => Ok(None),
                    part => part.map(Some),
                }
            })?;
            part.map_or(
                json!({ "pieces": null }),
                |part| json!({"pieces": part.pieces, "data": STANDARD.encode(part.packed)}),
            )
        }
    })
}
