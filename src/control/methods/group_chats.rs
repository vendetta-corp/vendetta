//! `group_*` of the owner (docs/protocol.md, "Group chats"): what they and their app ask of the
//! groups this worker keeps. The members' side is [`super::groups`].

#[cfg(test)]
mod tests;

use super::*;
use serde::de::DeserializeOwned;
use vendetta_agents::agents::{
    group_keeper::{self, Here},
    message_log::attached,
};
use vendetta_group_host::{Groups, Message};
use vendetta_message_log::NewFile;
use vendetta_protocol::rpc::{group_chats::*, plugins::Done};

pub(super) const METHODS: &[Method] = &[
    ("group_list", list),
    ("group_create", create),
    ("group_delete", delete),
    ("group_add", add),
    ("group_remove", remove),
    ("group_rename", rename),
    ("group_send", send),
    ("group_interrupt", interrupt),
    ("group_ask_again", ask_again),
    ("group_cancel_ask", cancel_ask),
];

/// What a message's files take together: they are held in memory until they are in the log.
const FILES: u64 = vendetta_media::video::MAX_VIDEO_BYTES;

/// The groups kept here and what is asked of them, by the owner alone.
fn asked<T: DeserializeOwned>(
    control: &Control,
    name: &str,
    arguments: Value,
) -> Result<(Arc<Groups<Here>>, T)> {
    control.require_owner_decision(name)?;
    // Each of these links has the owner's rights elsewhere.
    ensure!(
        !control.is_coordinator_link()
            && !control.is_sandbox_link()
            && !control.for_agent
            && !control.sandboxes_only
            && control.person.is_none(),
        "owner_only: {name} is for the owner on this computer and their app"
    );
    ensure!(
        !group_keeper::is_starting(),
        "{}: {}",
        vendetta_protocol::WORKER_STARTING,
        Refusal::Starting
    );
    let groups =
        group_keeper::kept().context("group_off: Group chats are switched off on this computer")?;
    ensure!(
        !vendetta_base::enrollment::enrolled(),
        "group_elsewhere: Group chats don't work yet on a computer that is joined to a coordinator"
    );
    // What was wrong may be a message's words.
    let asked = serde_json::from_value(arguments)
        .map_err(|_| anyhow::anyhow!("group_invalid: {name} takes other parameters"))?;
    Ok((groups, asked))
}

/// The group as it is now.
fn now(groups: &Groups<Here>, id: &str) -> Result<Value> {
    let group = groups
        .list()?
        .groups
        .into_iter()
        .find(|group| group.id == id);
    Ok(serde_json::to_value(
        group.ok_or(vendetta_group_host::Error::None)?,
    )?)
}

fn list(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, GroupList {}) = asked(control, name, arguments)?;
    Ok(serde_json::to_value(groups.list()?)?)
}

fn create(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, new): (_, GroupCreate) = asked(control, name, arguments)?;
    groups.create(&new.group, &new.title, &new.agents)?;
    now(&groups, &new.group)
}

fn delete(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, GroupDelete { group }) = asked(control, name, arguments)?;
    groups.delete(&group)?;
    Ok(serde_json::to_value(Done {})?)
}

fn add(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, new): (_, GroupAdd) = asked(control, name, arguments)?;
    let agent = GroupAgent {
        agent: new.agent,
        name: new.name,
    };
    groups.add(&new.group, &agent)?;
    now(&groups, &new.group)
}

fn remove(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, GroupRemove { group, no }) = asked(control, name, arguments)?;
    groups.remove(&group, no)?;
    now(&groups, &group)
}

fn rename(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, new): (_, GroupRename) = asked(control, name, arguments)?;
    groups.rename(&new.group, new.no, &new.name)?;
    now(&groups, &new.group)
}

fn send(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, new): (_, GroupSend) = asked(control, name, arguments)?;
    // Sent again, it needs its files no more. What is wrong with the group is said below.
    if let Ok(Some(n)) = groups.sent(&new.group, &new.client_id) {
        return Ok(serde_json::to_value(GroupSent { n })?);
    }
    let message = Message {
        files: files(&new.files)?,
        client_id: new.client_id,
        text: new.text,
        re: new.re,
    };
    let n = groups.send(&new.group, message)?;
    Ok(serde_json::to_value(GroupSent { n })?)
}

fn interrupt(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, GroupInterrupt { group, no }) = asked(control, name, arguments)?;
    groups.stop(&group, no)?;
    now(&groups, &group)
}

fn ask_again(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, GroupAskAgain { group, row, no }) = asked(control, name, arguments)?;
    groups.ask_again(&group, row, no)?;
    now(&groups, &group)
}

fn cancel_ask(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let (groups, GroupCancelAsk { group, row, no }) = asked(control, name, arguments)?;
    groups.cancel_ask(&group, row, no)?;
    now(&groups, &group)
}

/// The staged files, for the log to keep. They stay where they are, as any staged file does, so
/// that a message whose answer was lost can be sent again.
fn files(paths: &[String]) -> Result<Vec<NewFile>> {
    let gone = "group_files: A file of the message is not there any more. Attach it again";
    ensure!(
        paths.len() <= MAX_FILES,
        "group_invalid: A message has at most {MAX_FILES} files"
    );
    ensure!(attached::are_kept(paths), gone);
    let mut left = FILES;
    let read = |path: &String| {
        let path = std::path::Path::new(path);
        let size = std::fs::symlink_metadata(path).context(gone)?.len();
        ensure!(
            size <= left,
            "group_invalid: The files of the message are too big together"
        );
        left -= size;
        Ok(NewFile {
            bytes: vendetta_safe_fs::read_regular_bytes(path, size).context(gone)?,
            media_type: vendetta_media::file::media_type(path).to_owned(),
        })
    };
    paths.iter().map(read).collect()
}
