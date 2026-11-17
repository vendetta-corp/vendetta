//! What became of each prompt the worker accepted for an agent: waiting until
//! it is in the agent's input, then read, or dropped when the agent will never
//! read it; and who sent it. Ids, states, and origins with no text: a hash
//! stands in for a prompt a transcript must show. Deliveries are kept in
//! memory; who sent the newest prompts others sent is saved across restarts.

use crate::agents::discovery::Agent;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::PathBuf;
use vendetta_protocol::Provider;

/// Waiting prompts kept; the oldest past this is forgotten.
const MAX_WAITING: usize = 256;
/// Read and dropped prompts kept for a reread.
const MAX_SETTLED: usize = 64;
/// Prompts whose delivery is not followed, kept for their origin.
const MAX_UNTRACKED: usize = 64;
/// Origins of prompts others sent, remembered across restarts.
const MAX_REMEMBERED: usize = 1024;
/// The saved origins' file and its size limit.
const REMEMBERED_FILE: &str = "prompt-origins.json";
const MAX_REMEMBERED_BYTES: u64 = 2 * 1024 * 1024;
/// Transcript bytes read past a waiting prompt's offset in one pass.
const MAX_READ: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Delivery {
    Waiting,
    Read,
    Dropped,
}

pub(crate) use vendetta_protocol::rpc::conversation::{Origin, OriginKind, Via};

/// This worker's prompts, for the in-process controls that send them (the
/// relay, briefs, schedules run from the worker) as its connections do.
static INSTALLED: std::sync::OnceLock<std::sync::Arc<std::sync::Mutex<Prompts>>> =
    std::sync::OnceLock::new();

/// Makes `prompts` the worker's own; once per process.
pub(crate) fn install(prompts: std::sync::Arc<std::sync::Mutex<Prompts>>) {
    let _ = INSTALLED.set(prompts);
}

/// The worker's prompts, in the worker's process.
pub(crate) fn installed() -> Option<std::sync::Arc<std::sync::Mutex<Prompts>>> {
    INSTALLED.get().cloned()
}

/// The worker's prompt activity by conversation (see [`Prompts::activity`]);
/// none outside the worker.
pub(super) fn activity() -> HashMap<String, (i64, bool)> {
    installed()
        .map(|prompts| {
            prompts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .activity()
        })
        .unwrap_or_default()
}

/// Tells the worker who sent a prompt this process submitted outside it
/// (the scheduler's runs), by its text's hash. Shown only: never retried.
pub(crate) fn record_elsewhere(conversation_key: &str, text: &str, origin: &Origin) {
    let result = (|| -> Result<()> {
        let client = vendetta_protocol::Client::connect(
            &vendetta_protocol::socket_path()?,
            "vendetta-prompts",
        )?;
        client.request_timeout(
            &vendetta_protocol::rpc::conversation::RecordPrompt {
                conversation_key: conversation_key.to_owned(),
                text_hash: vendetta_protocol::reference::prompt_hash(text),
                origin: origin.clone(),
            },
            std::time::Duration::from_secs(5),
        )?;
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("Prompt origin not recorded: {error:#}");
    }
}

/// The agent process a prompt went to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Target {
    pub(crate) boot: String,
    pub(crate) provider: Provider,
    pub(crate) pid: u32,
    pub(crate) start: String,
    pub(crate) session_id: String,
    pub(crate) conversation_key: String,
}

/// How the worker learns a waiting prompt's fate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Watch {
    /// The Claude Mod names it by its helper's command id.
    Claude { command: String },
    /// The session's transcript shows it as user input past `offset`; a
    /// session with no transcript yet is found, and read from its start, later.
    Transcript {
        path: Option<PathBuf>,
        offset: u64,
        digest: u64,
    },
}

impl Watch {
    /// A transcript watch from the session file's length now, taken before
    /// the prompt is sent; none for a provider whose transcript is not read.
    pub(crate) fn transcript(target: &Target, text: &str) -> Option<Self> {
        // The Claude Mod reports its prompts' fates itself.
        if !target.provider.has_transcripts()
            || target.provider.has_mod()
            || target.session_id.is_empty()
        {
            return None;
        }
        let path = session_file(target);
        let offset = match &path {
            Some(path) => std::fs::metadata(path).ok()?.len(),
            None => 0,
        };
        Some(Self::Transcript {
            path,
            offset,
            digest: digest(text),
        })
    }
}

