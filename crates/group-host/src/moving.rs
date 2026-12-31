//! Brings the groups kept here to the coordinator that this worker joined (docs/dev/plans/groups.md,
//! "Joining and leaving a coordinator"), one by one: rows, memberships, file. After a stop at any
//! point it goes on from what both sides have. From the moment a group's file is noted as handed
//! over nothing of it runs here any more, so that it never has two keepers.

use crate::{
    Alert, Error, Groups, HARNESS, Home, OutOfUse, Retry, Slot,
    step::{KINDS, lock},
    taking::{kind_name, last_row},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_groups::Group;
use vendetta_message_log::File;
use vendetta_protocol::rpc::{
    Request,
    group_chats::{GROUP_PIECE, GroupAttach, GroupChat, is_group_id},
    group_joining::*,
    people::{StageAgentFile, StagedAgentFile},
};

/// How often one is tried that the coordinator does not take.
const RESTS: Duration = Duration::from_secs(10 * 60);
/// After this many tries in a row the owner is told of one that only fails.
const TRIES: u32 = 6;
/// What one call brings at most, besides its last row.
const ROWS: usize = 64;
const TEXT: usize = 256 * 1024;

/// The coordinator that this worker joined, and the memberships here.
pub trait Joined {
    /// The id by which the coordinator knows this worker, while it is linked.
    fn reached(&self) -> Option<String>;
    fn ask(&self, method: &'static str, params: Value) -> Result<Value, String>;
    /// Has the memberships of `group` be kept by the coordinator that knows this worker as
    /// `worker`; an error once it left that one.
    fn hand_members(&self, group: &str, worker: &str) -> Result<(), String>;
    /// Ends the memberships of a group that was deleted.
    fn end_members(&self, group: &str) -> Result<(), String>;
}

/// Why a group is not over yet.
enum Why {
    /// Nothing is wrong with it: it goes on by itself.
    Waits,
    /// Something failed.
    Failed,
    /// It can't go now, and what the owner is told of that.
    Rests(&'static str),
    /// The coordinator keeps a group of its id already.
    There,
}

/// What is still here of a group.
enum Here {
    /// Its title, when it was made, and its file.
    Kept(String, i64, Value),
    /// The file, noted as handed over.
    Noted(PathBuf),
    Gone,
}

enum Handed {
    Noted,
    /// The log has rows that the coordinator lacks.
    More,
}

pub struct Bringer<J> {
    joined: J,
    retry: Retry,
    failed: HashMap<String, u32>,
}

impl<J: Joined> Bringer<J> {
    pub fn new(joined: J) -> Self {
        Self {
            joined,
            retry: Retry::default(),
            failed: HashMap::new(),
        }
    }

    /// Brings each group as far as it goes. Says after what time that is worth another try; None
    /// when nothing is left, or nothing goes before the link is back.
    pub fn pass<H: Home>(&mut self, groups: &Groups<H>) -> Option<Duration> {
        let Some(worker) = self.joined.reached() else {
            self.retry.went_well();
            return None;
        };
        if groups.home.keeps() {
            return None;
        }
        let Some(ids) = groups.to_bring(&worker) else {
            return Some(self.pause());
        };
        let (mut soon, mut later) = (false, false);
        for id in ids {
            let why = match self.bring(groups, &worker, &id) {
                Ok(()) => {
                    self.failed.remove(&id);
                    self.retry.went_well();
                    continue;
                }
                Err(why) => why,
            };
            self.joined.reached()?;
            match why {
                Why::Waits => soon = true,
                Why::Failed => {
                    soon = true;
                    let failed = self.failed.entry(id.clone()).or_default();
                    *failed += 1;
                    if *failed >= TRIES {
                        groups.tell_rests(&worker, &id, "it fails again and again");
                    }
                }
                Why::Rests(why) => {
                    later = true;
                    groups.is_there(&id, None);
                    groups.tell_rests(&worker, &id, why);
                }
                Why::There => {
                    later = true;
                    groups.is_there(&id, Some(&worker));
                    groups.tell_rests(&worker, &id, "the coordinator has this group already");
                }
            }
        }
        match (soon, later) {
            (true, _) => Some(self.pause()),
            (false, true) => Some(vendetta_protocol::timer("GROUP_RESTS", RESTS)),
            (false, false) => None,
        }
    }

    fn pause(&mut self) -> Duration {
        let now = Instant::now();
        self.retry.after(now) - now
    }

    fn bring<H: Home>(&self, groups: &Groups<H>, worker: &str, id: &str) -> Result<(), Why> {
        let note = loop {
            let here = groups.here(worker, id);
            let (title, created_ms, file) =
                match here.map_err(|why| self.unread(worker, id, why))? {
                    Here::Kept(title, created_ms, file) => (title, created_ms, file),
                    Here::Noted(note) => break note,
                    Here::Gone => return Ok(()),
                };
            let next = GroupBring {
                worker: worker.to_owned(),
                group: id.to_owned(),
                title,
                created_ms,
                file: Some(file),
                rows: Vec::new(),
            };
            let has = self.bring_rows(groups, next)?;
            let handed = self.joined.hand_members(id, worker);
            handed.map_err(|_| Why::Failed)?;
            if let Handed::Noted = groups.hand(worker, id, has, &self.joined)? {
                break groups.note_of(id, worker);
            }
        };
        // The coordinator has it only once no crash can undo that note.
        let noted = std::fs::File::open(&groups.folder).and_then(|folder| folder.sync_all());
        noted.map_err(|_| Why::Failed)?;
        let file = vendetta_safe_fs::read_regular_bytes(&note, crate::MAX_FILE);
        let file = file.map_err(|_| Why::Failed)?;
        let taken: GroupTaken = self.asks(
            GROUP_HAND_OVER,
            &GroupHandOver {
                worker: worker.to_owned(),
                group: id.to_owned(),
                file: serde_json::from_slice(&file)
                    .map_err(|_| self.unread(worker, id, Why::Rests("its file is damaged")))?,
            },
        )?;
        if taken.deleted {
            self.joined.end_members(id).map_err(|_| Why::Failed)?;
        }
        groups.went_over(id)
    }

    /// Why a group rests that can't be read here: the coordinator may keep the one of its id, and
    /// calls for that are not this one's.
    fn unread(&self, worker: &str, id: &str, why: Why) -> Why {
        if !matches!(why, Why::Rests(_)) {
            return why;
        }
        let asked = GroupBring {
            worker: worker.to_owned(),
            group: id.to_owned(),
            ..GroupBring::default()
        };
        match self.asks::<GroupBrought>(GROUP_BRING, &asked) {
            // What it can't take now, or deleted, is no news of one that can't go anyway.
            Ok(_) | Err(Why::Rests(_)) => why,
            Err(unknown) => unknown,
        }
    }

    /// Brings the rows that the coordinator lacks, and gives the last one it has.
    fn bring_rows<H: Home>(&self, groups: &Groups<H>, mut next: GroupBring) -> Result<i64, Why> {
        // How far it is, and whether it can take the group, before anything is sent.
        let mut stands: GroupBrought = self.asks(GROUP_BRING, &next)?;
        groups.goes_on(&next.group);
        next.file = None;
        loop {
            next.rows = self.rows(groups, &next.group, stands.n)?;
            let Some(last) = next.rows.last().map(|row| row.n) else {
                return Ok(stands.n);
            };
            stands = self.asks(GROUP_BRING, &next)?;
            if stands.n < last {
                return Err(Why::Failed);
            }
        }
    }

    /// The rows after `n`, their files uploaded: up to one that has files, or as many as a call
    /// brings.
    fn rows<H: Home>(
        &self,
        groups: &Groups<H>,
        group: &str,
        n: i64,
    ) -> Result<Vec<BroughtRow>, Why> {
        let log = groups.home.log().ok_or(Why::Waits)?;
        let rows = {
            let log = lock(&log);
            let chat = log.chat_of(HARNESS, group).map_err(|_| Why::Failed)?;
            // A group in which nothing happened may have none yet.
            let Some(chat) = chat else {
                return Ok(Vec::new());
            };
            log.between(&chat.id, &KINDS, (n, i64::MAX), ROWS)
                .map_err(|_| Why::Failed)?
        };
        let (mut brought, mut text) = (Vec::new(), 0);
        for row in rows {
            let mut files = Vec::new();
            for file in &row.files {
                let bytes = lock(&log).file(&file.hash).map_err(|_| Why::Failed)?;
                // One whose bytes are gone is gone there too.
                if let Some(bytes) = bytes.filter(|bytes| !bytes.is_empty()) {
                    files.push(self.upload(file, &bytes)?);
                }
            }
            text += row.text.len() + row.data.as_ref().map_or(0, String::len);
            let ends = !files.is_empty() || text >= TEXT;
            brought.push(BroughtRow {
                n: row.n.ok_or(Why::Failed)?,
                source: row.source.ok_or(Why::Failed)?.id,
                kind: kind_name(row.kind).to_owned(),
                at_ms: row.at_ms,
                text: row.text,
                data: row.data,
                files,
            });
            if ends {
                break;
            }
        }
        Ok(brought)
    }

    fn upload(&self, file: &File, bytes: &[u8]) -> Result<BroughtFile, Why> {
        let extension = vendetta_media::file::extension(&file.media_type);
        let mut upload = None;
        for (at, data) in bytes.chunks(GROUP_PIECE).enumerate() {
            let piece = StageAgentFile {
                id: String::new(),
                upload: upload.take(),
                offset: (at * GROUP_PIECE) as u64,
                size: bytes.len() as u64,
                data: STANDARD.encode(data),
                video: matches!(extension, "mp4" | "mov"),
                extension: extension.to_owned(),
            };
            let came: StagedAgentFile =
                self.asks(GroupAttach::METHOD, &GroupAttach { file: piece })?;
            if let Some(path) = came.path {
                return Ok(BroughtFile {
                    path: path.to_string_lossy().into_owned(),
                    media_type: file.media_type.clone(),
                });
            }
            upload = Some(came.upload);
        }
        Err(Why::Failed)
    }

    fn asks<T: DeserializeOwned>(
        &self,
        method: &'static str,
        params: &impl serde::Serialize,
    ) -> Result<T, Why> {
        let params = serde_json::to_value(params).map_err(|_| Why::Failed)?;
        let came = self.joined.ask(method, params).map_err(|said| {
            let is = |code: &str| said.contains(code);
            match () {
                () if is("group_away:") => Why::Waits,
                () if is("group_there:") => Why::There,
                () if is("group_deleted:") => Why::Rests("it was deleted there"),
                () if is("group_no_room:") => Why::Rests("the coordinator's disk is almost full"),
                () if is("needs an update") => Why::Rests("the coordinator needs an update"),
                () if is("group_off:") => {
                    Why::Rests("group chats are switched off on the coordinator")
                }
                () if is("group_unusable:") || is("group_invalid:") => {
                    Why::Rests("the coordinator can't read it")
                }
                () => Why::Failed,
            }
        })?;
        serde_json::from_value(came).map_err(|_| Why::Failed)
    }
}

impl<H: Home> Groups<H> {
    /// The groups that are here still while this worker is joined as `worker`; None while their
    /// folder can't be read.
    fn to_bring(&self, worker: &str) -> Option<Vec<String>> {
        let mut state = self.state();
        if !state.read {
            self.read_folder(&mut state);
        }
        let ids = state.read.then(|| {
            let here = state.groups.iter().filter(|(_, slot)| slot.goes(worker));
            here.map(|(id, _)| id.clone()).collect()
        });
        self.done(state);
        ids
    }

    /// The groups that are here still while this worker is joined as `worker`: they can only be
    /// read until the coordinator has them. One that it has already is its own, not the copy here.
    pub fn on_their_way(&self, worker: &str) -> Result<Vec<GroupChat>, Error> {
        let state = self.state();
        if !state.read {
            return Err(Error::Failed);
        }
        let here = state.groups.values();
        let here = here.filter(|slot| slot.goes(worker) && slot.there.as_deref() != Some(worker));
        let shown = here.map(|slot| {
            let mut group = slot.shown.clone();
            if matches!(group.out_of_use, None | Some(OutOfUse::HandedOver)) {
                group.out_of_use = Some(OutOfUse::Joining);
            }
            group.rests = slot.rests.clone();
            group
        });
        Ok(shown.collect())
    }

    fn here(&self, worker: &str, id: &str) -> Result<Here, Why> {
        let mut state = self.state();
        let in_use = self.is_in_use(&mut state, id);
        let here = match state.groups.get(id) {
            None => Ok(Here::Gone),
            Some(slot) if slot.over.is_some() => Ok(Here::Noted(self.note_of(id, worker))),
            Some(slot) => match (&slot.keeper, slot.out_of_use) {
                (Some(keeper), None) if in_use => {
                    let group = keeper.group();
                    let file = serde_json::from_slice(&group.file()).map_err(|_| Why::Failed);
                    file.map(|file| Here::Kept(group.title.clone(), group.created_ms, file))
                }
                // Not compared: the log is not open yet, or failed.
                _ if slot.chat.is_none() => Err(Why::Waits),
                (_, Some(OutOfUse::Newer)) => {
                    Err(Why::Rests("it is of a later Vendetta than this one"))
                }
                (Some(_), _) => Err(Why::Rests("some of its messages are missing")),
                _ => Err(Why::Rests("its file is damaged")),
            },
        };
        self.done(state);
        here
    }

    /// Notes the group's file as handed over to the coordinator, which has its rows up to `has`:
    /// from now on nothing of the group runs here, whatever comes.
    fn hand(&self, worker: &str, id: &str, has: i64, joined: &impl Joined) -> Result<Handed, Why> {
        let mut state = self.state();
        let handed = (|| {
            // What was asked before this worker joined is taken in first.
            let runs = state.lines.values().any(|line| line.running > 0);
            // It may have left since, or joined another.
            let is_joined = joined.reached().as_deref() == Some(worker);
            if !is_joined || runs || self.open().is_about(id) {
                return Err(Why::Waits);
            }
            if !self.is_in_use(&mut state, id) {
                return Err(Why::Waits);
            }
            let slot = state.groups.get(id).ok_or(Why::Waits)?;
            let chat = slot.chat.as_deref().unwrap_or_default();
            let log = self.home.log().ok_or(Why::Waits)?;
            let last = last_row(&lock(&log), chat).map_err(|_| Why::Failed)?;
            if has < last {
                return Ok(Handed::More);
            }
            let noted = std::fs::rename(self.file(id), self.note_of(id, worker));
            // It may be renamed for all that.
            if let Err(error) = noted
                && self.file(id).exists()
            {
                // The group stays as it is: were it another now, that would be told, and tried at
                // once.
                eprintln!("Group {id} could not be noted as handed over: {error}");
                return Err(Why::Failed);
            }
            let noted = self.over(id, worker.to_owned());
            state.groups.insert(id.to_owned(), noted);
            for line in state.lines.values_mut() {
                line.waiting.retain(|(group, _)| group != id);
            }
            Ok(Handed::Noted)
        })();
        self.done(state);
        handed
    }

    /// The coordinator keeps the group, or it was deleted there: nothing of it stays here.
    fn went_over(&self, id: &str) -> Result<(), Why> {
        let mut state = self.state();
        let log = self.home.log().ok_or(Why::Waits)?;
        let deleted = lock(&log).delete_conversation(HARNESS, id);
        state.wrote = true;
        if deleted.is_ok() {
            self.drop_group(&mut state, id);
        }
        self.done(state);
        deleted.map(drop).map_err(|_| Why::Failed)
    }

    /// Notes by which id the coordinator knows this worker that keeps a group of this id, if any.
    fn is_there(&self, id: &str, worker: Option<&str>) {
        let mut state = self.state();
        if let Some(slot) = state.groups.get_mut(id)
            && slot.there.as_deref() != worker
        {
            slot.there = worker.map(str::to_owned);
            state.changed = true;
        }
        self.done(state);
    }

    /// The coordinator takes the group: what kept it here before is over.
    fn goes_on(&self, id: &str) {
        let mut state = self.state();
        if let Some(slot) = state.groups.get_mut(id)
            && slot.rests.take().is_some()
        {
            state.changed = true;
        }
        self.done(state);
    }

    /// Shows why a group stays here, and tells the owner once while this worker is joined as
    /// `worker`.
    fn tell_rests(&self, worker: &str, id: &str, why: &str) {
        let text = format!("It can't go to the coordinator: {why}. It rests on this computer.");
        let mut state = self.state();
        let Some(slot) = state.groups.get_mut(id) else {
            return;
        };
        let title = slot.view(id).title;
        let is_muted = slot.keeper.as_ref().is_some_and(|of| of.group().muted);
        if slot.rests.as_ref() != Some(&text) {
            slot.rests = Some(text.clone());
            state.changed = true;
        }
        self.done(state);
        let told = self.told(id);
        if std::fs::read(&told).is_ok_and(|told| told == worker.as_bytes()) {
            return;
        }
        if let Err(error) = vendetta_safe_fs::write_private(&told, worker.as_bytes()) {
            // Told each time instead, it would never end.
            eprintln!("Group {id} can't go to the coordinator: {why}. Not told: {error}");
            return;
        }
        if !is_muted {
            self.home.alert(Alert {
                group: id.to_owned(),
                title,
                text,
            });
        }
    }

    pub(crate) fn told(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.told"))
    }

    /// A group whose file is noted as handed over by this worker as `worker`: its title is left.
    pub(crate) fn over(&self, id: &str, worker: String) -> Slot {
        let file =
            vendetta_safe_fs::read_regular_bytes(&self.note_of(id, &worker), crate::MAX_FILE);
        let group = file.ok().and_then(|file| Group::read(&file).ok());
        Slot {
            out_of_use: Some(OutOfUse::HandedOver),
            over: Some(worker),
            again: Some(Instant::now()),
            shown: GroupChat {
                title: group.map(|group| group.title).unwrap_or_default(),
                ..GroupChat::default()
            },
            ..Slot::default()
        }
    }

    /// Where the file is of a group that was handed over by this worker as `worker`.
    pub(crate) fn note_of(&self, id: &str, worker: &str) -> PathBuf {
        self.folder.join(format!("{id}.{worker}.over"))
    }
}

impl Slot {
    /// Whether it goes to the coordinator that knows this worker as `worker`: one that was handed
    /// over to another stays.
    fn goes(&self, worker: &str) -> bool {
        self.over.as_deref().is_none_or(|over| over == worker)
    }
}

/// The groups in `folder` that are noted as handed over, each with the id that this worker had.
pub(crate) fn noted_in(folder: &Path) -> std::io::Result<Vec<(String, String)>> {
    let names = crate::names_in(folder)?;
    let noted = names.iter().filter_map(|name| {
        let (id, worker) = name.strip_suffix(".over")?.split_once('.')?;
        (is_group_id(id) && is_group_id(worker)).then(|| (id.to_owned(), worker.to_owned()))
    });
    Ok(noted.collect())
}

/// Which of the groups in `folder` are not over yet while this worker is joined as `worker`, and
/// whether each is noted as handed over: the coordinator may keep that one already.
pub fn not_over_in(folder: &Path, worker: &str) -> std::io::Result<HashMap<String, bool>> {
    let kept = crate::kept_in(folder)?.into_iter().map(|id| (id, false));
    // Read after those: one that is noted in between is in both.
    let noted = noted_in(folder)?.into_iter();
    let noted = noted
        .filter(|(_, by)| by == worker)
        .map(|(id, _)| (id, true));
    Ok(kept.chain(noted).collect())
}
