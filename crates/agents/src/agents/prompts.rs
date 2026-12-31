//! What became of each prompt the worker accepted for an agent: waiting until
//! it is in the agent's input, then read, or dropped when the agent will never
//! read it; and who sent it. Ids, states, and origins with no text: a hash
//! stands in for a prompt a transcript must show. Deliveries are kept in
//! memory; who sent the newest prompts others sent is saved across restarts.
//! A prompt still waiting keeps its text, in memory only, until it settles: a
//! restart (`restart_agent`) withdraws one a bridge holds and sends it again,
//! and one whose turn was stopped may be back in its terminal's prompt. The
//! newest one each process read keeps it too, for a restart after a refused
//! login to send it again once.

use crate::agents::discovery::Agent;
use crate::agents::message_log::inbox::{self, Message, State};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::path::PathBuf;

/// Waiting prompts kept; the oldest past this is forgotten.
const MAX_WAITING: usize = 256;
/// Read and dropped prompts kept for a reread.
const MAX_SETTLED: usize = 64;
/// Prompts whose delivery is not followed, kept for their origin.
const MAX_UNTRACKED: usize = 64;
/// Origins of prompts others sent, remembered across restarts.
const MAX_REMEMBERED: usize = 1024;
/// The most prompts whose turn was stopped that are looked for in a terminal's.
const MAX_RETURNED: usize = 8;
/// How long after a stopped turn a prompt it had not read may still show as
/// read: its harness may go on with it at once. `VENDETTA_TEST_RETURNED_MS` in
/// a test.
const RETURNED: std::time::Duration = std::time::Duration::from_secs(5);
/// The saved origins' file and its size limit.
const REMEMBERED_FILE: &str = "prompt-origins.json";
const MAX_REMEMBERED_BYTES: u64 = 2 * 1024 * 1024;
pub use vendetta_harness::native::Delivery;
use vendetta_harness::wire::{InputSeen, InputWatch};

pub use vendetta_protocol::rpc::conversation::{Origin, OriginKind, Via};
use vendetta_protocol::rpc::plugins::PromptState;

vendetta_instance::instance_local! {
    /// This worker's prompts, for the in-process controls that send them (the
    /// relay, briefs, schedules run from the worker) as its connections do.
    static INSTALLED: std::sync::OnceLock<std::sync::Arc<std::sync::Mutex<Prompts>>> =
        std::sync::OnceLock::new();
}

vendetta_instance::instance_local! {
    /// Rung when a prompt or a switch to follow is added, or one changes.
    static STIRRED: vendetta_protocol_rt::Chime = vendetta_protocol_rt::Chime::new();
}

/// Ends the wait in [`until_stirred`].
pub fn stir() {
    STIRRED.ring();
}

/// Waits for the next pass over `prompts` and the followed switches: `tick` while any is
/// followed, else until one is, at most [`vendetta_protocol_rt::QUIET`].
pub fn until_stirred(prompts: &std::sync::Mutex<Prompts>, tick: std::time::Duration) {
    let busy = prompts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .busy()
        || crate::agents::switches::any();
    STIRRED.wait(if busy {
        tick
    } else {
        vendetta_protocol_rt::QUIET
    });
}

/// Makes `prompts` the worker's own; once per process.
pub fn install(prompts: std::sync::Arc<std::sync::Mutex<Prompts>>) {
    let _ = INSTALLED.set(prompts);
}

/// The worker's prompts, in the worker's process.
pub fn installed() -> Option<std::sync::Arc<std::sync::Mutex<Prompts>>> {
    INSTALLED.get().cloned()
}

/// The worker's prompt activity by conversation (see [`Prompts::activity`]);
/// none outside the worker.
pub fn activity() -> HashMap<String, (i64, bool)> {
    installed()
        .map(|prompts| {
            prompts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .activity()
        })
        .unwrap_or_default()
}

/// Whether a prompt sent to `conversation` after `at_ms` still waits; none outside the worker.
pub fn waits_since(conversation: &str, at_ms: i64) -> bool {
    installed().is_some_and(|prompts| {
        let prompts = prompts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        prompts.waits_since(conversation, at_ms)
    })
}

/// Who else than the owner sent `conversation` the prompt `text` by `at_ms`, when it was stored, and
/// when each last did, the last first, as far as this worker remembers; none outside it.
pub fn senders_of(conversation: &str, text: &str, at_ms: i64) -> Vec<(Origin, i64)> {
    let Some(prompts) = installed() else {
        return Vec::new();
    };
    let prompts = prompts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    prompts.senders_of(conversation, text, at_ms)
}

