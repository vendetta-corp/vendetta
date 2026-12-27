//! The copies of the workers' message logs with their session files, a folder a worker, and the
//! deletions that wait for a worker that is off (docs/dev/coordinator.md).
//!
//! A worker writes its own copy, on its link, and nobody else's; no call reads one. Each batch
//! comes with the place it follows on, so what is lost or comes twice shows at once. Errors and
//! printed lines name workers and counts, never what a chat says: a batch that cannot be read is
//! refused without the parser's words, which quote it.

use super::{
    link::{Link, Unsent},
    serve::Coordinator,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use vendetta_message_log::{Changes, Copied, Error, Fill, Gone, NewPiece, Room, Watch};
use vendetta_protocol::{
    WORKER_STARTING, conversation_identity, rpc::teams::AgentDeleted, worker_identity,
};
use vendetta_protocol_rt::Uncertain;

/// Below this much free no rows and files are taken, so the coordinator's own state still fits; and
/// below twice this no session files, so that the messages go on longest.
/// Each copy sets a little aside for deleting.
const ROOM: Room = Room {
    accept: 2_000_000_000,
    delete: 20_000_000,
};
/// How often the disk is looked at, while there is something to copy.
const LOOK: Duration = Duration::from_secs(60);
/// The most deletions that wait.
const WAITING: usize = 8192;
/// How long a worker has to delete one: it may have to stop the agent first.
const DELETE: Duration = Duration::from_secs(120);
/// How often it is asked on one link, and how long after it did not answer.
const ASKS: u32 = 5;
const ASK_AGAIN: Duration = Duration::from_secs(10);

/// A copy, once its worker or the owner needed it.
type Open = Arc<Mutex<Option<Copied>>>;

pub struct MessageLogs {
    folder: PathBuf,
    room: Room,
    open: Mutex<HashMap<String, Open>>,
    /// Saved in `deletions.json`.
    waiting: Mutex<Vec<Deletion>>,
    looked: Mutex<Option<Instant>>,
}

/// An agent the owner deleted while its worker was off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Deletion {
    worker: String,
    /// Its conversation, as its worker names it.
    agent: String,
    exited: bool,
    /// When the owner deleted it.
    at_ms: i64,
    /// The worker kept it, and has not sent its chat again yet.
    #[serde(default)]
    refused: bool,
}

impl Deletion {
    fn conversation(&self) -> Option<(String, String)> {
        let (harness, session) = conversation_identity(&self.agent)?;
        Some((harness.to_owned(), session.to_owned()))
    }

    fn names(&self, gone: &Gone) -> bool {
        self.conversation().is_some_and(|(harness, session)| {
            gone.harness.as_deref() == Some(&harness)
                && gone.conversation.as_deref() == Some(&session)
        })
    }
}

impl MessageLogs {
    pub fn open(folder: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&folder)?;
        let waiting = vendetta_protocol_rt::load_json(&deletions(&folder), super::MAX_STATE)?;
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
            waiting: Mutex::new(waiting),
            looked: Mutex::default(),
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

    fn change<T>(&self, change: impl FnOnce(&mut Vec<Deletion>) -> T) -> Result<T> {
        let mut waiting = lock(&self.waiting);
        let mut next = waiting.clone();
        let answer = change(&mut next);
        if next != *waiting {
            let raw = serde_json::to_vec(&next)?;
            vendetta_protocol_rt::write_private(&deletions(&self.folder), &raw)?;
            *waiting = next;
        }
        Ok(answer)
    }

    fn waiting(&self, worker: &str) -> Vec<Deletion> {
        let waiting = lock(&self.waiting);
        let own = waiting.iter().filter(|one| one.worker == worker);
        own.cloned().collect()
    }

