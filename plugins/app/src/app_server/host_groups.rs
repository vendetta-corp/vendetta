//! The groups of the host that this person is in (docs/protocol.md, "People in group chats"). Each
//! is read here as a message log of its own, `group:ID`, with that one chat: its rows are the ones
//! the host shows this person, some numbers among them left out. A person who left and came back
//! has another number there, and so another chat.

use super::{
    Shared,
    groups::{call, is_out_of_reach},
    live_log, log,
};
use crate::app::{groups::Group, in_group, live_log::KeptChat, live_log::in_a_line};
use crate::app_wire as wire;
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::collections::HashMap;
use vendetta_protocol::{
    logged_key,
    rpc::{
        chat_log as rpc,
        group_chats::HARNESS,
        group_people::{
            MAX_ROWS, PersonGroup, PersonGroupFile, PersonGroupRead, PersonRow, PersonRowKind,
            PersonRows,
        },
    },
};

/// How many numbers of a group are read for its newest message, and how often further back.
const NEWEST: usize = 20;
/// The pages gone back at most for the row last read.
const BACK: usize = 10;

#[derive(Default)]
pub(super) struct Seen {
    /// Up to where each group was read here, by its id, with this person's number in it.
    groups: HashMap<String, (u32, i64)>,
    /// The devices were told which groups there are, as they are now.
    told: bool,
}

impl Seen {
    /// Takes what is new in the groups as they were just listed, and tells the devices. An error is
    /// that one can't be read now: it is looked at again, and those after it were read all the same,
    /// unless nobody answers.
    pub(super) fn look(&mut self, shared: &Shared) -> Result<()> {
        let groups = shared.hub.lock().host_groups();
        let ended: Vec<String> = (self.groups.keys())
            .filter(|id| groups.iter().all(|group| group.id != **id))
            .cloned()
            .collect();
        for id in &ended {
            self.groups.remove(id);
            let worker = wire::log_of_group(id);
            shared.hub.lock().logs_listed(&worker, Vec::new(), true);
        }
        self.told &= ended.is_empty();
        let mut trouble = None;
        for group in &groups {
            let at = (group.you, group.last);
            if self.groups.get(&group.id) == Some(&at) {
                continue;
            }
            let kept = match kept(shared, group) {
                Ok(kept) => kept,
                Err(error) if is_out_of_reach(&error) => return Err(error),
                Err(error) => {
                    trouble.get_or_insert(error);
                    continue;
                }
            };
            let worker = wire::log_of_group(&group.id);
            shared.hub.lock().logs_listed(&worker, vec![kept], true);
            self.told &= self.groups.insert(group.id.clone(), at).is_some();
            log::tell(shared, false, &worker);
        }
        // Also after the first look: a device that was here before it may hold a group that ended
        // while this app was down.
        if shared.person && !std::mem::replace(&mut self.told, true) {
            log::tell(shared, false, "");
        }
        live_log::place_reads(shared)?;
        live_log::count_groups(shared, |_, error| {
            if is_out_of_reach(&error) {
                return Err(error);
            }
            trouble.get_or_insert(error);
            Ok(())
        })?;
        trouble.map_or(Ok(()), Err)
    }
}

/// The group as this person was last told of it.
fn told(shared: &Shared, id: &str) -> Result<PersonGroup> {
    let state = shared.hub.lock();
    let topic = state.group_topic(id);
    let record = topic.and_then(|topic| state.group_chat_of(&topic));
    match record.map(|record| &record.group) {
        Some(Group::Person(group)) => Ok(group.clone()),
        _ => Err(anyhow::anyhow!("That group is not there any more")),
    }
}

/// [`told`], where `chat` is its chat.
fn of(shared: &Shared, id: &str, chat: &str) -> Result<PersonGroup> {
    let group = told(shared, id)?;
    ensure!(chat_of(&group) == chat, "That chat is not there any more");
    Ok(group)
}

fn chat_of(group: &PersonGroup) -> String {
    format!("{}-{}", group.id, group.you)
}

fn place(group: &PersonGroup) -> rpc::LogPlace {
    rpc::LogPlace {
        epoch: chat_of(group),
        rev: group.last,
        seen: group.last,
        before: Vec::new(),
    }
}

/// The logs of the groups, beside the computers'.
pub(super) fn logs(shared: &Shared) -> Vec<wire::LogComputer> {
    let state = shared.hub.lock();
    let logs = state.host_groups().into_iter().map(|group| {
        let away = state.group_waits(&group.id);
        wire::LogComputer {
            worker: wire::log_of_group(&group.id),
            name: None,
            at: (!away).then(|| log::place(place(&group))),
            as_of: None,
            failed: away,
            earlier: 0,
        }
    });
    logs.collect()
}