/// Tells the worker who sent a prompt this process submitted outside it
/// (the scheduler's runs), by its text's hash. Shown only: never retried.
pub fn record_elsewhere(conversation_key: &str, text: &str, origin: &Origin) {
    let result = (|| -> Result<()> {
        let client = vendetta_protocol_rt::Client::connect(
            &vendetta_protocol_rt::socket_path()?,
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
pub struct Target {
    pub boot: String,
    pub provider: vendetta_protocol::ProviderId,
    pub pid: u32,
    pub start: String,
    pub session_id: String,
    pub conversation_key: String,
}

/// How the worker learns a waiting prompt's fate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Watch {
    /// The harness's native bridge names it by its helper's command id.
    Bridge { command: String },
    /// The session's transcript shows it as user input past `offset`; a
    /// session with no transcript yet is found, and read from its start, later.
    Transcript {
        path: Option<PathBuf>,
        offset: u64,
        digest: u64,
        lines: usize,
        /// When a turn was seen stopped, before it read this.
        stopped_ms: Option<i64>,
    },
}

impl Watch {
    /// A transcript watch from the session file's length now, taken before
    /// the prompt is sent; none for a provider whose transcript is not read.
    pub fn transcript(target: &Target, text: &str) -> Option<Self> {
        // Its bridge tells what became of its prompts.
        let its =
            crate::agents::harness::of_conversation(target.provider.as_str(), &target.session_id);
        if !its.transcripts || its.saves_messages || target.session_id.is_empty() {
            return None;
        }
        let path = session_file(target);
        // Its plugin writes it with the first message: one with none has no such plugin, and would
        // never show this read.
        if path.is_none() && plugin_writes(target) {
            return None;
        }
        let offset = match &path {
            Some(path) => std::fs::metadata(path).ok()?.len(),
            None => 0,
        };
        Some(Self::Transcript {
            path,
            offset,
            digest: digest(text),
            lines: lines(text),
            stopped_ms: None,
        })
    }
}

/// The transcript as proof that an agent took what is typed to it, for where
/// its screen shows no sign of it: a long message scrolled off, or one pasted
/// behind what stood in its prompt.
pub struct Proof {
    target: Target,
    watch: InputWatch,
    /// When it was made; a conversation not known then counts only if begun since.
    at: std::time::SystemTime,
}

impl Proof {
    /// Made before `text` is typed to `target`, `watch` being its
    /// [`Watch::transcript`]; none where no transcript can tell.
    pub fn of(target: &Target, text: &str, watch: Option<&Watch>) -> Option<Self> {
        let (path, offset) = match watch {
            Some(Watch::Transcript { path, offset, .. }) => (path.clone(), *offset),
            // Its conversation begins with its first message.
            _ if target.session_id.is_empty()
                && crate::agents::harness::capabilities(target.provider.as_str())
                    .idle_until_recorded =>
            {
                (None, 0)
            }
            _ => return None,
        };
        Some(Self {
            target: target.clone(),
            watch: InputWatch {
                path: path.unwrap_or_default(),
                offset,
                digest: digest(text),
                lines: lines(text),
            },
            at: std::time::SystemTime::now(),
        })
    }

    /// Whether the transcript has it by now, or `whole` as one message: the
    /// words known to have stood in the prompt, with it behind them.
    pub fn shown(&self, whole: Option<&str>) -> bool {
        let mut watch = self.watch.clone();
        if watch.path.as_os_str().is_empty() {
            let Some(path) = self.begun() else {
                return false;
            };
            watch.path = path;
        }
        let provider = self.target.provider.as_str();
        let found =
            |watch: &InputWatch| transcript_shows(provider, watch).is_ok_and(|seen| seen.found);
        found(&watch)
            || whole.is_some_and(|whole| {
                watch.digest = digest(whole);
                // A message that only holds it is another one.
                watch.lines = 0;
                found(&watch)
            })
    }

    /// The transcript of a conversation that had none.
    fn begun(&self) -> Option<PathBuf> {
        if !self.target.session_id.is_empty() {
            return session_file(&self.target);
        }
        let process = vendetta_harness::wire::Process {
            pid: self.target.pid,
            start: self.target.start.clone(),
        };
        let session_id = crate::agents::hooks::shown_by(self.target.provider.as_str(), &process)
            .filter(|id| !id.is_empty())?;
        let path = session_file(&Target {
            session_id,
            ..self.target.clone()
        })?;
        let created = std::fs::metadata(&path).ok()?.created().ok()?;
        (created >= self.at).then_some(path)
    }
}

/// Whether Vendetta's plugin writes the transcripts of its harness. One that lacks a message is no
/// proof that the agent never reads it: the harness keeps what is queued at a stop or an exit, and
/// another terminal may run it.
fn plugin_writes(target: &Target) -> bool {
    crate::agents::harness::capabilities(target.provider.as_str()).plugin_transcripts
}

/// The session's transcript, by the file the lifecycle journal recorded for
/// the process, else by its id.
fn session_file(target: &Target) -> Option<PathBuf> {
    let hint = crate::agents::history::session_file(
        &target.boot,
        target.provider.as_str(),
        target.pid,
        &target.start,
        &target.session_id,
    );
    crate::agents::harness::resolve_session_file(
        &target.provider,
        &target.session_id,
        hint.as_deref(),
    )
    .ok()?
}

fn digest(text: &str) -> u64 {
    vendetta_harness::served::input_digest(text)
}

fn lines(text: &str) -> usize {
    vendetta_harness::served::input_lines(text)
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
    /// Its text while it waits, or was dropped with a stopped turn, and once
    /// read from a bridge while it is its process's newest read; never saved.
    held: Option<String>,
    /// A message of the inbox (`message_log::inbox`), whose row says what
    /// becomes of it; with no watch it waits there.
    kept: bool,
    /// Why it waits there.
    why: Option<vendetta_protocol::InputBlockReason>,
    /// The recordings whose words it waits for there.
    recordings: Vec<String>,
}

impl Prompt {
    fn waiting(&self) -> bool {
        self.delivery == Some(Delivery::Waiting)
    }

    /// Still waiting where its harness's bridge holds it, so it can be withdrawn.
    fn cancellable(&self) -> bool {
        self.waiting() && (self.kept || matches!(self.watch, Some(Watch::Bridge { .. })))
    }
}

/// A prompt a bridge holds, as [`Prompts::held`] gives it.
#[derive(Clone, Debug)]
pub struct Held {
    pub id: String,
    pub command: String,
    pub text: String,
    pub origin: Origin,
    /// Its row in the inbox has it sent again, not the restart.
    pub kept: bool,
}

/// Why a prompt cannot be withdrawn now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotWithdrawn {
    /// The worker has no such prompt, or forgot it.
    Unknown,
    /// It already reached the agent.
    Read,
    /// The agent will never read it.
    Dropped,
    /// Withdrawn already.
    Cancelled,
    /// It waits where nothing can take it back: the provider's own input.
    Held,
}

impl NotWithdrawn {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Read => "read",
            Self::Dropped => "dropped",
            Self::Cancelled => "cancelled",
            Self::Held => "not_cancellable",
        }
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
pub struct Prompts {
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
    /// How many the owner withdrew, and messages of the inbox that changed.
    changes: u64,
}

impl Prompts {
    /// Records an accepted prompt, who sent it, and the hash of its text,
    /// following its delivery when there is one; its id.
    pub fn track(
        &mut self,
        target: Target,
        delivery: Option<Delivery>,
        watch: Option<Watch>,
        origin: Origin,
        text: &str,
        now: i64,
    ) -> String {
        let watch = (delivery == Some(Delivery::Waiting))
            .then_some(watch)
            .flatten();
        // Its text is kept, in memory.
        let held = (watch.is_some() || delivery == Some(Delivery::Read)).then(|| text.to_owned());
        let id = self.add(Prompt {
            id: String::new(),
            conversation_key: target.conversation_key.clone(),
            target: Some(target),
            delivery,
            changed_ms: now,
            watch,
            origin,
            text_hash: vendetta_protocol::reference::prompt_hash(text),
            held,
            kept: false,
            why: None,
            recordings: Vec::new(),
        });
        self.keep_newest_read();
        self.trim();
        id
    }

    /// The prompt tracked as `id` goes by `given`, its host's id of it, in place of the one its last
    /// try left.
    pub fn goes_by(&mut self, id: &str, given: &str) {
        self.prompts.retain(|prompt| prompt.id != given);
        if let Some(prompt) = self.prompts.iter_mut().find(|prompt| prompt.id == id) {
            prompt.id = given.to_owned();
        }
    }

    /// Records who sent a prompt another process submitted, by its text's
    /// hash; its delivery is not followed. Its id.
    pub fn record(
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
            held: None,
            kept: false,
            why: None,
            recordings: Vec::new(),
        });
        self.trim();
        id
    }

    /// Shows a message of the inbox as its row has it, under its request. What its bridge already said of it since
    /// stays; one that may have arrived is forgotten, as nothing follows it any
    /// more. Whether this changed what is shown.
    pub fn keep(&mut self, message: &Message, now: i64) -> bool {
        let id = &message.request;
        let at = self.prompts.iter().position(|p| p.id == *id);
        let delivery = match message.state {
            State::Waiting | State::Given => Delivery::Waiting,
            State::Read => Delivery::Read,
            State::Cancelled => Delivery::Cancelled,
            State::Refused => Delivery::Dropped,
            State::MayHaveArrived => {
                let shown = at.and_then(|at| self.prompts.remove(at)).is_some();
                if shown {
                    self.moved();
                }
                return shown;
            }
        };
        let given = message.state == State::Given;
        let target = message.target();
        let watch = message
            .attempt
            .clone()
            .filter(|_| given && target.is_some())
            .map(|command| Watch::Bridge { command });
        let why = (message.state == State::Waiting)
            .then(|| message.reason())
            .flatten();
        let recordings = match message.state {
            State::Waiting => message.kept.recordings.iter(),
            _ => [].iter(),
        };
        let recordings: Vec<String> = recordings.map(|heard| heard.id.clone()).collect();
        let held =
            matches!(delivery, Delivery::Waiting | Delivery::Read).then(|| message.text.clone());
        let text_hash = vendetta_protocol::reference::prompt_hash(&message.text);
        let Some(shown) = at.and_then(|at| self.prompts.get_mut(at)) else {
            self.moved();
            self.prompts.push_back(Prompt {
                id: id.clone(),
                conversation_key: message.conversation_key(),
                target,
                delivery: Some(delivery),
                changed_ms: now,
                watch,
                origin: message.kept.origin.clone(),
                text_hash,
                held,
                kept: true,
                why,
                recordings,
            });
            self.keep_newest_read();
            self.trim();
            return true;
        };
        if !shown.waiting() {
            // Its bridge was first to say so.
            return false;
        }
        let changed = (shown.delivery, shown.why, &shown.text_hash, &shown.watch)
            != (Some(delivery), why, &text_hash, &watch);
        if changed {
            shown.delivery = Some(delivery);
            shown.why = why;
            shown.recordings = recordings;
            shown.text_hash = text_hash;
            shown.changed_ms = now;
            shown.watch = watch;
            shown.held = held;
            shown.target = target.or(shown.target.take());
            self.moved();
            self.keep_newest_read();
            self.trim();
        }
        changed
    }

    /// Whether the message sent under `request` still waits to be read, as far
    /// as its bridge said; none for one not shown here.
    pub fn still_waits(&self, request: &str) -> Option<bool> {
        let shown = self.prompts.iter().find(|p| p.id == request)?;
        Some(shown.waiting())
    }

    /// Whether it is a message of the inbox.
    pub fn is_kept(&self, id: &str) -> bool {
        self.prompts.iter().any(|p| p.kept && p.id == id)
    }

    /// Its harness said at once that its agent has it.
    pub fn was_read(&mut self, request: &str, now: i64) {
        let learned = Learned {
            id: request.to_owned(),
            delivery: Some(Delivery::Read),
            offset: None,
            stopped: false,
            ended: false,
            lost: false,
        };
        if self.apply(vec![learned], now) {
            self.moved();
        }
    }

    /// What changes when a prompt is added or the owner withdraws one; a
    /// pass's own changes are said by [`refresh`].
    pub fn revision(&self) -> u64 {
        self.next + self.changes
    }

    /// Something shown changed outside a pass.
    /// Lists the prompt `id` no more: nothing says any longer how it stands.
    pub fn forget(&mut self, id: &str) {
        let before = self.prompts.len();
        self.prompts.retain(|prompt| prompt.id != id);
        if self.prompts.len() != before {
            self.moved();
        }
    }

    fn moved(&mut self) {
        self.changes += 1;
        stir();
    }

    /// Whether a pass has anything to follow or save.
    fn busy(&self) -> bool {
        self.unsaved || self.prompts.iter().any(Prompt::waiting)
    }

    fn add(&mut self, mut prompt: Prompt) -> String {
        if self.epoch == 0 {
            self.epoch = prompt.changed_ms;
        }
        if !matches!(
            prompt.origin.kind,
            OriginKind::Owner | OriginKind::Unconfirmed
        ) {
            self.remember(Remembered {
                conversation_key: prompt.conversation_key.clone(),
                text_hash: prompt.text_hash.clone(),
                origin: prompt.origin.clone(),
                changed_ms: prompt.changed_ms,
            });
        }
        self.next += 1;
        stir();
        prompt.id = format!("{:x}-{}", self.epoch, self.next);
        let id = prompt.id.clone();
        self.prompts.push_back(prompt);
        id
    }

    fn trim(&mut self) {
        self.trim_where(Prompt::waiting, MAX_WAITING);
        self.trim_where(
            |p| {
                matches!(
                    p.delivery,
                    Some(Delivery::Read | Delivery::Dropped | Delivery::Cancelled)
                )
            },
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
        stir();
    }

    fn senders_of(&self, conversation: &str, text: &str, at_ms: i64) -> Vec<(Origin, i64)> {
        let hash = vendetta_protocol::reference::prompt_hash(text);
        // Noted once it was taken, a moment after its harness may have stored it.
        let sent = |kept: &&Remembered| {
            kept.conversation_key == conversation
                && kept.text_hash == hash
                && kept.changed_ms <= at_ms + 5_000
        };
        let mut kept: Vec<&Remembered> = self.remembered.iter().filter(sent).collect();
        kept.sort_by_key(|kept| std::cmp::Reverse(kept.changed_ms));
        kept.into_iter()
            .map(|kept| (kept.origin.clone(), kept.changed_ms))
            .collect()
    }

    /// Saves who sent the prompts others send in `directory`, and reads back
    /// what an earlier worker saved there. Unreadable is none.
    pub fn remember_in(&mut self, directory: PathBuf) {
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
    pub fn list_for(&self, conversation_key: &str) -> Vec<PromptState> {
        let mut listed: Vec<PromptState> = self
            .list()
            .into_iter()
            .filter(|prompt| prompt.conversation_key == conversation_key)
            .collect();
        for (index, kept) in self.remembered.iter().enumerate().rev() {
            if kept.conversation_key != conversation_key
                || listed.iter().any(|prompt| {
                    prompt.text_hash == kept.text_hash && prompt.origin == kept.origin
                })
            {
                continue;
            }
            listed.push(PromptState {
                prompt: format!("kept-{index}"),
                conversation_key: kept.conversation_key.clone(),
                delivery: None,
                cancellable: false,
                changed_ms: kept.changed_ms,
                origin: kept.origin.clone(),
                text_hash: kept.text_hash.clone(),
                why: None,
                recordings: Vec::new(),
            });
        }
        listed.sort_by_key(|prompt| std::cmp::Reverse(prompt.changed_ms));
        listed
    }

    /// A waiting prompt has not changed since it was sent, but for a message of the inbox, whose
    /// row in the log says when that was.
    pub(super) fn waits_since(&self, conversation: &str, at_ms: i64) -> bool {
        self.prompts.iter().any(|prompt| {
            let since = prompt.waiting() && !prompt.kept && prompt.changed_ms > at_ms;
            since && prompt.conversation_key == conversation
        })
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
    pub fn list(&self) -> Vec<PromptState> {
        let mut prompts: Vec<&Prompt> = self.prompts.iter().collect();
        prompts.sort_by_key(|p| std::cmp::Reverse(p.changed_ms));
        prompts
            .into_iter()
            .map(|p| PromptState {
                prompt: p.id.clone(),
                conversation_key: p.conversation_key.clone(),
                delivery: p.delivery,
                cancellable: p.cancellable(),
                changed_ms: p.changed_ms,
                origin: p.origin.clone(),
                text_hash: p.text_hash.clone(),
                why: p.why.filter(|_| p.waiting()),
                recordings: p.recordings.clone(),
            })
            .collect()
    }

    /// Where a waiting prompt the owner withdraws is held: its process and
    /// the bridge's command id.
    pub fn withdrawable(&self, id: &str) -> Result<(Target, String), NotWithdrawn> {
        let prompt = self
            .prompts
            .iter()
            .find(|p| p.id == id)
            .ok_or(NotWithdrawn::Unknown)?;
        match prompt.delivery {
            Some(Delivery::Read) => return Err(NotWithdrawn::Read),
            Some(Delivery::Dropped) => return Err(NotWithdrawn::Dropped),
            Some(Delivery::Cancelled) => return Err(NotWithdrawn::Cancelled),
            Some(Delivery::Waiting) => {}
            None => return Err(NotWithdrawn::Held),
        }
        match (&prompt.watch, &prompt.target) {
            (Some(Watch::Bridge { command }), Some(target)) => {
                Ok((target.clone(), command.clone()))
            }
            _ => Err(NotWithdrawn::Held),
        }
    }

    /// Marks a prompt its bridge withdrew cancelled; true when that changed it.
    pub fn cancel(&mut self, id: &str, now: i64) -> bool {
        let Some(prompt) = self.prompts.iter_mut().find(|p| p.id == id && p.waiting()) else {
            return false;
        };
        prompt.delivery = Some(Delivery::Cancelled);
        prompt.changed_ms = now;
        prompt.watch = None;
        prompt.held = None;
        self.moved();
        self.trim();
        true
    }

    /// The prompts `process`'s bridge still holds, oldest first: each id, its
    /// bridge command, text, and origin, for a restart to withdraw and send again.
    pub fn held(&self, process: &Target) -> Vec<Held> {
        self.prompts
            .iter()
            .filter(|p| p.waiting() && p.target.as_ref() == Some(process))
            .filter_map(|p| match (&p.watch, &p.held) {
                (Some(Watch::Bridge { command }), Some(text)) => Some(Held {
                    id: p.id.clone(),
                    command: command.clone(),
                    text: text.clone(),
                    origin: p.origin.clone(),
                    kept: p.kept,
                }),
                _ => None,
            })
            .collect()
    }

    /// What the process `pid` never read, or not yet, of the prompts typed to
    /// it: with a stopped turn a harness may put the last of them back in its
    /// prompt, a line after another. Each as it would stand there.
    pub fn unread(&self, pid: u32) -> Vec<String> {
        let start = crate::agents::discovery::process_start(pid);
        let typed = |p: &&Prompt| {
            p.target
                .as_ref()
                .is_some_and(|t| t.pid == pid && t.start == start)
                && (p.delivery == Some(Delivery::Dropped)
                    || matches!(p.watch, Some(Watch::Transcript { .. })))
        };
        let texts: Vec<&str> = self
            .prompts
            .iter()
            .filter(typed)
            .filter_map(|p| p.held.as_deref().map(str::trim))
            .collect();
        let from = texts.len().saturating_sub(MAX_RETURNED);
        (from..texts.len())
            .map(|from| texts[from..].join("\n"))
            .collect()
    }

    /// The prompt of `pid` was seen empty: what a stopped turn never read is
    /// not back in there any more, and the same text later is someone's own.
    pub fn taken_out(&mut self, pid: u32) {
        for prompt in &mut self.prompts {
            if prompt.delivery == Some(Delivery::Dropped)
                && prompt.target.as_ref().is_some_and(|t| t.pid == pid)
            {
                prompt.held = None;
            }
        }
    }

    /// Whether `pid` has a prompt typed to it that it did not read yet.
    pub fn waits(&self, pid: u32) -> bool {
        let typed = |p: &Prompt| p.waiting() && matches!(p.watch, Some(Watch::Transcript { .. }));
        self.prompts
            .iter()
            .any(|p| typed(p) && p.target.as_ref().is_some_and(|t| t.pid == pid))
    }

    /// The messages of the inbox still waiting, by their requests.
    fn waiting_kept(&self) -> Vec<String> {
        let kept = self.prompts.iter().filter(|p| p.waiting() && p.kept);
        kept.map(|p| p.id.clone()).collect()
    }

    fn waiting(&self) -> Vec<(String, Target, Option<Watch>)> {
        self.prompts
            .iter()
            .filter(|p| p.waiting() && (!p.kept || p.watch.is_some()))
            .filter_map(|p| Some((p.id.clone(), p.target.clone()?, p.watch.clone())))
            .collect()
    }

    /// Applies what one pass learned; true when a delivery changed.
    fn apply(&mut self, learned: Vec<Learned>, now: i64) -> bool {
        let mut changed = false;
        let returned = vendetta_protocol::deadline("RETURNED", RETURNED).as_millis() as i64;
        for mut learned in learned {
            if learned.lost {
                let count = self.prompts.len();
                self.prompts.retain(|p| p.id != learned.id || !p.waiting());
                changed |= self.prompts.len() != count;
                continue;
            }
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
                    stopped_ms,
                    ..
                }),
            ) = (learned.offset, prompt.watch.as_mut())
            {
                *was = Some(path);
                *at = offset;
                if learned.stopped {
                    stopped_ms.get_or_insert(now);
                }
                if stopped_ms.is_some_and(|stopped| now - stopped >= returned) {
                    learned.delivery = learned.delivery.or(Some(Delivery::Dropped));
                }
            }
            // Whether it was read before is for its host to find out.
            if learned.ended
                && !prompt.kept
                && vendetta_protocol::rpc::conversation::SendMessage::is_given(&prompt.id)
            {
                prompt.delivery = None;
                prompt.watch = None;
                changed = true;
                continue;
            }
            if let Some(delivery) = learned.delivery {
                let typed = matches!(prompt.watch, Some(Watch::Transcript { .. }));
                let ended = learned.ended;
                prompt.delivery = Some(delivery);
                prompt.changed_ms = now;
                prompt.watch = None;
                let keeps = if typed {
                    // A stopped turn may have put it back in its prompt.
                    delivery == Delivery::Dropped && !ended
                } else {
                    delivery == Delivery::Read
                };
                if !keeps {
                    prompt.held = None;
                }
                let target = prompt.target.clone();
                changed = true;
                // It read one: what was back in its prompt is gone from there.
                if typed && delivery == Delivery::Read {
                    for prompt in &mut self.prompts {
                        if prompt.target == target && prompt.delivery == Some(Delivery::Dropped) {
                            prompt.held = None;
                        }
                    }
                }
            }
        }
        if changed {
            self.keep_newest_read();
            self.trim();
        }
        changed
    }

    /// Of each process's read prompts, only the newest keeps its text.
    fn keep_newest_read(&mut self) {
        let mut seen = std::collections::HashSet::new();
        for prompt in self.prompts.iter_mut().rev() {
            if prompt.delivery != Some(Delivery::Read) || prompt.held.is_none() {
                continue;
            }
            if !seen.insert(prompt.target.clone()) {
                prompt.held = None;
            }
        }
    }

    /// The newest prompt `process` read, read no earlier than `since_ms`,
    /// while its text is kept: what a restart after a refused login sends again.
    pub fn last_read(&self, process: &Target, since_ms: i64) -> Option<Held> {
        self.prompts
            .iter()
            .rev()
            .filter(|p| p.target.as_ref() == Some(process))
            .find(|p| p.delivery == Some(Delivery::Read))
            .filter(|p| p.changed_ms >= since_ms)
            .and_then(|p| {
                Some(Held {
                    id: p.id.clone(),
                    command: String::new(),
                    text: p.held.clone()?,
                    origin: p.origin.clone(),
                    kept: p.kept,
                })
            })
    }

    /// Forgets the text a restart sent again, so it is never sent twice.
    pub fn forget_text(&mut self, id: &str) {
        if let Some(prompt) = self.prompts.iter_mut().find(|p| p.id == id) {
            prompt.held = None;
        }
    }
}