/// The session's transcript, by the file the lifecycle journal recorded for
/// the process, else by its id.
fn session_file(target: &Target) -> Option<PathBuf> {
    let hint = crate::chooser::history::session_file(
        &target.boot,
        target.provider.as_str(),
        target.pid,
        &target.start,
        &target.session_id,
    );
    crate::agents::providers::resolve_session_file(
        target.provider,
        &target.session_id,
        hint.as_deref(),
    )
    .ok()?
}

fn digest(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.trim().hash(&mut hasher);
    hasher.finish()
}

struct Prompt {
    id: String,
    conversation_key: String,
    /// The process it went to, for a prompt whose delivery is followed.
    target: Option<Target>,
    /// None when its delivery is not followed.
    delivery: Option<Delivery>,
    changed_ms: i64,
    watch: Option<Watch>,
    origin: Origin,
    text_hash: String,
}

impl Prompt {
    fn waiting(&self) -> bool {
        self.delivery == Some(Delivery::Waiting)
    }
}

/// Who sent a prompt someone other than the owner sent, by its text's hash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Remembered {
    conversation_key: String,
    text_hash: String,
    origin: Origin,
    changed_ms: i64,
}

#[derive(Default)]
pub(crate) struct Prompts {
    prompts: VecDeque<Prompt>,
    next: u64,
    /// When this worker started, so ids are not reused across restarts.
    epoch: i64,
    /// The newest origins of prompts others sent, oldest first.
    remembered: VecDeque<Remembered>,
    /// Where they are saved; none keeps them in memory only.
    directory: Option<PathBuf>,
    /// They changed since they were last saved.
    unsaved: bool,
}

impl Prompts {
    /// Records an accepted prompt, who sent it, and the hash of its text,
    /// following its delivery when there is one; its id.
    pub(crate) fn track(
        &mut self,
        target: Target,
        delivery: Option<Delivery>,
        watch: Option<Watch>,
        origin: Origin,
        text: &str,
        now: i64,
    ) -> String {
        let id = self.add(Prompt {
            id: String::new(),
            conversation_key: target.conversation_key.clone(),
            target: Some(target),
            delivery,
            changed_ms: now,
            watch: (delivery == Some(Delivery::Waiting))
                .then_some(watch)
                .flatten(),
            origin,
            text_hash: vendetta_protocol::reference::prompt_hash(text),
        });
        self.trim();
        id
    }

    /// Records who sent a prompt another process submitted, by its text's
    /// hash; its delivery is not followed. Its id.
    pub(crate) fn record(
        &mut self,
        conversation_key: String,
        text_hash: String,
        origin: Origin,
        now: i64,
    ) -> String {
        let id = self.add(Prompt {
            id: String::new(),
            conversation_key,
            target: None,
            delivery: None,
            changed_ms: now,
            watch: None,
            origin,
            text_hash,
        });
        self.trim();
        id
    }

    fn add(&mut self, mut prompt: Prompt) -> String {
        if self.epoch == 0 {
            self.epoch = prompt.changed_ms;
        }
        if prompt.origin.kind != OriginKind::Owner {
            self.remember(Remembered {
                conversation_key: prompt.conversation_key.clone(),
                text_hash: prompt.text_hash.clone(),
                origin: prompt.origin.clone(),
                changed_ms: prompt.changed_ms,
            });
        }
        self.next += 1;
        prompt.id = format!("{:x}-{}", self.epoch, self.next);
        let id = prompt.id.clone();
        self.prompts.push_back(prompt);
        id
    }

    fn trim(&mut self) {
        self.trim_where(Prompt::waiting, MAX_WAITING);
        self.trim_where(
            |p| matches!(p.delivery, Some(Delivery::Read | Delivery::Dropped)),
            MAX_SETTLED,
        );
        self.trim_where(|p| p.delivery.is_none(), MAX_UNTRACKED);
    }

