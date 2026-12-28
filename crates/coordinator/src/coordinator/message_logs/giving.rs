//! Gives the copy of a conversation to the computer it moves to, to go on there, while that move
//! goes on (`homes.rs`) and to no other: how whole it is, and its files as they are stored. The
//! caller names the conversation alone. Which workers may ask at all is said in `policy.rs`,
//! before any call comes here.

use super::{MessageLogs, read, reading::known};
use crate::coordinator::serve::Coordinator;
use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use vendetta_message_log::{Chat, Error, Owner, Whole};
use vendetta_protocol::{logged_identity, rpc::homes::CHAT_MOVED};

/// The packed bytes of one answer.
const MOST: usize = 512 * 1024;

#[derive(Deserialize)]
struct Of {
    conversation: String,
    /// Asked of what is in the folder the chat shares with its project's others.
    folder: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    from: u64,
}

impl MessageLogs {
    /// How whole `worker`'s copy of a conversation is; none where it has none.
    pub(in crate::coordinator) fn whole_of(
        &self,
        worker: &str,
        conversation: &str,
    ) -> Result<Option<Whole>> {
        let Some(chat) = self.chat_of(worker, conversation)? else {
            return Ok(None);
        };
        match self.with(worker, |copied| copied.whole(&chat)) {
            Err(Error::NoChat | Error::Gone) => Ok(None),
            whole => Ok(Some(whole?)),
        }
    }

    /// What the copy says of a conversation itself; none where it has none.
    pub(in crate::coordinator) fn chat(
        &self,
        worker: &str,
        conversation: &str,
    ) -> Result<Option<Chat>> {
        let Some(chat) = self.chat_of(worker, conversation)? else {
            return Ok(None);
        };
        match self.with(worker, |copied| copied.chat(&chat)) {
            Err(Error::NoChat | Error::Gone) => Ok(None),
            chat => Ok(Some(chat?)),
        }
    }

    fn chat_of(&self, worker: &str, conversation: &str) -> Result<Option<String>> {
        known(self, worker)?;
        let (harness, session) =
            logged_identity(conversation).context("It names no conversation")?;
        Ok(self.with(worker, |copied| copied.chat_of(harness, session))?)
    }
}

/// A call of worker `id`.
pub(super) fn answer(
    coordinator: &Coordinator,
    id: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    let logs = &coordinator.message_logs;
    let Of {
        conversation,
        folder,
        name,
        from,
    } = read(params, method)?;
    let worker = (coordinator.homes.source(&conversation, id))
        .with_context(|| format!("{CHAT_MOVED}: The chat is not moving to this computer"))?;
    if method == "log_copy_of" {
        return Ok(json!({ "copy": logs.whole_of(&worker, &conversation)? }));
    }
    let Some(chat) = logs.chat_of(&worker, &conversation)? else {
        return Ok(json!({ "pieces": null }));
    };
    let owner = Owner {
        chat: &chat,
        folder: folder.as_deref(),
    };
    if method == "log_copy_pieces" {
        let pieces = logs.with(&worker, |copied| copied.session_pieces(owner, &name))?;
        return Ok(json!({ "pieces": pieces }));
    }
    let part = logs.with(&worker, |copied| {
        match copied.session_part(owner, &name, from, MOST) {
            // Written anew since, or gone: it is asked of again.
            Err(Error::NotNext | Error::NoRow) => Ok(None),
            part => part.map(Some),
        }
    })?;
    Ok(part.map_or(
        json!({ "pieces": null }),
        |part| json!({"pieces": part.pieces, "data": STANDARD.encode(part.packed)}),
    ))
}