/// A message of the inbox as its row alone tells it, for one [`Prompts`] no
/// longer shows; none once nothing follows it any more.
pub fn of_row(message: &Message) -> Option<PromptState> {
    let mut alone = Prompts::default();
    alone.keep(message, message.at_ms);
    alone.list().pop()
}

struct Learned {
    id: String,
    delivery: Option<Delivery>,
    /// The transcript and how far it was read.
    offset: Option<(PathBuf, u64)>,
    /// It shows a turn stopped before this was read.
    stopped: bool,
    /// Its process ended.
    ended: bool,
    /// Nothing will tell what becomes of it any more.
    lost: bool,
}

/// One pass over the waiting prompts, reading outside the lock; true when a
/// delivery changed, for a `prompts` event.
pub fn refresh(prompts: &std::sync::Mutex<Prompts>) -> bool {
    let (waiting, kept) = {
        let prompts = prompts.lock().unwrap();
        (prompts.waiting(), prompts.waiting_kept())
    };
    if waiting.is_empty() && kept.is_empty() {
        return false;
    }
    let mut learned = observe(&waiting);
    // Any other end of a message of the inbox is its row's to say.
    learned
        .retain(|learned| !kept.contains(&learned.id) || learned.delivery == Some(Delivery::Read));
    let rows: Vec<_> = kept.iter().map(|id| inbox::peek(id)).collect();
    let now = chrono::Utc::now().timestamp_millis();
    let mut prompts = prompts.lock().unwrap();
    let mut changed = prompts.apply(learned, now);
    for row in rows {
        // Only an end: the one who gives it shows the rest.
        if let Ok(Some(row)) = row
            && !matches!(row.state, State::Waiting | State::Given)
        {
            changed |= prompts.keep(&row, now);
        }
    }
    drop(prompts);
    if changed && !kept.is_empty() {
        // The next one may go.
        inbox::changed();
    }
    changed
}