/// The rows before `before`, or the newest ones: those of the first page back that has any.
fn before(
    shared: &Shared,
    group: &PersonGroup,
    mut before: Option<i64>,
    limit: usize,
) -> Result<PersonRows> {
    loop {
        let asked = PersonGroupRead {
            group: group.id.clone(),
            before,
            after: None,
            limit: Some(limit.min(MAX_ROWS)),
        };
        // All that is before the first they may read is none.
        if before.is_some_and(|before| before <= group.first) {
            return Ok(PersonRows::default());
        }
        let read = call(shared, &asked)?;
        if !read.rows.is_empty() || !read.more || before.is_some_and(|it| read.first >= it) {
            return Ok(read);
        }
        before = Some(read.first);
    }
}

/// The group as a chat of its log, by its conversation, read from its newest rows.
fn kept(shared: &Shared, group: &PersonGroup) -> Result<(String, KeptChat)> {
    let key = logged_key(HARNESS, &group.id);
    let read = before(shared, group, None, NEWEST)?;
    let rows: Vec<_> = read.rows.into_iter().map(|it| row(group, it)).collect();
    let is_said = |row: &&rpc::LogRow| matches!(row.kind.as_str(), "message" | "reply");
    let newest = rows
        .last()
        .map(|row| (row.n.unwrap_or_default(), row.at_ms));
    let said = rows.iter().rfind(is_said);
    let state = shared.hub.lock();
    let topic = state.log_topic("", &key);
    let created_ms = topic
        .as_deref()
        .and_then(|topic| state.topic(topic))
        .map(|topic| topic.created_ms)
        .unwrap_or_default();
    let line = said.and_then(|row| {
        let message = shared.hub.log_message(&state, &topic, row)?;
        Some((row.at_ms, in_a_line(message)?))
    });
    let chat = KeptChat {
        log: wire::ChatInLog {
            worker: wire::log_of_group(&group.id),
            chat: chat_of(group),
        },
        n: newest.map_or(0, |(n, _)| n.cast_unsigned()),
        at_ms: newest.map_or(created_ms, |(_, at_ms)| at_ms),
        created_ms,
        said: line,
        by: said.and_then(|row| Some(in_group(row)?.by)),
        queue: Vec::new(),
        queue_only: false,
    };
    Ok((key, chat))
}

/// A row as a log has it. Its data are the fields of `wire::InGroup`.
fn row(group: &PersonGroup, row: PersonRow) -> rpc::LogRow {
    let is_said = matches!(row.kind, PersonRowKind::Message | PersonRowKind::Reply);
    let (pictures, withheld): (Vec<_>, Vec<_>) =
        (row.files.iter().enumerate()).partition(|(_, file)| file.picture);
    let withheld = withheld.into_iter().map(|(_, file)| wire::GroupFile {
        mime: file.media_type.clone(),
        size: file.size,
    });
    let data = if is_said {
        let to: &[u32] = if row.to_you { &[group.you] } else { &[] };
        // What it calls the owner is for each app to say.
        let name = Some(&row.name).filter(|name| !name.is_empty());
        json!({"from": row.from, "to": to, "cut": row.cut, "name": name,
            "re_earlier": row.re_earlier, "linked": row.linked,
            "withheld": withheld.collect::<Vec<_>>()})
    } else {
        let what = match row.kind {
            PersonRowKind::Joined => "joined",
            PersonRowKind::Left => "left",
            _ => "own_chat",
        };
        json!({"what": what, "who": {"no": row.from, "name": row.name}})
    };
    rpc::LogRow {
        chat: chat_of(group),
        key: row.n,
        n: Some(row.n),
        rev: row.n,
        source: row.client_id.map(|id| format!("send:{id}")),
        kind: match row.kind {
            PersonRowKind::Message => "message",
            PersonRowKind::Reply => "reply",
            _ => "notice",
        }
        .to_owned(),
        at_ms: row.at_ms,
        about: row.re,
        text: row.text,
        data: Some(data),
        files: pictures
            .into_iter()
            .map(|(at, file)| rpc::LogFile {
                hash: format!("{}-{at}", row.n),
                size: file.size.cast_signed(),
                media_type: file.media_type.clone(),
            })
            .collect(),
        ..Default::default()
    }
}

fn rows(group: &PersonGroup, read: Vec<PersonRow>) -> Vec<rpc::LogRow> {
    read.into_iter().map(|it| row(group, it)).collect()
}

