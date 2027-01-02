//! The copies of the workers' message logs with their session files, a folder a worker
//! (docs/dev/coordinator.md).
//!
//! A worker writes its own copy, on its link, and nobody else's. The owner's app reads them
//! ([`reading`]), the computer a chat moves to gets that chat's ([`giving`]),
//! and its worker may compare how many rows it has and which. Each batch comes with
//! the place it follows on, so what is lost or comes twice shows at once. Errors and printed lines
//! name workers and counts, never what a chat says: a batch that cannot be read is refused without
//! the parser's words, which quote it.

mod giving;
pub(super) mod reading;

use super::{link::Link, serve::Coordinator};
use anyhow::{Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use vendetta_message_log::{
    Changes, Copied, Error, Fill, GoesOn, Gone, NewPiece, Owner, Room, Watch,
};

/// Below this much free no rows and files are taken, so the coordinator's own state still fits; and
/// below twice this no session files, so that the messages go on longest.
/// Each copy sets a little aside for deleting.
const ROOM: Room = Room {
    accept: 2_000_000_000,
    delete: 20_000_000,
};
/// How often the disk is looked at, while there is something to copy.
const LOOK: Duration = Duration::from_secs(60);
/// The most chats summed in one call.
const SUMS: usize = 100;

/// A copy, once its worker or the owner needed it.
type Open = Arc<Mutex<Option<Copied>>>;

pub struct MessageLogs {
    folder: PathBuf,
    room: Room,
    open: Mutex<HashMap<String, Open>>,
    looked: Mutex<Option<Instant>>,
    readers: reading::Readers,
}

impl MessageLogs {
    pub fn open(folder: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&folder)?;
        let room = match vendetta_instance::var("VENDETTA_TEST_LOG_ROOM") {
            Ok(accept) => Room {
                accept: accept.parse().unwrap_or(0),
                delete: 0,
            },
            Err(_) => ROOM,
        };
        Ok(Self {
            folder,
            room,
            open: Mutex::default(),
            looked: Mutex::default(),
            readers: Default::default(),
        })
    }

    /// Runs `work` on `worker`'s copy. One that failed is opened anew by the next.
    fn with<T>(
        &self,
        worker: &str,
        work: impl FnOnce(&mut Copied) -> std::result::Result<T, Error>,
    ) -> std::result::Result<T, Error> {
        let open = lock(&self.open)
            .entry(worker.to_owned())
            .or_default()
            .clone();
        let mut open = lock(&open);
        let copied = match &mut *open {
            Some(copied) => copied,
            none => {
                let copied = none.insert(Copied::open(&self.folder.join(worker), self.room)?);
                if copied.short > 0 {
                    eprintln!(
                        "Coordinator: {} session files in worker {worker}'s copy were not whole; what is missing is asked for again",
                        copied.short
                    );
                }
                copied
            }
        };
        let done = work(copied);
        if let Err(error) = &done
            && !matches!(
                error,
                Error::NotNext | Error::DiskFull | Error::NoChat | Error::Gone
            )
        {
            *open = None;
        }
        done
    }

    /// Worker `id`'s own calls on its own copy.
    pub fn call(&self, id: &str, method: &str, params: Value) -> Result<Value> {
        match method {
            "log_at" => {
                let params: At = read(params, method)?;
                if let Some(rev) = params.heard {
                    self.with(id, |copied| copied.heard(rev))?;
                }
            }
            "log_copy" => {
                let params: Copy = read(params, method)?;
                match self.with(id, |copied| copied.take(&params.changes)) {
                    // The answer says where it stands, and that it is full.
                    Err(Error::NotNext | Error::DiskFull) => {}
                    taken => {
                        taken?;
                        self.readers.tell(id);
                    }
                }
            }
            "log_delete" => {
                let params: Delete = read(params, method)?;
                self.with(id, |copied| copied.delete(&params.gone))?;
                self.readers.tell(id);
                return Ok(json!({}));
            }
            "log_file" => {
                let params: File = read(params, method)?;
                let bytes = params
                    .data
                    .map(|data| STANDARD.decode(data))
                    .transpose()
                    .map_err(|_| unread(method))?;
                match self.with(id, |copied| {
                    copied.add_file(&params.hash, params.offset, bytes.as_deref())
                }) {
                    Err(Error::DiskFull) => {}
                    taken => taken?,
                }
                return Ok(json!({}));
            }
            "log_sums" => {
                let params: Asked = read(params, method)?;
                ensure!(params.chats.len() <= SUMS, "log_sums: too many chats");
                let sums = self.with(id, |copied| copied.sums(&params.chats))?;
                return Ok(serde_json::to_value(sums)?);
            }
            "log_session_at" => {
                let params: Session = read(params, method)?;
                let files = match self.with(id, |copied| {
                    if let Some(folder) = &params.folder {
                        copied.share_folder(&params.chat, folder)?;
                    }
                    copied.sent_files(params.owner())
                }) {
                    Err(Error::NoChat | Error::Gone) => None,
                    files => Some(files?),
                };
                return Ok(json!({"files": files, "folder": params.folder, "looks": true}));
            }
            "log_session_pieces" => {
                let params: SessionPieces = read(params, method)?;
                let pieces = self.with(id, |copied| {
                    copied.sent_pieces(params.of.owner(), &params.name)
                })?;
                return Ok(json!({ "pieces": pieces }));
            }
            "log_session_looked" => {
                let params: SessionLooked = read(params, method)?;
                let taken = match self.with(id, |copied| {
                    copied.looked(
                        &params.chat,
                        params.files,
                        params.left_out,
                        &GoesOn {
                            state: params.state,
                            said: params.said,
                        },
                    )
                }) {
                    Err(Error::NoChat | Error::Gone) => false,
                    noted => {
                        noted?;
                        true
                    }
                };
                return Ok(json!({ "taken": taken }));
            }
            "log_session_keep" => {
                let params: SessionKeep = read(params, method)?;
                let kept = self.with(id, |copied| {
                    copied.keep_shared(&params.chat, &params.folder, &params.names)
                });
                let taken = match kept {
                    Err(Error::NotNext | Error::NoChat | Error::Gone) => false,
                    kept => {
                        kept?;
                        true
                    }
                };
                return Ok(json!({ "taken": taken }));
            }
            "log_session_put" => {
                let params: SessionPut = read(params, method)?;
                let packed = params
                    .data
                    .map(|data| STANDARD.decode(data))
                    .transpose()
                    .map_err(|_| unread(method))?;
                let piece = packed.as_ref().map(|packed| NewPiece {
                    hash: &params.hash,
                    packed,
                });
                let put = self.with(id, |copied| {
                    copied.put_session(
                        params.of.owner(),
                        &params.name,
                        params.from,
                        piece.as_ref(),
                        params.modified,
                    )
                });
                let full = matches!(put, Err(Error::DiskFull));
                let taken = match put {
                    Err(Error::DiskFull | Error::NotNext | Error::NoChat | Error::Gone) => false,
                    put => {
                        put?;
                        true
                    }
                };
                return Ok(json!({"taken": taken, "full": full}));
            }
            "log_anew" => {
                eprintln!(
                    "Coordinator: worker {id}'s message log is another than before; a new copy begins"
                );
                self.with(id, Copied::begin_anew)?;
                self.readers.tell(id);
            }
            _ => bail!("Unknown method {method} on the coordinator's link"),
        }
        let stands = self.with(id, |copied| copied.answer())?;
        Ok(serde_json::to_value(stands)?)
    }

    /// Whether `worker`'s copy has a chat of this conversation.
    pub(super) fn holds(&self, worker: &str, harness: &str, conversation: &str) -> Result<bool> {
        // One without a copy is not to be given one.
        Ok(self.folder.join(worker).is_dir()
            && self.with(worker, |copied| copied.holds(harness, conversation))?)
    }

    /// Deletes `worker`'s chats of a conversation it has no more, or that went with it.
    pub(super) fn forget(&self, worker: &str, harness: &str, conversation: &str) -> Result<()> {
        // One without a copy is not to be given one.
        if self.folder.join(worker).is_dir() {
            self.with(worker, |copied| {
                copied.delete_conversation(harness, conversation)
            })?;
            self.readers.tell(worker);
        }
        Ok(())
    }

    /// The room that is left for what is not kept here.
    pub(super) fn room(&self) -> Room {
        self.room
    }

    /// Tells those who read that a log has something new.
    pub(super) fn tell(&self, worker: &str) {
        self.readers.tell(worker);
    }

    /// Whether the disk is to be looked at now.
    fn look(&self) -> bool {
        let mut looked = lock(&self.looked);
        let due = looked.is_none_or(|at| at.elapsed() >= LOOK) && self.room.accept > 0;
        if due {
            *looked = Some(Instant::now());
        }
        due
    }
}