    /// Forgets the least recently changed of those `matches` past `limit`.
    fn trim_where(&mut self, matches: impl Fn(&Prompt) -> bool, limit: usize) {
        let mut count = self.prompts.iter().filter(|p| matches(p)).count();
        while count > limit {
            let index = self
                .prompts
                .iter()
                .enumerate()
                .filter(|(_, p)| matches(p))
                .min_by_key(|(_, p)| p.changed_ms)
                .map(|(index, _)| index)
                .unwrap();
            self.prompts.remove(index);
            count -= 1;
        }
    }

    fn remember(&mut self, remembered: Remembered) {
        // The same prompt again is only newer.
        self.remembered.retain(|kept| {
            (&kept.conversation_key, &kept.text_hash, &kept.origin)
                != (
                    &remembered.conversation_key,
                    &remembered.text_hash,
                    &remembered.origin,
                )
        });
        self.remembered.push_back(remembered);
        while self.remembered.len() > MAX_REMEMBERED {
            self.remembered.pop_front();
        }
        self.unsaved = true;
    }

    /// Saves who sent the prompts others send in `directory`, and reads back
    /// what an earlier worker saved there. Unreadable is none.
    pub(crate) fn remember_in(&mut self, directory: PathBuf) {
        match read_remembered(&directory) {
            Ok(saved) => {
                for remembered in saved {
                    self.remember(remembered);
                }
            }
            Err(error) => eprintln!("Saved prompt origins unreadable: {error:#}"),
        }
        self.directory = Some(directory);
        self.unsaved = false;
    }

    /// One conversation's prompts, as [`Self::list`] lists them, and the
    /// origins remembered for it that no listed prompt already names.
    pub(crate) fn list_for(&self, conversation_key: &str) -> Vec<Value> {
        let mut listed: Vec<Value> = self
            .list()
            .into_iter()
            .filter(|prompt| prompt["conversation_key"] == conversation_key)
            .collect();
        for (index, kept) in self.remembered.iter().enumerate().rev() {
            if kept.conversation_key != conversation_key
                || listed.iter().any(|prompt| {
                    prompt["text_hash"] == kept.text_hash.as_str()
                        && prompt["origin"] == json!(kept.origin)
                })
            {
                continue;
            }
            listed.push(json!({"prompt": format!("kept-{index}"),
                "conversation_key": kept.conversation_key, "changed_ms": kept.changed_ms,
                "origin": kept.origin, "text_hash": kept.text_hash}));
        }
        listed.sort_by_key(|prompt| std::cmp::Reverse(prompt["changed_ms"].as_i64()));
        listed
    }

    /// Each conversation's newest prompt change and whether a prompt still
    /// waits for it to read.
    pub(super) fn activity(&self) -> HashMap<String, (i64, bool)> {
        let mut activity: HashMap<String, (i64, bool)> = HashMap::new();
        for prompt in &self.prompts {
            let seen = activity.entry(prompt.conversation_key.clone()).or_default();
            seen.0 = seen.0.max(prompt.changed_ms);
            seen.1 |= prompt.waiting();
        }
        activity
    }

    /// Every waiting prompt and the newest settled and untracked, the most
    /// recently changed first.
    pub(crate) fn list(&self) -> Vec<Value> {
        let mut prompts: Vec<&Prompt> = self.prompts.iter().collect();
        prompts.sort_by_key(|p| std::cmp::Reverse(p.changed_ms));
        prompts
            .into_iter()
            .map(|p| {
                let mut listed = json!({"prompt": p.id,
                    "conversation_key": p.conversation_key,
                    "changed_ms": p.changed_ms, "origin": p.origin, "text_hash": p.text_hash});
                if let Some(delivery) = p.delivery {
                    listed["delivery"] = json!(delivery);
                }
                listed
            })
            .collect()
    }

    fn waiting(&self) -> Vec<(String, Target, Option<Watch>)> {
        self.prompts
            .iter()
            .filter(|p| p.waiting())
            .filter_map(|p| Some((p.id.clone(), p.target.clone()?, p.watch.clone())))
            .collect()
    }

