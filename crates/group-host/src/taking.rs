//! Takes over a group from a worker that kept it itself (docs/dev/plans/groups.md, "Joining and
//! leaving a coordinator"). Its rows come first, into a chat that no list shows, then its file: with
//! that it is kept here. Each call may be made again after a stop at any point of the one before.

use crate::{
    Error, Groups, HARNESS, Home, Retry, State,
    step::{KINDS, answered, lock},
};
use serde_json::Value;
use std::time::Instant;
use vendetta_groups::{Data, Group, Place};
use vendetta_message_log::{self as log, Chat, Content, Entry, Log, NewFile};
use vendetta_protocol::{
    rpc::{
        group_chats::is_group_id,
        group_joining::{BroughtRow, GroupBring, GroupBrought, GroupHandOver, GroupTaken},
    },
    worker_key,
};

/// The harness of a chat whose group is still kept by the worker that brings it, its `home`.
pub(crate) const JOINING: &str = "group-joining";

type Result<T> = std::result::Result<T, Error>;

impl From<log::Error> for Error {
    fn from(why: log::Error) -> Self {
        match why {
            log::Error::DiskFull => Self::NoRoom,
            _ => Self::Failed,
        }
    }
}

impl<H: Home> Groups<H> {
    /// Takes the next rows of a group that `asked.worker` brings, and says how far it has them.
    /// `files` reads those of a row, once it is to be written.
    pub fn bring(
        &self,
        asked: &GroupBring,
        files: impl Fn(&BroughtRow) -> Result<Vec<NewFile>>,
    ) -> Result<GroupBrought> {
        if !is_group_id(&asked.group) {
            return Err(Error::Invalid("its id is 16 lowercase hex digits"));
        }
        let mut stands = self.brought(asked, None)?;
        for row in &asked.rows {
            if row.n > stands.n {
                // Read without the lock: they may be large.
                stands = self.brought(asked, Some((row, files(row)?)))?;
            }
        }
        Ok(stands)
    }

    /// Writes the row, if any, where it is the next one.
    fn brought(
        &self,
        asked: &GroupBring,
        row: Option<(&BroughtRow, Vec<NewFile>)>,
    ) -> Result<GroupBrought> {
        let state = self.state();
        if !self.takes_from(&state, &asked.worker) {
            return Err(Error::Failed);
        }
        let shared = self.home.log().ok_or(Error::Failed)?;
        let mut log = lock(&shared);
        // Its worker noted a group as handed over before it was taken here, and brings no such one
        // again. So this is a copy of it, as of a copied disk, and may have rows of its own.
        if state.groups.contains_key(&asked.group) {
            return Err(Error::There);
        }
        if log.was_deleted(HARNESS, &asked.group)? {
            return Err(Error::Deleted);
        }
        if row.is_none()
            && let Some(file) = &asked.file
        {
            group_from(&asked.worker, &asked.group, file)?;
        }
        let chat = log.chat_of(JOINING, &asked.group)?;
        // Only asks whether it is here.
        if chat.is_none() && asked.file.is_none() && asked.rows.is_empty() {
            return Ok(GroupBrought { n: 0 });
        }
        if !log.has_room()? {
            return Err(Error::NoRoom);
        }
        let chat = match chat {
            Some(chat) if chat.home == asked.worker => chat.id,
            Some(_) => return Err(Error::Failed),
            None => {
                let id = vendetta_protocol_rt::process::uuid().map_err(|_| Error::Failed)?;
                log.put_chat(&Chat {
                    id: id.clone(),
                    home: asked.worker.clone(),
                    term: 1,
                    harness: JOINING.to_owned(),
                    conversation: Some(asked.group.clone()),
                    project: None,
                    title: Some(asked.title.clone()),
                    created_ms: asked.created_ms,
                    read_n: 0,
                    muted: false,
                    moved_from: None,
                })?;
                id
            }
        };
        let n = last_row(&log, &chat)?;
        let Some((row, files)) = row.filter(|(row, _)| row.n > n) else {
            return Ok(GroupBrought { n });
        };
        let kind = KINDS.into_iter().find(|kind| kind_name(*kind) == row.kind);
        let kind = kind.ok_or(Error::Invalid("a row is a message, a reply or a notice"))?;
        if row.n != n + 1 {
            return Err(Error::Invalid("the rows come in order"));
        }
        let data = row.data.as_deref();
        let read = data.and_then(|data| serde_json::from_str::<Data>(data).ok());
        let about = answered(&log, &chat, read.as_ref().and_then(|data| data.re))?;
        let entry = Entry {
            source: log::Source {
                id: row.source.clone(),
                part: 0,
            },
            kind,
            request: None,
            content: Content {
                at_ms: row.at_ms,
                text: row.text.clone(),
                data: data.map(|data| data_from(&asked.worker, data, read)),
                about,
                files,
                ..Content::default()
            },
        };
        log.append(&chat, &[entry], None)?;
        match last_row(&log, &chat)? {
            now if now == row.n => Ok(GroupBrought { n: now }),
            // Its source is that of a row before it.
            _ => Err(Error::Invalid("a row was brought twice")),
        }
    }

