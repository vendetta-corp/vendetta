//! The owner's `group_*` calls (docs/protocol.md, "Group chats"), answered the same wherever groups
//! are kept. Who asks was checked before.

use super::staged;
use anyhow::{Result, anyhow};
use serde::de::DeserializeOwned;
use serde_json::{Value, to_value};
use std::{path::Path, time::SystemTime};
use vendetta_group_host::{Error, Groups, Home, Message};
use vendetta_protocol::rpc::{Request, group_chats::*, plugins::Done};

/// Answers one call of [`OWNERS`]. The files of messages are staged in `folder`.
pub fn answer<H: Home>(
    groups: &Groups<H>,
    folder: &Path,
    method: &str,
    params: Value,
) -> Result<Value> {
    let group = match method {
        GroupList::METHOD => {
            let GroupList {} = asked(method, params)?;
            return Ok(to_value(groups.list()?)?);
        }
        GroupDelete::METHOD => {
            let GroupDelete { group } = asked(method, params)?;
            groups.delete(&group)?;
            return Ok(to_value(Done {})?);
        }
        GroupAttach::METHOD => {
            let GroupAttach { file } = asked(method, params)?;
            return Ok(to_value(staged::stage(
                folder,
                &file,
                "group",
                SystemTime::now(),
            )?)?);
        }
        GroupSend::METHOD => return send(groups, folder, asked(method, params)?),
        GroupCreate::METHOD => {
            let new: GroupCreate = asked(method, params)?;
            groups.create(&new.group, &new.title, &new.agents)?;
            new.group
        }
        GroupAdd::METHOD => {
            let GroupAdd { group, agent, name } = asked(method, params)?;
            groups.add(&group, &GroupAgent { agent, name })?;
            group
        }
        GroupRemove::METHOD => {
            let GroupRemove { group, no } = asked(method, params)?;
            groups.remove(&group, no)?;
            group
        }
        GroupRename::METHOD => {
            let GroupRename { group, no, name } = asked(method, params)?;
            groups.rename(&group, no, &name)?;
            group
        }
        GroupInterrupt::METHOD => {
            let GroupInterrupt { group, no } = asked(method, params)?;
            groups.stop(&group, no)?;
            group
        }
        GroupAskAgain::METHOD => {
            let GroupAskAgain { group, row, no } = asked(method, params)?;
            groups.ask_again(&group, row, no)?;
            group
        }
        GroupCancelAsk::METHOD => {
            let GroupCancelAsk { group, row, no } = asked(method, params)?;
            groups.cancel_ask(&group, row, no)?;
            group
        }
        _ => return Err(anyhow!("Unknown method: {method}")),
    };
    // As it is once what the call set off was taken up.
    let mut now = groups.list()?.groups.into_iter();
    let now = now.find(|now| now.id == group).ok_or(Error::None)?;
    Ok(to_value(now)?)
}

fn asked<T: DeserializeOwned>(method: &str, params: Value) -> Result<T> {
    // What was wrong may be a message's words.
    serde_json::from_value(params)
        .map_err(|_| anyhow!("group_invalid: {method} takes other parameters"))
}

fn send<H: Home>(groups: &Groups<H>, folder: &Path, new: GroupSend) -> Result<Value> {
    // Sent again, it needs its files no more. What is wrong with the group is said below.
    if let Ok(Some(n)) = groups.sent(&new.group, &new.client_id) {
        return Ok(to_value(GroupSent { n })?);
    }
    let message = Message {
        files: staged::read(folder, &new.files)?,
        client_id: new.client_id,
        text: new.text,
        re: new.re,
    };
    let n = groups.send(&new.group, message)?;
    Ok(to_value(GroupSent { n })?)
}