    /// Applies what one pass learned; true when a delivery changed.
    fn apply(&mut self, learned: Vec<Learned>, now: i64) -> bool {
        let mut changed = false;
        for learned in learned {
            let Some(prompt) = self
                .prompts
                .iter_mut()
                .find(|p| p.id == learned.id && p.waiting())
            else {
                continue;
            };
            if let (
                Some((path, offset)),
                Some(Watch::Transcript {
                    path: was,
                    offset: at,
                    ..
                }),
            ) = (learned.offset, prompt.watch.as_mut())
            {
                *was = Some(path);
                *at = offset;
            }
            if let Some(delivery) = learned.delivery {
                prompt.delivery = Some(delivery);
                prompt.changed_ms = now;
                prompt.watch = None;
                changed = true;
            }
        }
        if changed {
            self.trim();
        }
        changed
    }
}

struct Learned {
    id: String,
    delivery: Option<Delivery>,
    /// The transcript and how far it was read.
    offset: Option<(PathBuf, u64)>,
}

/// One pass over the waiting prompts, reading outside the lock; true when a
/// delivery changed, for a `prompts` event.
pub(crate) fn refresh(prompts: &std::sync::Mutex<Prompts>) -> bool {
    let waiting = prompts.lock().unwrap().waiting();
    if waiting.is_empty() {
        return false;
    }
    let learned = observe(&waiting);
    prompts
        .lock()
        .unwrap()
        .apply(learned, chrono::Utc::now().timestamp_millis())
}

fn observe(waiting: &[(String, Target, Option<Watch>)]) -> Vec<Learned> {
    let mut claude: HashMap<&Target, Option<Vec<(String, Delivery)>>> = HashMap::new();
    let mut learned = Vec::new();
    for (id, target, watch) in waiting {
        // Only a live process can still read it.
        if crate::agents::discovery::process_start(target.pid) != target.start {
            learned.push(Learned {
                id: id.clone(),
                delivery: Some(Delivery::Dropped),
                offset: None,
            });
            continue;
        }
        match watch {
            Some(Watch::Claude { command }) => {
                let fates = claude
                    .entry(target)
                    .or_insert_with(|| claude_fates(target).ok());
                let delivery = fates.as_ref().and_then(|fates| {
                    fates
                        .iter()
                        .find(|(fate, _)| fate == command)
                        .map(|(_, delivery)| *delivery)
                });
                learned.push(Learned {
                    id: id.clone(),
                    delivery: delivery.filter(|d| *d != Delivery::Waiting),
                    offset: None,
                });
            }
            Some(Watch::Transcript {
                path,
                offset,
                digest,
            }) => {
                let Some(path) = path.clone().or_else(|| session_file(target)) else {
                    continue;
                };
                let (read, offset) = transcript_shows(target.provider, &path, *offset, *digest)
                    .unwrap_or((false, *offset));
                learned.push(Learned {
                    id: id.clone(),
                    delivery: read.then_some(Delivery::Read),
                    offset: Some((path, offset)),
                });
            }
            None => {}
        }
    }
    learned
}

fn claude_fates(target: &Target) -> Result<Vec<(String, Delivery)>> {
    let agent = Agent {
        provider: target.provider,
        title: String::new(),
        pid: target.pid,
        session_id: target.session_id.clone(),
        state: vendetta_protocol::State::Unknown,
        question_pending: false,
        detail: String::new(),
        updated_ms: 0,
        source: String::new(),
        cwd: String::new(),
    };
    crate::agents::interactive::deliveries(&agent, &target.start)
}

/// Whether the transcript past `offset` has a user-input record whose text
/// hashes to `digest`, and the offset past its last whole line read.
fn transcript_shows(
    provider: Provider,
    path: &std::path::Path,
    offset: u64,
    digest: u64,
) -> Result<(bool, u64)> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    // A transcript rewritten shorter is read again from its start.
    let offset = if length < offset { 0 } else { offset };
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = std::io::BufReader::new(file.take(MAX_READ));
    let mut at = offset;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 || line.last() != Some(&b'\n') {
            return Ok((false, at));
        }
        at += read as u64;
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if user_text(provider, &record).is_some_and(|text| self::digest(&text) == digest) {
            return Ok((true, at));
        }
    }
}