    /// Worker `id`'s own calls on its own copy.
    pub fn call(&self, id: &str, method: &str, params: Value) -> Result<Value> {
        match method {
            "log_at" => {
                let params: At = read(params, method)?;
                if !params.again.is_empty() {
                    self.change(|waiting| {
                        waiting.retain(|one| {
                            !(one.worker == id
                                && one.refused
                                && one
                                    .conversation()
                                    .is_some_and(|named| params.again.contains(&named)))
                        });
                    })?;
                }
                if let Some(rev) = params.heard {
                    self.with(id, |copied| copied.heard(rev))?;
                }
            }
            "log_copy" => {
                let params: Copy = read(params, method)?;
                match self.with(id, |copied| copied.take(&params.changes)) {
                    // The answer says where it stands, and that it is full.
                    Err(Error::NotNext | Error::DiskFull) => {}
                    taken => taken?,
                }
            }
            "log_delete" => {
                let params: Delete = read(params, method)?;
                self.with(id, |copied| copied.delete(&params.gone))?;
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
            "log_session_at" => {
                let params: Session = read(params, method)?;
                let files = match self.with(id, |copied| copied.session_files(&params.chat)) {
                    Err(Error::NoChat | Error::Gone) => None,
                    files => Some(files?),
                };
                return Ok(json!({ "files": files }));
            }
            "log_session_pieces" => {
                let params: SessionPieces = read(params, method)?;
                let pieces = self.with(id, |copied| {
                    copied.session_pieces(&params.chat, &params.name)
                })?;
                return Ok(json!({ "pieces": pieces }));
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
                        &params.chat,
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
            }
            _ => bail!("Unknown method {method} on the coordinator's link"),
        }
        let mut stands = self.with(id, |copied| copied.answer())?;
        let waiting = self.waiting(id);
        // Of these it is asked by itself (`linked`), and may keep them. Those after one are told
        // after it: hearing of a deletion is hearing of all before.
        let asked = |gone: &Gone| waiting.iter().any(|one| one.names(gone));
        if let Some(first) = stands.gone.iter().position(asked) {
            stands.gone.truncate(first);
        }
        let refused = waiting.iter().filter(|one| one.refused);
        stands.again = refused.filter_map(Deletion::conversation).collect();
        Ok(serde_json::to_value(stands)?)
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
    /// The conversations it sends again now, as it was asked to.
    #[serde(default)]
    again: Vec<(String, String)>,
    /// The change number of the last deletion here it has heard of.
    heard: Option<i64>,
}

#[derive(Deserialize)]
struct Copy {
    changes: Changes,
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
}

#[derive(Deserialize)]
struct SessionPieces {
    chat: String,
    name: String,
}

#[derive(Deserialize)]
struct SessionPut {
    chat: String,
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

fn deletions(folder: &Path) -> PathBuf {
    folder.join("deletions.json")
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
    if coordinator.message_logs.look() {
        watch_disk(coordinator, id);
    }
    coordinator.message_logs.call(id, method, params)
}

/// Tells the owner, through worker `id`, once when the coordinator's disk gets low and once when
/// the copies stop.
fn watch_disk(coordinator: &Coordinator, id: &str) {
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
    let Ok(link) = coordinator.router.link(id) else {
        return;
    };
    let what = match fill {
        Fill::Full => "Chats are not copied to it until there is room; the computers keep them.",
        _ => "Copies of chats are kept there until you delete them.",
    };
    let free = free as f64 / 1e9;
    let text = format!("The coordinator has {free:.1} GB of disk left. {what}");
    alert(link, text, move || {
        if let Err(error) = watch.told(fill) {
            eprintln!("Coordinator: that its disk is low is not noted: {error}");
        }
    });
}

/// Alerts the owner through a worker, on a thread of its own: that worker may be waiting for an
/// answer here. `then` runs once it did.
fn alert(link: Arc<Link>, text: String, then: impl FnOnce() + Send + 'static) {
    let spawned = vendetta_instance::Builder::new()
        .name("coordinator alert".into())
        .spawn(move || {
            let alerted = link.lease().and_then(|mut lease| {
                lease.call("alert", json!({ "text": text }), Duration::from_secs(20))
            });
            match alerted {
                Ok(_) => then(),
                Err(error) => eprintln!("Coordinator: an alert was not set: {error:#}"),
            }
        });
    if let Err(error) = spawned {
        eprintln!("Coordinator: an alert was not set: {error}");
    }
}

/// `fleet_delete_later`: the owner deletes an agent whose worker is not linked. Its copies go now,
/// and the worker deletes it once it links.
pub(super) fn delete_later(coordinator: &Coordinator, params: &Value) -> Result<Value> {
    let key = params["agent"].as_str().unwrap_or_default();
    let (worker, agent) = worker_identity(key).context("It names no worker's agent")?;
    let (harness, session) =
        conversation_identity(agent).context("It names no agent's conversation")?;
    ensure!(
        coordinator.registry.is_owner_worker(worker),
        "Its worker is not one of the owner's"
    );
    ensure!(
        coordinator.router.link(worker).is_err(),
        "Its worker is linked now"
    );
    let logs = &coordinator.message_logs;
    ensure!(
        lock(&logs.waiting).len() < WAITING,
        "Too many deletions wait"
    );
    // One without a copy has nothing to delete, and is not to be given one.
    if logs.folder.join(worker).is_dir() {
        logs.with(worker, |copied| {
            copied.delete_conversation(harness, session)
        })?;
    }
    let deletion = Deletion {
        worker: worker.to_owned(),
        agent: agent.to_owned(),
        exited: params["exited"] == true,
        at_ms: now_ms(),
        refused: false,
    };
    logs.change(|waiting| {
        waiting.retain(|one| !(one.worker == deletion.worker && one.agent == deletion.agent));
        waiting.push(deletion);
    })?;
    // It may have linked meanwhile, and been asked for those before.
    if let Ok(link) = coordinator.router.link(worker) {
        linked(&coordinator.message_logs, worker, link);
    }
    Ok(json!({}))
}

/// Has worker `id`, linked now, delete what the owner deleted while it was off.
pub(super) fn linked(logs: &Arc<MessageLogs>, id: &str, link: Arc<Link>) {
    let (logs, id) = (logs.clone(), id.to_owned());
    let spawned = vendetta_instance::Builder::new()
        .name("coordinator deletions".into())
        .spawn(move || {
            let mut waiting = logs.waiting(&id);
            waiting.retain(|deletion| !deletion.refused);
            if waiting.is_empty() {
                return;
            }
            for deletion in waiting {
                if let Err(error) = delete_there(&logs, &link, &deletion) {
                    // It waits for the next link.
                    eprintln!("Coordinator: a deletion on worker {id} waits: {error:#}");
                }
            }
            // It asks again what to do: send one it kept, or hear of the deletions after these.
            link.event(&vendetta_protocol::Event::Deletions);
        });
    if let Err(error) = spawned {
        eprintln!("Coordinator: a worker's deletions wait: {error}");
    }
}

fn now_ms() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as i64)
}

/// Asks a worker to delete one, again where it did not answer. An error is that the link ended.
fn ask(link: &Arc<Link>, deletion: &Deletion) -> Result<Result<Value>> {
    for no in 0..ASKS {
        if no > 0 {
            std::thread::sleep(vendetta_protocol::timer("DELETION_AGAIN", ASK_AGAIN));
        }
        // The owner asked, as only they can.
        let error = match link.lease_for_caller(true) {
            Ok(mut lease) => {
                // Its clock may differ, and so may this one from what it was then.
                let behind = vendetta_protocol::deadline("DELETION_CLOCK_BEHIND", Duration::ZERO);
                let now = now_ms() - behind.as_millis() as i64;
                let ago = now.saturating_sub(deletion.at_ms);
                let asked = json!({
                    "agent": deletion.agent, "exited": deletion.exited, "asked_ms_ago": ago,
                    "asked_at_ms": deletion.at_ms,
                });
                let timeout = vendetta_protocol::deadline("DELETION", DELETE);
                match lease.call("delete_agent", asked, timeout) {
                    Err(error)
                        if error.is::<Uncertain>()
                            || error.is::<Unsent>()
                            || error.to_string().starts_with(WORKER_STARTING) =>
                    {
                        error
                    }
                    answer => return Ok(answer),
                }
            }
            Err(error) => error,
        };
        ensure!(!link.closed(), error);
    }
    Ok(Err(anyhow!("It gave no answer {ASKS} times")))
}

fn delete_there(logs: &MessageLogs, link: &Arc<Link>, deletion: &Deletion) -> Result<()> {
    let answer = ask(link, deletion)?.and_then(|answer| {
        let answer: AgentDeleted = serde_json::from_value(answer)?;
        Ok((!answer.deleted).then(|| answer.reason.unwrap_or_else(|| "It was refused".into())))
    });
    let kept = match answer {
        Ok(kept) => kept,
        // It is there no more.
        Err(error) if error.to_string().starts_with("unknown_agent") => None,
        // Why may name files, and stays here.
        Err(error) => {
            eprintln!(
                "Coordinator: worker {} could not delete an agent: {error:#}",
                deletion.worker
            );
            Some("It could not be deleted there".into())
        }
    };
    let Some(reason) = kept else {
        return logs.change(|waiting| waiting.retain(|one| one != deletion));
    };
    if let Some((harness, session)) = deletion.conversation()
        && logs.folder.join(&deletion.worker).is_dir()
    {
        logs.with(&deletion.worker, |copied| {
            copied.take_again(&harness, &session)
        })?;
    }
    logs.change(|waiting| {
        for one in waiting.iter_mut().filter(|one| *one == deletion) {
            one.refused = true;
        }
    })?;
    let reason = match reason.strip_prefix("It ") {
        Some(rest) => format!("it {rest}"),
        None => reason,
    };
    let reason: String = reason.chars().take(200).collect();
    let text = format!(
        "Not deleted: {reason}; delete it again to remove it. You deleted it while its computer was off."
    );
    alert(link.clone(), text, || {});
    Ok(())
}
