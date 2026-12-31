//! The owner's `group_*` calls (docs/protocol.md, "Group chats"), answered the same wherever groups
//! are kept, and those of the people in them. Who asks was checked before.

use super::{group_keeper, group_link, staged};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::de::DeserializeOwned;
use serde_json::{Value, to_value};
use std::{path::Path, time::SystemTime};
use vendetta_group_host::{Error, Groups, Home, Message, PersonIs};
use vendetta_message_log::NewFile;
use vendetta_protocol::rpc::{
    Request,
    group_chats::*,
    group_people::{self, *},
    plugins::Done,
};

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
        GroupAddPerson::METHOD => {
            let new: GroupAddPerson = asked(method, params)?;
            let worker = new.worker.as_deref().unwrap_or_default();
            let person = (worker, new.person.as_str());
            groups.add_person(&new.group, person, new.name.as_deref(), new.all)?;
            new.group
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
        GroupMute::METHOD => {
            let GroupMute { group, muted } = asked(method, params)?;
            groups.mute(&group, muted)?;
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

/// What a person of this worker asks of the groups they are in, wherever those are kept. `person`
/// is who the link they came over leads to. An error says nothing but what they may read.
pub fn for_person(person: WorkersPerson, method: &str, params: Value) -> Result<Value> {
    let answer = || -> Result<Value> {
        ensure!(!group_keeper::is_starting(), "group_away: It is starting");
        let groups = group_keeper::kept().context("group_off: Groups are switched off")?;
        if group_link::is_used() {
            return group_link::for_person(&groups, person, method, params);
        }
        answer_person(&groups, group_keeper::LINE, person, method, params)
    };
    answer().map_err(|error| anyhow!(group_people::said(&format!("{error:#}"))))
}

/// Answers one call of [`PERSONS`] for a person of the worker `line`.
pub fn answer_person<H: Home>(
    groups: &Groups<H>,
    line: &str,
    person: WorkersPerson,
    method: &str,
    params: Value,
) -> Result<Value> {
    let who = PersonIs {
        worker: line.to_owned(),
        name: person.name,
        created_ms: person.created_ms,
    };
    Ok(match method {
        PersonGroups::METHOD => to_value(groups.person_groups(&who)?)?,
        PersonGroupRead::METHOD => to_value(groups.person_read(&who, &asked(method, params)?)?)?,
        PersonGroupFile::METHOD => to_value(groups.person_file(&who, &asked(method, params)?)?)?,
        PersonGroupSend::METHOD => to_value(person_send(groups, &who, asked(method, params)?)?)?,
        PersonGroupStop::METHOD => {
            groups.person_stop(&who, &asked(method, params)?)?;
            to_value(Done {})?
        }
        PersonGroupLeave::METHOD => {
            let PersonGroupLeave { group } = asked(method, params)?;
            groups.person_leaves(&who, &group)?;
            to_value(Done {})?
        }
        _ => return Err(anyhow!("group_invalid: Unknown method")),
    })
}

fn person_send<H: Home>(
    groups: &Groups<H>,
    who: &PersonIs,
    new: PersonGroupSend,
) -> Result<PersonSent> {
    if let Some(PersonAskOf { row, no }) = new.again {
        ensure!(
            new.text.is_empty() && new.files.is_empty() && new.re.is_none(),
            "group_invalid: One that asks again writes nothing"
        );
        groups.person_asks_again(who, &new.group, row, no)?;
        return Ok(PersonSent { n: row });
    }
    ensure!(
        new.files.len() <= MAX_FILES,
        "group_invalid: A message has at most {MAX_FILES} files"
    );
    let read = |file: PersonUpload| {
        let bytes = STANDARD.decode(file.data).ok();
        let bytes = bytes.filter(|bytes| !bytes.is_empty());
        let name = format!("file.{}", file.extension);
        Ok(NewFile {
            bytes: bytes.context("group_invalid: A file is not base64")?,
            media_type: vendetta_media::file::media_type(Path::new(&name)).to_owned(),
        })
    };
    let message = Message {
        client_id: new.client_id,
        text: new.text,
        re: new.re,
        files: new.files.into_iter().map(read).collect::<Result<_>>()?,
    };
    let n = groups.person_send(who, &new.group, message)?;
    Ok(PersonSent { n })
}