/// Saves the remembered origins when they changed and have a directory.
pub(crate) fn save(prompts: &std::sync::Mutex<Prompts>) {
    let (directory, remembered) = {
        let mut prompts = prompts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(directory) = prompts.directory.clone().filter(|_| prompts.unsaved) else {
            return;
        };
        prompts.unsaved = false;
        (directory, prompts.remembered.clone())
    };
    if let Err(error) = write_remembered(&directory, &remembered) {
        eprintln!("Prompt origins not saved: {error:#}");
        prompts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .unsaved = true;
    }
}

fn read_remembered(directory: &std::path::Path) -> Result<Vec<Remembered>> {
    let file = match vendetta_protocol::open_state_file(directory, REMEMBERED_FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Vec::new());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(MAX_REMEMBERED_BYTES + 1).read_to_end(&mut raw)?;
    anyhow::ensure!(
        raw.len() as u64 <= MAX_REMEMBERED_BYTES,
        "Saved prompt origins exceed their size limit"
    );
    Ok(serde_json::from_slice(&raw)?)
}

fn write_remembered(directory: &std::path::Path, remembered: &VecDeque<Remembered>) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    vendetta_protocol::private_state_directory(directory)?;
    let raw = serde_json::to_vec(remembered)?;
    let temporary = directory.join(format!(
        "{}.prompt-origins.tmp",
        vendetta_protocol::process::uuid()?
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(&raw)?;
        file.sync_all()?;
        std::fs::rename(&temporary, directory.join(REMEMBERED_FILE))?;
        std::fs::File::open(directory)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

/// The text of a user-input record: Codex's `user_message` event, or an omp
/// user message, steering included.
fn user_text(provider: Provider, record: &Value) -> Option<String> {
    match provider {
        Provider::Codex => (record["type"] == "event_msg"
            && record["payload"]["type"] == "user_message")
            .then(|| record["payload"]["message"].as_str().map(str::to_owned))
            .flatten(),
        Provider::Omp => {
            let message = &record["message"];
            if record["type"] != "message" || message["role"] != "user" {
                return None;
            }
            match &message["content"] {
                Value::String(text) => Some(text.clone()),
                Value::Array(parts) => Some(
                    parts
                        .iter()
                        .filter(|part| part["type"] == "text")
                        .filter_map(|part| part["text"].as_str())
                        .collect::<Vec<_>>()
                        .join(""),
                ),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use vendetta_protocol::reference::prompt_hash;

    fn target(pid: u32, start: &str, provider: Provider) -> Target {
        Target {
            boot: "boot".into(),
            provider,
            pid,
            start: start.into(),
            session_id: "session".into(),
            conversation_key: "conversation".into(),
        }
    }

    fn own() -> (u32, String) {
        let pid = std::process::id();
        (pid, crate::agents::discovery::process_start(pid))
    }

    #[test]
    fn a_prompt_reads_once_its_transcript_shows_it_as_user_input() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        std::fs::write(
            &path,
            json!({"type":"message","message":{"role":"user","content":"look again"}}).to_string()
                + "\n",
        )
        .unwrap();
        let (pid, start) = own();
        let target = target(pid, &start, Provider::Omp);
        let offset = std::fs::metadata(&path).unwrap().len();
        let prompts = std::sync::Mutex::new(Prompts::default());
        let watch = Watch::Transcript {
            path: Some(path.clone()),
            offset,
            digest: digest("look again"),
        };
        let id = prompts.lock().unwrap().track(
            target,
            Some(Delivery::Waiting),
            Some(watch),
            Origin::owner(),
            "look again",
            1,
        );
        // The same words before the prompt was sent are not it.
        assert!(!refresh(&prompts));
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"message","message":{"role":"assistant","content":"look again"}})
        )
        .unwrap();
        write!(file, "{}", json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":"look again\n"}]}})).unwrap();
        // A line still being written is not read.
        assert!(!refresh(&prompts));
        writeln!(file).unwrap();
        assert!(refresh(&prompts));
        let list = prompts.lock().unwrap().list();
        assert_eq!(list[0]["prompt"], id);
        assert_eq!(list[0]["delivery"], "read");
        assert_eq!(list[0]["conversation_key"], "conversation");
        assert!(!refresh(&prompts));
    }

    #[test]
    fn codex_user_messages_count_and_other_records_do_not() {
        let line = json!({"type":"event_msg","payload":{"type":"user_message","message":"Fix it"}});
        assert_eq!(user_text(Provider::Codex, &line).as_deref(), Some("Fix it"));
        let item =
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[]}});
        assert_eq!(user_text(Provider::Codex, &item), None);
        assert_eq!(user_text(Provider::Claude, &line), None);
    }

    #[test]
    fn a_waiting_prompt_whose_process_ended_is_dropped() {
        let prompts = std::sync::Mutex::new(Prompts::default());
        let id = prompts.lock().unwrap().track(
            target(u32::MAX - 1, "1", Provider::Claude),
            Some(Delivery::Waiting),
            Some(Watch::Claude {
                command: "a".repeat(32),
            }),
            Origin::owner(),
            "text",
            1,
        );
        let read = prompts.lock().unwrap().track(
            target(u32::MAX - 1, "1", Provider::Claude),
            Some(Delivery::Read),
            None,
            Origin::owner(),
            "text",
            2,
        );
        assert!(refresh(&prompts));
        let list = prompts.lock().unwrap().list();
        let delivery =
            |id: &str| list.iter().find(|p| p["prompt"] == id).unwrap()["delivery"].clone();
        assert_eq!(delivery(&id), "dropped");
        assert_eq!(delivery(&read), "read");
    }

    #[test]
    fn waiting_and_settled_prompts_are_bounded() {
        let mut prompts = Prompts::default();
        let (pid, start) = own();
        for n in 0..300 {
            prompts.track(
                target(pid, &start, Provider::Gemini),
                Some(Delivery::Waiting),
                None,
                Origin::owner(),
                "text",
                n,
            );
        }
        for n in 0..100 {
            prompts.track(
                target(pid, &start, Provider::Gemini),
                Some(Delivery::Read),
                None,
                Origin::owner(),
                "text",
                1000 + n,
            );
        }
        let list = prompts.list();
        assert_eq!(
            list.iter().filter(|p| p["delivery"] == "waiting").count(),
            MAX_WAITING
        );
        assert_eq!(
            list.iter().filter(|p| p["delivery"] == "read").count(),
            MAX_SETTLED
        );
        assert_eq!(list[0]["changed_ms"], 1099);
        let ids: std::collections::HashSet<_> = list.iter().map(|p| p["prompt"].clone()).collect();
        assert_eq!(ids.len(), list.len());
    }

    #[test]
    fn who_sent_prompts_others_sent_outlives_the_worker_bounded_and_without_text() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        let prompts = std::sync::Mutex::new(Prompts::default());
        prompts.lock().unwrap().remember_in(state.clone());
        let update = Origin::of(OriginKind::Worker, Some("Team update".into()));
        let brief = Origin::of(OriginKind::Worker, Some("Manager brief".into()));
        let (pid, start) = own();
        {
            let mut prompts = prompts.lock().unwrap();
            prompts.track(
                target(pid, &start, Provider::Claude),
                Some(Delivery::Waiting),
                None,
                brief.clone(),
                "SECRET_BRIEF",
                1,
            );
            prompts.record(
                "conversation".into(),
                prompt_hash("Typed"),
                Origin::owner(),
                2,
            );
            prompts.record("other".into(), prompt_hash("Elsewhere"), update.clone(), 3);
        }
        crate::agents::prompts::save(&prompts);
        let file = state.join(REMEMBERED_FILE);
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(!saved.contains("SECRET_BRIEF") && saved.contains(&prompt_hash("SECRET_BRIEF")));
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A restarted worker: nothing live, the origins remembered.
        let restarted = std::sync::Mutex::new(Prompts::default());
        restarted.lock().unwrap().remember_in(state.clone());
        let listed = restarted.lock().unwrap().list_for("conversation");
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0]["origin"], json!(brief));
        assert_eq!(listed[0]["text_hash"], prompt_hash("SECRET_BRIEF"));
        assert!(listed[0].get("delivery").is_none());
        assert_eq!(
            restarted.lock().unwrap().list_for("other")[0]["origin"],
            json!(update)
        );
        assert!(
            restarted.lock().unwrap().list().is_empty(),
            "the full listing is live only"
        );
        // Live, the same prompt is listed once; resent, it is only newer.
        {
            let mut prompts = restarted.lock().unwrap();
            prompts.record(
                "conversation".into(),
                prompt_hash("SECRET_BRIEF"),
                brief.clone(),
                9,
            );
            let listed = prompts.list_for("conversation");
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0]["changed_ms"], 9);
            for n in 0..(MAX_REMEMBERED as i64 + 10) {
                prompts.record(
                    "busy".into(),
                    prompt_hash(&n.to_string()),
                    update.clone(),
                    100 + n,
                );
            }
        }
        crate::agents::prompts::save(&restarted);
        let again = std::sync::Mutex::new(Prompts::default());
        again.lock().unwrap().remember_in(state);
        let again = again.lock().unwrap();
        assert_eq!(again.remembered.len(), MAX_REMEMBERED);
        let busy = again.list_for("busy");
        assert_eq!(
            busy[0]["text_hash"],
            prompt_hash(&(MAX_REMEMBERED as i64 + 9).to_string())
        );
        assert!(
            again.list_for("conversation").is_empty(),
            "the oldest are forgotten"
        );
    }

    #[test]
    fn the_listing_says_who_sent_each_prompt_and_hashes_its_text() {
        let mut prompts = Prompts::default();
        let (pid, start) = own();
        let followed = prompts.track(
            target(pid, &start, Provider::Claude),
            Some(Delivery::Waiting),
            Some(Watch::Claude {
                command: "a".repeat(32),
            }),
            Origin::of(OriginKind::Worker, Some("Team update".into())),
            "  Vendetta team update\n",
            1,
        );
        let untracked = prompts.track(
            target(pid, &start, Provider::Gemini),
            None,
            None,
            Origin {
                kind: OriginKind::Agent,
                conversation_key: Some("lead".into()),
                name: Some("Lead".into()),
                via: None,
            },
            "Look at this",
            2,
        );
        let recorded = prompts.record(
            "conversation".into(),
            vendetta_protocol::reference::prompt_hash("Daily run"),
            Origin::of(OriginKind::Schedule, Some("daily-seo".into())),
            3,
        );
        let list = prompts.list();
        let listed = |id: &str| list.iter().find(|p| p["prompt"] == id).unwrap().clone();
        assert_eq!(
            listed(&followed)["origin"],
            json!({"kind":"worker","name":"Team update"})
        );
        assert_eq!(listed(&followed)["delivery"], "waiting");
        assert_eq!(
            listed(&followed)["text_hash"],
            vendetta_protocol::reference::prompt_hash("Vendetta team update")
        );
        assert_eq!(
            listed(&untracked)["origin"],
            json!({"kind":"agent","conversation_key":"lead","name":"Lead"})
        );
        assert!(listed(&untracked).get("delivery").is_none());
        assert_eq!(listed(&recorded)["origin"]["kind"], "schedule");
        assert_eq!(listed(&recorded)["conversation_key"], "conversation");
        // No text is kept, only its hash.
        assert!(
            !serde_json::to_string(&list)
                .unwrap()
                .contains("Look at this")
        );
        // Untracked prompts never wait, and are bounded on their own.
        for n in 0..100 {
            prompts.record("c".into(), "0".repeat(64), Origin::owner(), 10 + n);
        }
        assert!(prompts.waiting().iter().all(|(id, _, _)| *id == followed));
        let list = prompts.list();
        assert_eq!(
            list.iter().filter(|p| p.get("delivery").is_none()).count(),
            MAX_UNTRACKED
        );
        assert!(list.iter().any(|p| p["prompt"] == followed.as_str()));
    }
}