/// The group's one chat as its list has it; none before its rows were first read.
fn listed(shared: &Shared, group: &PersonGroup) -> Option<rpc::LogChat> {
    let conversation = logged_key(HARNESS, &group.id);
    let state = shared.hub.lock();
    let topic = state.log_topic("", &conversation)?;
    let kept = state.kept_of(&topic)?;
    Some(rpc::LogChat {
        id: chat_of(group),
        harness: HARNESS.to_owned(),
        conversation: Some(conversation),
        title: Some(group.title.clone()),
        created_ms: kept.created_ms,
        n: kept.n.cast_signed(),
        at_ms: kept.at_ms,
        ..Default::default()
    })
}

/// A question of one log: a computer's or a person's answers it, or this for a group's.
pub(super) trait OfLog: vendetta_protocol::rpc::Request {
    fn worker(&self) -> &str;
    fn of_group(&self, shared: &Shared, id: &str) -> Result<Self::Reply>;
}

impl OfLog for rpc::ChatLogChats {
    fn worker(&self) -> &str {
        &self.worker
    }

    fn of_group(&self, shared: &Shared, id: &str) -> Result<rpc::LogChats> {
        let group = told(shared, id)?;
        let first = self.after.is_none();
        let chats = listed(shared, &group).filter(|_| first);
        Ok(rpc::LogChats {
            chats: chats.into_iter().collect(),
            more: false,
        })
    }
}

impl OfLog for rpc::ChatLogPage {
    fn worker(&self) -> &str {
        &self.worker
    }

    fn of_group(&self, shared: &Shared, id: &str) -> Result<rpc::LogPage> {
        let group = of(shared, id, &self.chat)?;
        let read = before(shared, &group, self.before, self.limit.unwrap_or(MAX_ROWS))?;
        Ok(rpc::LogPage {
            more: read.more,
            rows: rows(&group, read.rows),
            at: place(&group),
        })
    }
}

impl OfLog for rpc::ChatLogChanges {
    fn worker(&self) -> &str {
        &self.worker
    }

    fn of_group(&self, shared: &Shared, id: &str) -> Result<rpc::LogChanges> {
        let group = told(shared, id)?;
        let mut at = place(&group);
        if self.after.epoch != at.epoch {
            return Ok(rpc::LogChanges {
                anew: true,
                ..Default::default()
            });
        }
        let is_new = at.rev > self.after.rev;
        let (mut new, mut more) = (Vec::new(), false);
        let mut after = self.after.rev;
        if is_new && self.open.contains(&at.epoch) {
            loop {
                let asked = PersonGroupRead {
                    group: group.id.clone(),
                    after: Some(after),
                    ..Default::default()
                };
                let read = call(shared, &asked)?;
                let stands = read.last <= after;
                after = after.max(read.last);
                more = read.more && !stands;
                new = rows(&group, read.rows);
                if !new.is_empty() || !more {
                    break;
                }
            }
            (at.rev, at.seen) = (after, after);
        }
        (at.rev, at.seen) = (at.rev.max(self.after.rev), at.seen.max(self.after.seen));
        Ok(rpc::LogChanges {
            rows: new,
            chats: (listed(shared, &group).filter(|_| is_new))
                .into_iter()
                .collect(),
            at: Some(at),
            more,
            ..Default::default()
        })
    }
}

impl OfLog for rpc::ChatLogRow {
    fn worker(&self) -> &str {
        &self.worker
    }

    fn of_group(&self, shared: &Shared, id: &str) -> Result<rpc::OneLogRow> {
        let group = of(shared, id, &self.chat)?;
        if let Some(key) = self.key {
            let read = before(shared, &group, Some(key.saturating_add(1)), 1)?;
            let found = read.rows.into_iter().find(|it| it.n == key);
            return Ok(rpc::OneLogRow {
                row: found.map(|it| row(&group, it)),
            });
        }
        let until_ms = self.until_ms.context("Missing key")?;
        let (mut last, mut found) = (None, None);
        for _ in 0..BACK {
            let read = before(shared, &group, last, MAX_ROWS)?;
            found = read.rows.into_iter().rfind(|it| it.at_ms <= until_ms);
            if found.is_some() || !read.more {
                break;
            }
            last = Some(read.first);
        }
        Ok(rpc::OneLogRow {
            row: found.map(|it| row(&group, it)),
        })
    }
}

impl OfLog for rpc::ChatLogFile {
    fn worker(&self) -> &str {
        &self.worker
    }

    fn of_group(&self, shared: &Shared, id: &str) -> Result<rpc::LogFilePart> {
        let named = self.hash.split_once('-').context("Unknown file")?;
        let asked = PersonGroupFile {
            group: id.to_owned(),
            n: named.0.parse().context("Unknown file")?,
            file: named.1.parse().context("Unknown file")?,
            offset: self.offset,
        };
        told(shared, id)?;
        let piece = call(shared, &asked)?;
        Ok(rpc::LogFilePart {
            data: Some(piece.data),
        })
    }
}