fn observe(waiting: &[(String, Target, Option<Watch>)]) -> Vec<Learned> {
    let mut bridged: HashMap<&Target, Option<Vec<(String, Delivery)>>> = HashMap::new();
    let mut learned = Vec::new();
    for (id, target, watch) in waiting {
        // Only a live process can still read it.
        if crate::agents::discovery::process_start(target.pid) != target.start {
            let lost = matches!(watch, Some(Watch::Transcript { .. })) && plugin_writes(target);
            learned.push(Learned {
                id: id.clone(),
                delivery: Some(Delivery::Dropped),
                offset: None,
                stopped: false,
                ended: true,
                lost,
            });
            continue;
        }
        match watch {
            Some(Watch::Bridge { command }) => {
                let fates = bridged
                    .entry(target)
                    .or_insert_with(|| bridge_fates(target).ok());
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
                    stopped: false,
                    ended: false,
                    lost: false,
                });
            }
            Some(Watch::Transcript {
                path,
                offset,
                digest,
                lines,
                ..
            }) => {
                let Some(path) = path.clone().or_else(|| session_file(target)) else {
                    continue;
                };
                let watch = InputWatch {
                    path: path.clone(),
                    offset: *offset,
                    digest: *digest,
                    lines: *lines,
                };
                let seen = transcript_shows(&target.provider, &watch);
                let seen = seen.unwrap_or(InputSeen {
                    found: false,
                    stopped: false,
                    offset: *offset,
                });
                learned.push(Learned {
                    id: id.clone(),
                    delivery: seen.found.then_some(Delivery::Read),
                    offset: Some((path, seen.offset)),
                    stopped: seen.stopped && !plugin_writes(target),
                    ended: false,
                    lost: false,
                });
            }
            None => {}
        }
    }
    learned
}