#[derive(Deserialize)]
struct At {
    /// The change number of the last deletion here it has heard of.
    heard: Option<i64>,
}

#[derive(Deserialize)]
struct Copy {
    changes: Changes,
}

#[derive(Deserialize)]
struct Asked {
    chats: Vec<String>,
}

#[derive(Deserialize)]
struct Delete {
    gone: Vec<Gone>,
}

#[derive(Deserialize)]
struct File {
    hash: String,
    offset: u64,
    /// None when its worker has it no more.
    data: Option<String>,
}

#[derive(Deserialize)]
struct Session {
    chat: String,
    /// Asked of what is in the folder the chat shares with its project's others.
    folder: Option<String>,
}

impl Session {
    fn owner(&self) -> Owner<'_> {
        Owner {
            chat: &self.chat,
            folder: self.folder.as_deref(),
        }
    }
}

#[derive(Deserialize)]
struct SessionLooked {
    chat: String,
    files: u64,
    left_out: u64,
    /// The file it goes on from, where that is not the transcript, and the last message in it.
    #[serde(default)]
    state: Option<Value>,
    #[serde(default)]
    said: Option<i64>,
}

#[derive(Deserialize)]
struct SessionKeep {
    chat: String,
    folder: String,
    /// What is in it now.
    names: Vec<String>,
}

