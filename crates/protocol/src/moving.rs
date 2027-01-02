//! A run-once plugin's state files on their way to another computer: keys and
//! prompt ids say their computer as they leave it ([`crate::computers`]), and
//! are the next one's own as they arrive there. Every file is JSON: a state
//! file, or the chat router's cursors file beside one.

use crate::{computers, prompt_worker, worker_prompt};
use anyhow::{Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// A state file as it leaves computer `me`.
pub fn leaving(me: &str, raw: &[u8]) -> Result<Vec<u8>> {
    let mut value = parse(raw)?;
    named(me, &mut value);
    Ok(serde_json::to_vec(&value)?)
}

/// A file as it arrives on computer `me`.
pub fn arriving(me: &str, raw: &[u8]) -> Result<Vec<u8>> {
    let mut value = parse(raw)?;
    computers::plain(me, &mut value);
    prompts(&mut value, &mut |id| {
        prompt_worker(id)
            .filter(|(worker, _)| *worker == me)
            .map(|(_, own)| own.to_owned())
    });
    Ok(serde_json::to_vec(&value)?)
}

/// The cursors file beside `state` as it leaves `me`. It names the hash of the
/// state file it applies to, which the rewrite changes, so the name goes and
/// the generation alone binds the two. None when it is of another write of
/// the state file.
pub fn leaving_cursors(me: &str, state: &[u8], raw: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut value = parse(raw)?;
    let cursors = value.as_object_mut().context("A cursors file")?;
    if let Some(named) = cursors.remove("state")
        && !named.is_null()
        && named != hex(state)
    {
        return Ok(None);
    }
    named(me, &mut value);
    Ok(Some(serde_json::to_vec(&value)?))
}

fn parse(raw: &[u8]) -> Result<Value> {
    // The parser's words may quote the file.
    serde_json::from_slice(raw).map_err(|_| anyhow::anyhow!("A state file that is no JSON"))
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn named(me: &str, value: &mut Value) {
    computers::name(me, value);
    prompts(value, &mut |id| {
        (!id.is_empty() && prompt_worker(id).is_none()).then(|| worker_prompt(me, id))
    });
}

/// Changes each prompt or secret request id, which no key's form marks: the
/// chat router's receipts and secret cards, and `telegram-group`'s turns.
fn prompts(value: &mut Value, to: &mut dyn FnMut(&str) -> Option<String>) {
    let mut change = |id: Option<&mut Value>| {
        if let Some(id) = id
            && let Some(new) = id.as_str().and_then(&mut *to)
        {
            *id = new.into();
        }
    };
    for entry in list(value, "waiting") {
        change(entry.get_mut("prompt"));
    }
    for card in list(value, "secret_cards") {
        change(card.get_mut("request"));
        for other in list(card, "also") {
            change(Some(other));
        }
    }
    for unseen in list(value, "unseen") {
        if unseen["ask"] == "secret" {
            change(unseen.get_mut("id"));
        }
    }
    let turns = value.get_mut("active_turns").and_then(Value::as_object_mut);
    for turn in turns.into_iter().flat_map(|turns| turns.values_mut()) {
        if let Some(listed) = turn.get_mut("listed") {
            change(listed.get_mut("id"));
            change(
                listed
                    .get_mut("before")
                    .and_then(|before| before.get_mut("id")),
            );
        }
    }
}

fn list<'a>(value: &'a mut Value, field: &str) -> impl Iterator<Item = &'a mut Value> {
    let items = value.get_mut(field).and_then(Value::as_array_mut);
    items.into_iter().flatten()
}