fn bridge_fates(target: &Target) -> Result<Vec<(String, Delivery)>> {
    let told = crate::agents::interactive::told(&bridged(target), &target.start)?;
    Ok(told.fates)
}

/// Withdraws a prompt its bridge holds as `command`, as
/// [`crate::agents::interactive::withdraw`] says.
pub fn withdraw(target: &Target, command: &str) -> Result<()> {
    crate::agents::interactive::withdraw(&bridged(target), &target.start, command)
}

/// The agent process `pid` with this session, as the bridge's client names it.
pub fn session_agent(provider: &str, pid: u32, session_id: &str) -> Option<Agent> {
    Some(bridged(&Target {
        boot: String::new(),
        provider: provider.parse().ok()?,
        pid,
        start: String::new(),
        session_id: session_id.to_owned(),
        conversation_key: String::new(),
    }))
}

/// The exact process a prompt went to, as the bridge's client names it.
fn bridged(target: &Target) -> Agent {
    Agent {
        provider: target.provider.clone(),
        title: String::new(),
        pid: target.pid,
        session_id: target.session_id.clone(),
        state: vendetta_protocol::State::Unknown,
        question_pending: false,
        detail: String::new(),
        updated_ms: 0,
        source: String::new(),
        cwd: String::new(),
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    }
}