#[derive(Deserialize)]
struct SessionPieces {
    #[serde(flatten)]
    of: Session,
    name: String,
}

#[derive(Deserialize)]
struct SessionPut {
    #[serde(flatten)]
    of: Session,
    name: String,
    from: u64,
    /// Of the piece unpacked, and the piece; none when the file only ends sooner.
    #[serde(default)]
    hash: String,
    data: Option<String>,
    /// With the last piece.
    modified: Option<i64>,
}

fn read<T: DeserializeOwned>(params: Value, method: &str) -> Result<T> {
    serde_json::from_value(params).map_err(|_| unread(method))
}

fn unread(method: &str) -> anyhow::Error {
    anyhow!("{method}: its arguments could not be read")
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// A worker's `log_*` call.
pub(super) fn call(
    coordinator: &Coordinator,
    id: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    look_at_disk(coordinator, || coordinator.router.linked(id));

    if let "log_copy_of" | "log_copy_pieces" | "log_copy_part" = method {
        return giving::answer(coordinator, id, method, params);
    }
    let gone = match method {
        "log_delete" => read::<Delete>(params.clone(), method)?.gone,
        _ => Vec::new(),
    };
    let grew = match method {
        "log_copy" if super::groups::waits(coordinator) => {
            Vec::deserialize(&params["changes"]["chats"]).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let answer = coordinator.message_logs.call(id, method, params)?;
    super::groups::logs_grew(coordinator, id, &grew);
    let homes = coordinator.homes.version();
    for one in &gone {
        if let (Some(harness), Some(conversation)) = (&one.harness, &one.conversation) {
            let conversation = vendetta_protocol::logged_key(harness, conversation);
            for left in coordinator.homes.gone(&conversation, id)? {
                super::waiting_deletions::leave(coordinator, &left)?;
            }
        }
    }
    if coordinator.homes.version() != homes {
        super::homes::follow(coordinator)?;
    }
    super::waiting_deletions::copy_deleted(coordinator, id, &gone)?;
    if matches!(method, "log_delete" | "log_copy") {
        super::waiting_deletions::copy_changed(coordinator, id)?;
    }
    Ok(answer)
}

/// Tells the owner, through the worker at `link`, once when the coordinator's disk gets low and
/// once when nothing new is kept.
pub(super) fn look_at_disk(coordinator: &Coordinator, link: impl FnOnce() -> Option<Arc<Link>>) {
    if !coordinator.message_logs.look() {
        return;
    }
    let logs = &coordinator.message_logs;
    let watch = Watch::new(&logs.folder, logs.room.accept);
    let (fill, free) = match watch.look() {
        Ok(Some(news)) => news,
        Ok(None) => return,
        Err(error) => {
            eprintln!("Coordinator: its disk could not be looked at: {error}");
            return;
        }
    };
    let Some(link) = link() else {
        return;
    };
    let what = match fill {
        Fill::Full => "Chats are not copied to it until there is room; the computers keep them.",
        _ => "Copies of chats are kept there until you delete them.",
    };
    let free = free as f64 / 1e9;
    let groups = match coordinator.groups.is_on() && fill == Fill::Full {
        true => " Group chats take no messages.",
        false => "",
    };
    let text = format!("The coordinator has {free:.1} GB of disk left. {what}{groups}");
    alert(link, text, json!({"kind": "resources"}), move || {
        if let Err(error) = watch.told(fill) {
            eprintln!("Coordinator: that its disk is low is not noted: {error}");
        }
    });
}

/// Alerts the owner through a worker, on a thread of its own: that worker may be waiting for an
/// answer here. `then` runs once it did.
pub(super) fn alert(
    link: Arc<Link>,
    text: String,
    target: Value,
    then: impl FnOnce() + Send + 'static,
) {
    let params = json!({"text": text, "computer": "Coordinator", "target": target});
    call_alert(link, params, then);
}

/// [`alert`] with all its parameters given.
pub(super) fn call_alert(link: Arc<Link>, params: Value, then: impl FnOnce() + Send + 'static) {
    let spawned = vendetta_instance::Builder::new()
        .name("coordinator alert".into())
        .spawn(move || {
            let alerted = link
                .lease()
                .and_then(|mut lease| lease.call("alert", params, Duration::from_secs(20)));
            match alerted {
                Ok(_) => then(),
                Err(error) => eprintln!("Coordinator: an alert was not set: {error:#}"),
            }
        });
    if let Err(error) = spawned {
        eprintln!("Coordinator: an alert was not set: {error}");
    }
}