    /// Keeps a group from now on, whose rows are all here.
    pub fn take(&self, asked: &GroupHandOver) -> Result<GroupTaken> {
        let mut state = self.state();
        let came = self.taken(&mut state, asked);
        self.done(state);
        came
    }

    fn taken(&self, state: &mut State, asked: &GroupHandOver) -> Result<GroupTaken> {
        let (id, from) = (&asked.group, &asked.worker);
        if !self.takes_from(state, from) {
            return Err(Error::Failed);
        }
        if state.groups.contains_key(id) {
            return Ok(GroupTaken { deleted: false });
        }
        let shared = self.home.log().ok_or(Error::Failed)?;
        if lock(&shared).was_deleted(HARNESS, id)? {
            return Ok(GroupTaken { deleted: true });
        }
        // A list of the groups that is on its way to that worker lacks this one.
        let listing = state.lines.get(from).is_some_and(|line| line.kept_goes);
        if listing || self.open().lists(from) {
            return Err(Error::Failed);
        }
        let group = group_from(from, id, &asked.file)?;
        let has = {
            let log = lock(&shared);
            match log.chat_of(JOINING, id)? {
                Some(chat) if chat.home == *from => last_row(&log, &chat.id)?,
                _ => 0,
            }
        };
        if has < group.taken {
            return Err(Error::Failed);
        }
        // With its file it is kept here, whatever stops this now: its chat is made that of a group
        // when the two are compared.
        vendetta_safe_fs::write_private(&self.file(id), &group.file()).map_err(|error| {
            eprintln!("The file of a group that was handed over was not saved: {error}");
            Error::Failed
        })?;
        let slot = self.read_group(id, Instant::now());
        state.groups.insert(id.clone(), slot);
        self.is_in_use(state, id);
        state.wrote = true;
        state.changed = true;
        Ok(GroupTaken { deleted: false })
    }

    fn takes_from(&self, state: &State, worker: &str) -> bool {
        state.read && !self.home.has_left(worker)
    }

    /// Lets go of what workers brought of groups that they have still, once they left.
    pub(crate) fn drop_left(&self, state: &mut State) {
        state.drop_left = None;
        // Until the folder is read none is known to be a group, and after that this comes again.
        let Some(log) = self.home.log().filter(|_| state.read) else {
            return;
        };
        let dropped = (|| -> log::Result<()> {
            let mut log = lock(&log);
            for chat in log.chats()? {
                // One whose file is here is a group already.
                let group = chat.conversation.as_deref().unwrap_or_default();
                if chat.harness == JOINING
                    && !state.groups.contains_key(group)
                    && self.home.has_left(&chat.home)
                {
                    log.delete_chat(&chat.id)?;
                }
            }
            Ok(())
        })();
        state.drop_left = match dropped {
            Ok(()) => {
                state.drop_retry = Retry::default();
                None
            }
            Err(_) => Some(state.drop_retry.after(Instant::now())),
        };
    }
}

/// The group `id` from its `file` on worker `from`, with its agents and people as they are known
/// here.
fn group_from(from: &str, id: &str, file: &Value) -> Result<Group> {
    let file = serde_json::to_vec(file).map_err(|_| Error::Unusable)?;
    let mut group = Group::read(&file).map_err(|_| Error::Unusable)?;
    if group.id != *id {
        return Err(Error::Unusable);
    }
    for member in &mut group.members {
        member.agent = worker_key(from, &member.agent).ok_or(Error::Unusable)?;
    }
    // They are that worker's, whose word it takes for who they are.
    for person in &mut group.people {
        if !person.is.worker.is_empty() {
            return Err(Error::Unusable);
        }
        from.clone_into(&mut person.is.worker);
    }
    match &mut group.place {
        Place::Own {} => {}
        Place::Sandbox { worker, .. } => from.clone_into(worker),
        Place::Host { .. } => return Err(Error::Unusable),
    }
    Ok(group)
}

/// The number of a chat's last row; 0 when it has none.
pub(crate) fn last_row(log: &Log, chat: &str) -> log::Result<i64> {
    let last = log.page(chat, None, 1)?.rows.pop();
    Ok(last.and_then(|row| row.n).unwrap_or(0))
}

pub(crate) fn kind_name(kind: log::Kind) -> &'static str {
    match kind {
        log::Kind::Message => "message",
        log::Kind::Reply => "reply",
        _ => "notice",
    }
}

/// A row's data with the agents and people of `worker` as they are known here.
fn data_from(worker: &str, data: &str, read: Option<Data>) -> String {
    let named = read.and_then(|mut data| {
        let who = data.who.as_mut()?;
        match &mut who.person {
            Some(person) => worker.clone_into(&mut person.worker),
            None => who.agent = worker_key(worker, &who.agent)?,
        }
        serde_json::to_string(&data).ok()
    });
    named.unwrap_or_else(|| data.to_owned())
}