/// Whether the transcript past its offset has what `watch` is for, or a turn
/// stopped before it, and the offset past its last whole line read.
fn transcript_shows(provider: &str, watch: &InputWatch) -> Result<InputSeen> {
    crate::agents::harness_link::link(provider)?
        .get()
        .user_input_since(watch)
}

/// Saves the remembered origins when they changed and have a directory.
pub fn save(prompts: &std::sync::Mutex<Prompts>) {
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
    let raw = vendetta_protocol_rt::read_state(
        directory,
        REMEMBERED_FILE,
        MAX_REMEMBERED_BYTES,
        "Saved prompt origins exceed their size limit",
    )?;
    Ok(raw
        .map(|raw| serde_json::from_slice(&raw))
        .transpose()?
        .unwrap_or_default())
}

fn write_remembered(directory: &std::path::Path, remembered: &VecDeque<Remembered>) -> Result<()> {
    vendetta_protocol_rt::private_state_directory(directory)?;
    let raw = serde_json::to_vec(remembered)?;
    let temporary = format!(
        "{}.prompt-origins.tmp",
        vendetta_protocol_rt::process::uuid()?
    );
    vendetta_protocol_rt::write_state(directory, REMEMBERED_FILE, &temporary, &raw)
}

/// Whether a prompt would end its agent's session, which only its owner may.
pub fn quits(text: &str) -> bool {
    quit_command(text)
}

/// A harness command that ends the session: `/exit` and `/quit`, as the
/// harnesses name them, and their short forms.
fn quit_command(text: &str) -> bool {
    let command = text.split_whitespace().next().unwrap_or_default();
    matches!(
        command.to_ascii_lowercase().as_str(),
        "/exit" | "/quit" | "/q" | "/bye"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_commands_are_recognized_and_nothing_else() {
        for text in ["/exit", " /quit ", "/Q", "/exit now"] {
            assert!(quits(text), "{text}");
        }
        for text in ["exit", "/exits", "please /exit", "/compact"] {
            assert!(!quits(text), "{text}");
        }
    }

    use serde_json::{Value, json};
    use std::io::Write;
    use vendetta_protocol::reference::prompt_hash;

    /// A listing as the control socket carries it.
    fn values(listed: Vec<PromptState>) -> Vec<Value> {
        listed
            .into_iter()
            .map(|prompt| serde_json::to_value(prompt).unwrap())
            .collect()
    }

    fn target(pid: u32, start: &str, provider: &str) -> Target {
        Target {
            boot: "boot".into(),
            provider: provider.parse().unwrap(),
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
    fn a_prompt_sent_ends_the_wait_for_one_and_is_then_followed_each_tick() {
        vendetta_layers_testing::serve();
        let prompts = std::sync::Mutex::new(Prompts::default());
        let (pid, start) = own();
        let tick = std::time::Duration::from_millis(1);
        std::thread::scope(|scope| {
            let begun = std::time::Instant::now();
            let waiting = scope.spawn(|| until_stirred(&prompts, tick));
            let target = target(pid, &start, "fixture");
            let state = Some(Delivery::Waiting);
            prompts
                .lock()
                .unwrap()
                .track(target, state, None, Origin::owner(), "look again", 1);
            waiting.join().unwrap();
            until_stirred(&prompts, tick);
            assert!(begun.elapsed() < vendetta_protocol_rt::QUIET / 3);
        });
    }

    #[test]
    fn a_prompt_reads_once_its_transcript_shows_it_as_user_input() {
        vendetta_layers_testing::serve();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        std::fs::write(
            &path,
            json!({"type":"message","message":{"role":"user","content":"look again"}}).to_string()
                + "\n",
        )
        .unwrap();
        let (pid, start) = own();
        let target = target(pid, &start, "fixture");
        let offset = std::fs::metadata(&path).unwrap().len();
        let prompts = std::sync::Mutex::new(Prompts::default());
        let watch = Watch::Transcript {
            path: Some(path.clone()),
            offset,
            digest: digest("look again"),
            lines: 1,
            stopped_ms: None,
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
        let list = values(prompts.lock().unwrap().list());
        assert_eq!(list[0]["prompt"], id);
        assert_eq!(list[0]["delivery"], "read");
        assert_eq!(list[0]["conversation_key"], "conversation");
        assert!(!refresh(&prompts));
    }

    /// The first message of a conversation nothing knew of is proven by the
    /// transcript begun since, never by an older one's same words.
    #[test]
    fn a_proof_is_what_the_transcript_got_since_it_was_typed() {
        vendetta_layers_testing::serve();
        let directory = tempfile::tempdir().unwrap();
        // SAFETY: tests run in processes of their own (nextest).
        unsafe { std::env::set_var("FIXTURE_AGENT_DIR", directory.path()) };
        let sessions = directory.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let (pid, start) = own();
        let mut target = target(pid, &start, vendetta_layers_testing::RECORDED);
        let begins = |id: &str| {
            let header = json!({"type": "session", "id": id, "cwd": "/project"});
            let said = json!({"type": "message", "message": {"role": "user", "content": "go on"}});
            let path = sessions.join(format!("1_{id}.jsonl"));
            std::fs::write(path, format!("{header}\n{said}\n")).unwrap();
        };
        let tells = |id: &str| {
            let state = crate::agents::hooks::directory();
            std::fs::create_dir_all(&state).unwrap();
            let record = json!({
                "provider": vendetta_layers_testing::RECORDED, "pid": pid, "process_start": start,
                "session_id": id, "state": "running", "detail": "", "updated_ms": 1, "cwd": "/",
            });
            std::fs::write(state.join(format!("{pid}-{id}.json")), record.to_string()).unwrap();
        };
        let proof = |target: &Target| {
            let watch = Watch::transcript(target, "go on");
            Proof::of(target, "go on", watch.as_ref()).unwrap()
        };
        begins("known");
        target.session_id = "known".into();
        let before = proof(&target);
        assert!(!before.shown(None), "the same words before it");
        begins("known");
        assert!(!before.shown(None));

        target.session_id.clear();
        let unnamed = proof(&target);
        assert!(!unnamed.shown(None));
        tells("known");
        assert!(!unnamed.shown(None), "a transcript older than it");
        std::fs::remove_file(crate::agents::hooks::directory().join(format!("{pid}-known.json")))
            .unwrap();
        tells("fresh");
        assert!(!unnamed.shown(None));
        begins("fresh");
        assert!(unnamed.shown(None));
    }

    /// A turn stopped before it read them drops them, and their texts are known
    /// where the harness put them back, until it reads one again.
    #[test]
    fn what_a_stopped_turn_never_read_is_dropped_and_known_in_its_prompt() {
        vendetta_layers_testing::serve();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        std::fs::write(&path, "").unwrap();
        let (pid, start) = own();
        let prompts = std::sync::Mutex::new(Prompts::default());
        let send = |text: &str| {
            let watch = Watch::Transcript {
                path: Some(path.clone()),
                offset: std::fs::metadata(&path).unwrap().len(),
                digest: digest(text),
                lines: lines(text),
                stopped_ms: None,
            };
            prompts.lock().unwrap().track(
                target(pid, &start, "fixture"),
                Some(Delivery::Waiting),
                Some(watch),
                Origin::owner(),
                text,
                1,
            )
        };
        let record = |value: serde_json::Value| {
            let mut file = std::fs::OpenOptions::new();
            writeln!(file.append(true).open(&path).unwrap(), "{value}").unwrap();
        };
        let read = |text: &str| {
            record(json!({"type":"message","message":{"role":"user","content":text}}));
        };
        let delivery = |id: &str| {
            let list = prompts.lock().unwrap().list();
            list.into_iter().find(|p| p.prompt == id).unwrap().delivery
        };
        let instance = vendetta_instance::Instance::new("returned");
        instance.set_var("VENDETTA_TEST_RETURNED_MS", "3600000");
        let _entered = instance.enter();
        let (one, two, three) = (send("one\nmore "), send("two"), send("three"));
        record(json!({"type":"stopped"}));
        // Its harness may go on with it at once.
        assert!(!refresh(&prompts));
        read("one\nmore");
        assert!(refresh(&prompts));
        assert_eq!(delivery(&one), Some(Delivery::Read));
        assert_eq!(delivery(&two), Some(Delivery::Waiting));
        assert!(prompts.lock().unwrap().waits(pid));
        instance.set_var("VENDETTA_TEST_RETURNED_MS", "0");
        assert!(refresh(&prompts));
        for id in [&two, &three] {
            assert_eq!(delivery(id), Some(Delivery::Dropped));
        }
        assert!(!prompts.lock().unwrap().waits(pid));
        assert_eq!(prompts.lock().unwrap().unread(pid), ["two\nthree", "three"]);
        // Seen empty since: the same text there is someone's own.
        prompts.lock().unwrap().taken_out(pid);
        assert!(prompts.lock().unwrap().unread(pid).is_empty());
        let four = send("four");
        record(json!({"type":"stopped"}));
        assert!(refresh(&prompts));
        assert_eq!(delivery(&four), Some(Delivery::Dropped));
        assert_eq!(prompts.lock().unwrap().unread(pid), ["four"]);
        let next = send("next");
        read("next");
        assert!(refresh(&prompts));
        assert_eq!(delivery(&next), Some(Delivery::Read));
        assert!(prompts.lock().unwrap().unread(pid).is_empty());
    }

    /// OpenCode keeps what is queued at a stop or an exit, and another terminal may run it.
    #[test]
    fn a_message_of_a_harness_whose_plugin_writes_its_transcript_is_never_called_dropped() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        std::fs::write(&path, "").unwrap();
        let (pid, start) = own();
        let instance = vendetta_instance::Instance::new("plugin-written");
        instance.set_var("VENDETTA_TEST_RETURNED_MS", "0");
        let _entered = instance.enter();
        let stored = vendetta_layers_testing::STORED;
        // Its terminal has no plugin that would ever show it read.
        assert_eq!(
            Watch::transcript(&target(pid, &start, stored), "queued"),
            None
        );
        let prompts = std::sync::Mutex::new(Prompts::default());
        let send = |start: &str| {
            let watch = Watch::Transcript {
                path: Some(path.clone()),
                offset: 0,
                digest: digest("queued"),
                lines: 1,
                stopped_ms: None,
            };
            let to = target(pid, start, stored);
            let (delivery, watch) = (Some(Delivery::Waiting), Some(watch));
            let mut prompts = prompts.lock().unwrap();
            prompts.track(to, delivery, watch, Origin::owner(), "queued", 1)
        };
        let (runs, ended) = (send(&start), send("1"));
        let listed = || {
            let list = prompts.lock().unwrap().list();
            let list = list.into_iter().map(|p| (p.prompt, p.delivery));
            list.collect::<Vec<_>>()
        };
        assert_eq!(listed().len(), 2);
        std::fs::write(&path, "{\"type\":\"stopped\"}\n").unwrap();
        assert!(refresh(&prompts));
        // Nobody knows what becomes of that one now, so it is not listed.
        assert!(listed().iter().all(|(id, _)| *id != ended));
        assert_eq!(listed(), [(runs.clone(), Some(Delivery::Waiting))]);
        let read = json!({"type":"message","message":{"role":"user","content":"queued"}});
        std::fs::write(&path, format!("{{\"type\":\"stopped\"}}\n{read}\n")).unwrap();
        assert!(refresh(&prompts));
        assert_eq!(listed(), [(runs, Some(Delivery::Read))]);
    }

    #[test]
    fn a_waiting_prompt_whose_process_ended_is_dropped() {
        let prompts = std::sync::Mutex::new(Prompts::default());
        let id = prompts.lock().unwrap().track(
            target(u32::MAX - 1, "1", "claude"),
            Some(Delivery::Waiting),
            Some(Watch::Bridge {
                command: "a".repeat(32),
            }),
            Origin::owner(),
            "text",
            1,
        );
        let read = prompts.lock().unwrap().track(
            target(u32::MAX - 1, "1", "claude"),
            Some(Delivery::Read),
            None,
            Origin::owner(),
            "text",
            2,
        );
        assert!(refresh(&prompts));
        let list = values(prompts.lock().unwrap().list());
        let delivery =
            |id: &str| list.iter().find(|p| p["prompt"] == id).unwrap()["delivery"].clone();
        assert_eq!(delivery(&id), "dropped");
        assert_eq!(delivery(&read), "read");
    }

    #[test]
    fn only_a_prompt_its_bridge_still_holds_can_be_withdrawn_and_then_reads_cancelled() {
        let mut prompts = Prompts::default();
        let held = prompts.track(
            target(7, "1", "claude"),
            Some(Delivery::Waiting),
            Some(Watch::Bridge {
                command: "c".repeat(32),
            }),
            Origin::owner(),
            "held",
            1,
        );
        let typed = prompts.track(
            target(7, "1", "codex"),
            Some(Delivery::Waiting),
            Some(Watch::Transcript {
                path: None,
                offset: 0,
                digest: 1,
                lines: 1,
                stopped_ms: None,
            }),
            Origin::owner(),
            "typed",
            2,
        );
        let read = prompts.track(
            target(7, "1", "claude"),
            Some(Delivery::Read),
            None,
            Origin::owner(),
            "read",
            3,
        );
        let untracked = prompts.track(
            target(7, "1", "pi"),
            None,
            None,
            Origin::owner(),
            "untracked",
            4,
        );
        let listed = |prompts: &Prompts, id: &str| {
            values(prompts.list())
                .into_iter()
                .find(|p| p["prompt"] == id)
                .unwrap()
        };
        // Only the bridge-held one says it can be withdrawn.
        assert_eq!(listed(&prompts, &held)["cancellable"], true);
        for other in [&typed, &read, &untracked] {
            assert!(listed(&prompts, other).get("cancellable").is_none());
        }
        let (at, command) = prompts.withdrawable(&held).unwrap();
        assert_eq!((at.pid, command), (7, "c".repeat(32)));
        assert_eq!(
            prompts.withdrawable(&typed).unwrap_err(),
            NotWithdrawn::Held
        );
        assert_eq!(prompts.withdrawable(&read).unwrap_err(), NotWithdrawn::Read);
        assert_eq!(
            prompts.withdrawable(&untracked).unwrap_err(),
            NotWithdrawn::Held
        );
        assert_eq!(
            prompts.withdrawable("nope").unwrap_err(),
            NotWithdrawn::Unknown
        );
        // Withdrawn, it reads cancelled, once, and says so for a later look.
        let before = prompts.revision();
        assert!(prompts.cancel(&held, 9));
        assert!(!prompts.cancel(&held, 10));
        assert_eq!(prompts.revision(), before + 1);
        let cancelled = listed(&prompts, &held);
        assert_eq!(
            (
                cancelled["delivery"].clone(),
                cancelled["changed_ms"].clone()
            ),
            (json!("cancelled"), json!(9))
        );
        assert!(cancelled.get("cancellable").is_none());
        assert_eq!(
            prompts.withdrawable(&held).unwrap_err(),
            NotWithdrawn::Cancelled
        );
    }

    #[test]
    fn a_restart_finds_held_prompts_and_the_newest_read_one_by_text() {
        let mut prompts = Prompts::default();
        let (pid, start) = own();
        let process = target(pid, &start, "agy");
        let bridge = |command: &str| {
            Some(Watch::Bridge {
                command: command.into(),
            })
        };
        prompts.track(
            process.clone(),
            Some(Delivery::Read),
            None,
            Origin::owner(),
            "first",
            10,
        );
        prompts.track(
            process.clone(),
            Some(Delivery::Read),
            None,
            Origin::owner(),
            "second",
            20,
        );
        let held = prompts.track(
            process.clone(),
            Some(Delivery::Waiting),
            bridge("c1"),
            Origin::owner(),
            "queued",
            30,
        );
        let listed = prompts.held(&process);
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (listed[0].id.as_str(), listed[0].command.as_str()),
            (held.as_str(), "c1")
        );
        assert_eq!(listed[0].text, "queued");
        // Only the newest read keeps its text, and only when read since.
        let failed = prompts.last_read(&process, 15).unwrap();
        assert_eq!(failed.text, "second");
        assert!(prompts.last_read(&process, 25).is_none());
        prompts.forget_text(&failed.id);
        assert!(prompts.last_read(&process, 0).is_none());
        // Another process's are not its.
        assert!(prompts.held(&target(pid, "other", "agy")).is_empty());
        // Withdrawn: no longer held.
        assert!(prompts.cancel(&held, 40));
        assert!(prompts.held(&process).is_empty());
    }

    /// An old one still waiting is no newer for another that changed since.
    #[test]
    fn a_waiting_prompt_counts_by_its_own_time() {
        let mut prompts = Prompts::default();
        let (pid, start) = own();
        let process = target(pid, &start, "claude");
        let mut sent = |delivery, now| {
            let bridge = Some(Watch::Bridge {
                command: format!("c{now}"),
            });
            prompts.track(
                process.clone(),
                Some(delivery),
                bridge,
                Origin::owner(),
                "text",
                now,
            );
            prompts.waits_since(&process.conversation_key, 20)
        };
        assert!(!sent(Delivery::Waiting, 10));
        assert!(!sent(Delivery::Read, 30));
        assert!(sent(Delivery::Waiting, 40));
    }

    #[test]
    fn waiting_and_settled_prompts_are_bounded() {
        let mut prompts = Prompts::default();
        let (pid, start) = own();
        for n in 0..300 {
            prompts.track(
                target(pid, &start, "agy"),
                Some(Delivery::Waiting),
                None,
                Origin::owner(),
                "text",
                n,
            );
        }
        for n in 0..100 {
            prompts.track(
                target(pid, &start, "agy"),
                Some(Delivery::Read),
                None,
                Origin::owner(),
                "text",
                1000 + n,
            );
        }
        let list = values(prompts.list());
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
                target(pid, &start, "claude"),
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
        let listed = values(restarted.lock().unwrap().list_for("conversation"));
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0]["origin"], json!(brief));
        assert_eq!(listed[0]["text_hash"], prompt_hash("SECRET_BRIEF"));
        assert!(listed[0].get("delivery").is_none());
        assert_eq!(
            values(restarted.lock().unwrap().list_for("other"))[0]["origin"],
            json!(update)
        );
        assert!(
            values(restarted.lock().unwrap().list()).is_empty(),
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
            let listed = values(prompts.list_for("conversation"));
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
        let busy = values(again.list_for("busy"));
        assert_eq!(
            busy[0]["text_hash"],
            prompt_hash(&(MAX_REMEMBERED as i64 + 9).to_string())
        );
        assert!(
            values(again.list_for("conversation")).is_empty(),
            "the oldest are forgotten"
        );
    }

    #[test]
    fn the_listing_says_who_sent_each_prompt_and_hashes_its_text() {
        let mut prompts = Prompts::default();
        let (pid, start) = own();
        let followed = prompts.track(
            target(pid, &start, "claude"),
            Some(Delivery::Waiting),
            Some(Watch::Bridge {
                command: "a".repeat(32),
            }),
            Origin::of(OriginKind::Worker, Some("Team update".into())),
            "  Vendetta team update\n",
            1,
        );
        let untracked = prompts.track(
            target(pid, &start, "agy"),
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
        let list = values(prompts.list());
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
        let list = values(prompts.list());
        assert_eq!(
            list.iter().filter(|p| p.get("delivery").is_none()).count(),
            MAX_UNTRACKED
        );
        assert!(list.iter().any(|p| p["prompt"] == followed.as_str()));
    }

    #[test]
    fn who_sent_the_same_words_are_told_with_the_last_first() {
        let mut prompts = Prompts::default();
        let one = Origin::of(OriginKind::Agent, Some("One".into()));
        let two = Origin::of(OriginKind::Agent, Some("Two".into()));
        for (origin, at_ms) in [(&two, 30_000), (&one, 10_000), (&Origin::owner(), 40_000)] {
            prompts.record(
                "chat".into(),
                prompt_hash("continue"),
                origin.clone(),
                at_ms,
            );
        }
        let sent = |at_ms| prompts.senders_of("chat", " continue\n", at_ms);
        assert_eq!(sent(50_000), [(two, 30_000), (one.clone(), 10_000)]);
        assert_eq!(sent(24_999), [(one, 10_000)]);
        assert!(prompts.senders_of("other", "continue", 50_000).is_empty());
    }
}
