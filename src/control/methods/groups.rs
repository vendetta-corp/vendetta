//! Group chats, a member's side (docs/protocol.md, "Group members"): what a
//! group's keeper asks of the worker that runs a member's agent. A turn is
//! recorded, synced, before its prompt is submitted, and submitted once.

use super::{
    Arc, Context, Control, Duration, InputBlockReason, Instant, Method, Result, Value, bail,
    ensure, json, transcripts, uploads,
};
use std::{
    collections::BTreeSet,
    sync::{Condvar, Mutex},
};
use vendetta_agents::agents::{
    group_members::{self, Claimed, Membership, State, Turn},
    kept, limit_resume, prompts, relay, restarts,
};
use vendetta_people::people::sandboxes::route::groups as sandboxes;
use vendetta_protocol::{
    group_prompt, now_ms_i64, peer_identity,
    rpc::{control::Done, conversation::Sent, groups::*},
    sandbox_identity, worker_identity,
};

pub(super) const METHODS: &[Method] = &[
    ("group_member", group_member),
    ("group_file", group_file),
    ("group_turn_start", group_turn_start),
    ("group_turn_stop", group_turn_stop),
    ("group_leave", group_leave),
];

/// How long a member started again has to take input before its turn waits for
/// the keeper's next try.
const READY: Duration = Duration::from_secs(120);
/// How long an agent at rest has to take a prompt before nobody saw it taken.
const TAKEN: Duration = Duration::from_secs(20);
/// How long another call for the same turn is waited for.
const SAME: Duration = Duration::from_secs(170);
/// How long after a prompt a listing may still show the agent as before it.
const SETTLED_MS: i64 = 60_000;
/// How often a stopped turn is looked at until it is over.
const STOPS: Duration = Duration::from_secs(2);
/// The most pictures a prompt carries itself; more go as files.
const MAX_PICTURES: usize = 10;
const MAX_PICTURES_BYTES: usize = 16 * 1024 * 1024;

/// Who keeps the group a call is about, as the connection says it.
struct Keeper {
    /// Its worker; none for this one, and in a sandbox for the host.
    id: Option<String>,
    stamp: Option<Stamp>,
}

impl Keeper {
    /// The group's place, as this worker sees it.
    fn place(&self, place: &Place) -> Place {
        match &self.stamp {
            Some(stamp) => place.clone().passed(&stamp.caller, &stamp.worker),
            None => place.clone(),
        }
    }

    /// Where the agent `key` names works: this worker's word, or the
    /// coordinator's, never its sandbox's. Or why that is no group's place.
    fn place_of(&self, key: &str) -> Result<Place, Why> {
        if let Some((name, _)) = sandbox_identity(key) {
            return sandboxes::place(name);
        }
        Ok(if self.stamp.as_ref().is_some_and(|stamp| stamp.made) {
            Place::Host { worker: None }
        } else {
            Place::Own {}
        })
    }
}

/// Things done one at a time by name, the next waiting its turn.
struct Lanes {
    busy: Mutex<BTreeSet<String>>,
    freed: Condvar,
}

/// One of [`Lanes`], free again when dropped.
struct Lane {
    lanes: &'static Lanes,
    name: String,
}

impl Lanes {
    const fn new() -> Self {
        Self {
            busy: Mutex::new(BTreeSet::new()),
            freed: Condvar::new(),
        }
    }

    fn enter(&'static self, name: String) -> Result<Lane> {
        let busy = self
            .busy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let wait = vendetta_protocol::deadline("GROUP_SAME", SAME);
        let (mut busy, _) = self
            .freed
            .wait_timeout_while(busy, wait, |busy| busy.contains(&name))
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !busy.insert(name.clone()) {
            // Not known what became of it, so never taken for a refusal.
            return Err(
                vendetta_protocol_rt::Uncertain("This turn is still being sent".into()).into(),
            );
        }
        Ok(Lane { lanes: self, name })
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.lanes
            .busy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.name);
        self.lanes.freed.notify_all();
    }
}

vendetta_instance::instance_local! {
    static LANES: Lanes = const { Lanes::new() };
}

/// Why a turn did not start, and what the keeper needs to know with it.
struct Refused {
    why: Why,
    resets_ms: Option<i64>,
    conversation: Option<String>,
}

impl From<Why> for Refused {
    fn from(why: Why) -> Self {
        Self {
            why,
            resets_ms: None,
            conversation: None,
        }
    }
}

impl From<InputBlockReason> for Refused {
    fn from(reason: InputBlockReason) -> Self {
        match reason {
            InputBlockReason::Approval => Why::Approval,
            InputBlockReason::QuestionPending => Why::Question,
            InputBlockReason::Stopped => Why::Escaped,
            InputBlockReason::Working
            | InputBlockReason::Busy
            | InputBlockReason::Taken
            | InputBlockReason::AfterTurn => Why::Working,
            _ => Why::NoInput,
        }
        .into()
    }
}

/// Whether an agent in this permission mode asks the owner before it acts; an
/// unknown mode is not known to.
fn asks(mode: Option<&str>) -> bool {
    matches!(mode, Some("default" | "plan" | "acceptEdits"))
}

/// A running agent as the listing has it.
fn text<'a>(agent: &'a Value, field: &str) -> &'a str {
    agent[field].as_str().unwrap_or_default()
}

impl Control {
    /// Who asks: the keeper on this worker, the owner's worker the
    /// coordinator stamped, or in a sandbox its host. An agent, a plugin, the
    /// owner's shell, a person's link and a made host are none of these.
    fn keeper(&self, name: &str) -> Result<Keeper> {
        if self.is_coordinator_link() {
            if let Some(stamp) = self.group_stamp.clone().filter(|_| self.is_linked_owner()) {
                return Ok(Keeper {
                    id: Some(stamp.caller.clone()),
                    stamp: Some(stamp),
                });
            }
        } else if self.is_sandbox_link()
            || (self.worker_caller()
                && !self.without_peers
                && !self.sandboxes_only
                && self.person.is_none())
        {
            return Ok(Keeper {
                id: None,
                stamp: None,
            });
        }
        bail!("owner_only: {name} is only for the worker that keeps the group")
    }

    /// The running agent of a conversation, else of a process, as listed now.
    fn running(&mut self, conversation: &str, process: &str) -> Result<Option<Value>> {
        let listing = self.call("list_agents", json!({}))?;
        let agents = listing["agents"].as_array().cloned().unwrap_or_default();
        let named = |field: &str, key: &str| {
            agents
                .iter()
                .find(|agent| !key.is_empty() && agent[field] == key)
                .cloned()
        };
        Ok(named("conversation_key", conversation)
            .or_else(|| named("process_key", conversation))
            .or_else(|| named("process_key", process)))
    }

    /// A conversation's newest record, its agent exited.
    fn exited(&mut self, conversation: &str) -> Result<Option<Value>> {
        let listing = self.call("list_history", json!({"conversation_key": conversation}))?;
        Ok(listing["entries"]
            .as_array()
            .and_then(|entries| entries.first())
            .cloned())
    }

    /// What a keeper learns of one of this worker's own agents, and the agent
    /// as listed, running or exited.
    fn member_state(&mut self, agent: &str) -> Result<(MemberState, Value)> {
        let found = match self.running(agent, "")? {
            Some(agent) => Some(agent),
            None => self.exited(agent)?,
        };
        let Some(agent) = found else {
            let gone = MemberState {
                reason: Some(Why::Gone),
                ..MemberState::default()
            };
            return Ok((gone, Value::Null));
        };
        let provider = text(&agent, "provider").to_owned();
        let reason = if agent["master"] == true {
            Some(Why::Master)
        } else if !vendetta_agents::agents::harness::capabilities(&provider).transcripts {
            Some(Why::NoTranscripts)
        } else {
            None
        };
        let state = MemberState {
            ok: reason.is_none(),
            reason,
            place: None,
            name: text(&agent, "title").to_owned(),
            provider,
            conversation: text(&agent, "conversation_key").to_owned(),
            standing: Standing {
                asks: asks(agent["permission_mode"].as_str()),
                shared_with: Vec::new(),
            },
            cursor: None,
        };
        Ok((state, agent))
    }

    /// Where reading the replies of the conversation of `id` starts now, none
    /// at its start, and whether it has had no prompt yet.
    fn cursor(&mut self, id: &str) -> Result<(Option<String>, bool)> {
        let (provider, session, conversation, hint) = self.message_target(id)?;
        // Its harness writes none before the first prompt, or has not even
        // named the conversation.
        let Some(peek) = transcripts::peek(&provider, &session, hint.as_deref(), None)? else {
            return Ok((None, true));
        };
        let new = peek.messages.is_empty();
        let read = transcripts::read(
            &provider,
            &session,
            &conversation,
            hint.as_deref(),
            None,
            None,
        )?;
        Ok(((!read.cursor.is_empty()).then_some(read.cursor), new))
    }

    /// Whether a listed agent is at rest, so a turn would mix with nothing:
    /// idle, or with only background work of its own.
    fn rests(&self, agent: &Value) -> Result<(), Refused> {
        let conversation = text(agent, "conversation_key");
        if agent["starting"] == true {
            return Err(Why::Starting.into());
        }
        if restarts::is_coming(conversation, true) {
            return Err(Why::Resuming.into());
        }
        if agent["question_pending"] == true {
            return Err(Why::Question.into());
        }
        match text(agent, "state") {
            "approval" => return Err(Why::Approval.into()),
            "limited" => {
                let resets_ms = agent["limit_resets_ms"].as_i64();
                return Err(Refused {
                    resets_ms,
                    ..Refused::from(if resets_ms.is_some() {
                        Why::Limit
                    } else {
                        Why::LimitUnknown
                    })
                });
            }
            "running" if !agent["background"].is_object() => return Err(Why::Working.into()),
            "idle" | "input" | "running" => {}
            _ => return Err(Why::NoInput.into()),
        }
        if limit_resume::is_due(conversation) {
            return Err(Why::Resuming.into());
        }
        // A prompt just sent may show in no listing yet.
        let (prompted_ms, waiting) = prompts::activity()
            .get(conversation)
            .copied()
            .unwrap_or_default();
        let unseen = prompted_ms > agent["updated_ms"].as_i64().unwrap_or(0)
            && now_ms_i64().saturating_sub(prompted_ms) < SETTLED_MS;
        if waiting || unseen {
            return Err(Why::Working.into());
        }
        Ok(())
    }

    /// The member's agent, started again when it exited and waited for until
    /// it takes input.
    fn member_agent(&mut self, membership: &Membership) -> Result<Value, Refused> {
        let gone = |_| Refused::from(Why::Gone);
        let Membership {
            conversation,
            process,
            ..
        } = membership;
        if let Some(agent) = self.running(conversation, process).map_err(gone)? {
            return Ok(agent);
        }
        // Being started already, by a restart or an earlier try.
        if restarts::is_coming(conversation, false) {
            return Err(Why::Starting.into());
        }
        let entry = self
            .exited(conversation)
            .map_err(gone)?
            .ok_or(Refused::from(Why::Gone))?;
        if let Err(error) = self.call("resume_agent", json!({"id": entry["id"]})) {
            restarts::came(conversation);
            eprintln!("Group turns: a member did not start again: {error:#}");
            return Err(Why::Gone.into());
        }
        let deadline = Instant::now() + vendetta_protocol::deadline("GROUP_READY", READY);
        while Instant::now() < deadline {
            if let Ok(Some(agent)) = self.running(conversation, "")
                && agent["starting"] != true
                && self
                    .prompt_preflight(text(&agent, "id"), false, false)
                    .is_ok()
            {
                return Ok(agent);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(Why::Starting.into())
    }

    /// Everything a turn needs, checked in order, up to its record.
    fn prepare(
        &mut self,
        args: &GroupTurnStart,
        membership: &Membership,
    ) -> Result<Ready, Refused> {
        let agent = self.member_agent(membership)?;
        let conversation = text(&agent, "conversation_key").to_owned();
        let process = text(&agent, "process_key").to_owned();
        if conversation != args.conversation {
            // Cleared, and its harness has not named the new one yet.
            if conversation == process {
                return Err(Why::Starting.into());
            }
            return Err(Refused {
                conversation: Some(conversation),
                ..Why::Conversation.into()
            });
        }
        self.rests(&agent)?;
        let id = text(&agent, "id").to_owned();
        let background = agent["state"] == "running";
        self.prompt_preflight(&id, background, false)?;
        let to = lane(&args.member);
        let files = args
            .files
            .iter()
            .map(|file| Some((file.entry, uploads::group_file(&to, &file.upload)?)))
            .collect::<Option<Vec<_>>>()
            .ok_or(Refused::from(Why::Files))?;
        // Just before the submit, so settling it later knows where to look.
        let (cursor, new) = self
            .cursor(&id)
            .map_err(|_| Refused::from(Why::NoTranscripts))?;
        Ok(Ready {
            standing: Standing {
                asks: asks(agent["permission_mode"].as_str()),
                shared_with: Vec::new(),
            },
            provider: text(&agent, "provider").to_owned(),
            process,
            conversation,
            id,
            background,
            files,
            cursor,
            new,
        })
    }

    /// Starts one of this worker's own members' turns, or answers what its
    /// record says.
    fn start_turn(&mut self, args: &GroupTurnStart, title: &str) -> Result<TurnStarted> {
        let lanes = LANES.instance_value();
        // The same call twice at once: the second gets the first's answer.
        let _turn = lanes.enter(format!("turn {}", args.turn))?;
        let groups = group_members::checked().map_err(anyhow::Error::msg)?;
        if let Some(turn) = groups.turn(&args.turn) {
            return recorded(turn, &args.member);
        }
        let Some(membership) = groups.member(&args.member).cloned() else {
            return refuse(args, Why::NotMember.into());
        };
        // Two groups may ask one agent: one after the other.
        let _agent = lanes.enter(format!("agent {}", membership.conversation))?;
        let ready = match self.prepare(args, &membership) {
            Ok(ready) => ready,
            Err(refused) => return refuse(args, refused),
        };
        let claimed = group_members::update(|groups| {
            // It left, or its turn was stopped, while this one got ready.
            if groups.member(&args.member).is_none() {
                return Ok(None);
            }
            let claimed = groups.claim(Turn {
                cursor: ready.cursor.clone(),
                conversation: ready.conversation.clone(),
                process: ready.process.clone(),
                ..record(args, State::Sending)
            })?;
            if claimed == Claimed::New {
                groups.latest(&args.turn);
            }
            Ok(Some(claimed))
        })?;
        match claimed {
            None => return refuse(args, Why::NotMember.into()),
            Some(Claimed::Known(turn)) => return recorded(&turn, &args.member),
            Some(Claimed::New) => {}
        }
        relay::begin_group_quiet(&ready.conversation, now_ms_i64(), &args.turn);
        let mut answer = self.submit(args, title, &ready);
        answer.standing = ready.standing;
        let state = if answer.taken {
            State::Taken
        } else if answer.rejected {
            relay::undo_group_quiet(&ready.conversation, &args.turn);
            State::Rejected
        } else {
            State::NotConfirmed
        };
        group_members::update(|groups| {
            if let Some(turn) = groups.turn_mut(&args.turn) {
                turn.state = state;
                turn.answer = Some(answer.clone());
            }
            Ok(())
        })?;
        // A Stop that came meanwhile found it on its way.
        self.watch_stops();
        Ok(answer)
    }

    /// Submits a recorded turn's prompt, and waits until the agent took it.
    fn submit(&mut self, args: &GroupTurnStart, title: &str, ready: &Ready) -> TurnStarted {
        let not_confirmed = TurnStarted {
            not_confirmed: true,
            ..TurnStarted::default()
        };
        let (pictures, files) = pictures(&ready.provider, &ready.files);
        let prompt = group_prompt::with_files(&args.text, &files);
        let origin = prompts::Origin::of(prompts::OriginKind::Group, Some(title.to_owned()));
        self.sending_as = Some(origin.clone());
        // A harness would name it from the prompt's first lines, which are the
        // group's: Vendetta names it from the message.
        self.naming = ready
            .new
            .then(|| vendetta_harness::native::Naming::From(args.text.clone()));
        let sent = if pictures.is_empty() {
            self.call(
                "send_message",
                json!({"id": ready.id, "text": prompt, "require_idle": !ready.background}),
            )
        } else {
            // No picture is followed by its sender; a group's is, by its text.
            let target = self.prompt_target(&ready.id);
            let watch = target
                .as_ref()
                .and_then(|target| prompts::Watch::transcript(target, &prompt));
            let named = self.naming_for(&ready.id, &prompt);
            let sent = self.send_image(&ready.id, &pictures, &prompt, !ready.background);
            if sent.as_ref().is_ok_and(|sent| sent["submitted"] == true) {
                self.named(named, &ready.provider);
                self.track_prompt(
                    &mut Sent::submitted(&ready.id),
                    target.map(|target| (target, origin)),
                    &prompt,
                    prompts::Delivery::Waiting,
                    watch,
                );
            }
            sent
        };
        self.sending_as = None;
        self.naming = None;
        let sent = match sent {
            Ok(sent) => sent,
            Err(error) => {
                eprintln!("Group turns: a prompt may not have arrived: {error:#}");
                return not_confirmed;
            }
        };
        if sent["submitted"] != true {
            let why = serde_json::from_value::<InputBlockReason>(sent["reason"].clone())
                .map_or(Refused::from(Why::NoInput), Refused::from);
            return TurnStarted {
                rejected: true,
                reason: Some(why.why),
                ..TurnStarted::default()
            };
        }
        if self.taken(&ready.conversation, &prompt) {
            return TurnStarted {
                taken: true,
                ..TurnStarted::default()
            };
        }
        not_confirmed
    }

    /// Whether the agent of `conversation` took `prompt` in time.
    fn taken(&self, conversation: &str, prompt: &str) -> bool {
        let Some(prompts) = &self.prompts else {
            return false;
        };
        let hash = vendetta_protocol::reference::prompt_hash(prompt);
        let deadline = Instant::now() + vendetta_protocol::deadline("GROUP_TAKEN", TAKEN);
        loop {
            let delivery = prompts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .list_for(conversation)
                .into_iter()
                .find(|sent| sent.text_hash == hash)
                .and_then(|sent| sent.delivery);
            match delivery {
                Some(prompts::Delivery::Read) => return true,
                Some(prompts::Delivery::Waiting) if Instant::now() < deadline => {}
                _ => return false,
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Ends turn `turn` once it can be: whether it is over. Only while it is
    /// the agent's current one, so never another prompt's.
    fn end_turn(&mut self, turn: &Turn) -> Result<bool> {
        let Some(agent) = self.running(&turn.conversation, &turn.process)? else {
            return Ok(true);
        };
        match relay::standing(text(&agent, "conversation_key"), &turn.id) {
            relay::Standing::Over => return Ok(true),
            // It ends by itself.
            relay::Standing::Joined => {}
            relay::Standing::Runs => {
                if agent["state"] == "running" {
                    self.call("interrupt_agent", json!({"id": agent["id"]}))?;
                }
            }
        }
        Ok(false)
    }

    /// Looks at the stopped turns until each is over, on one thread of its
    /// own: one just taken, or at an open card, cannot be interrupted yet.
    pub(crate) fn watch_stops(&self) {
        vendetta_instance::instance_local! {
            static WATCHING: Mutex<bool> = const { Mutex::new(false) };
        }
        let stopped = || -> Vec<Turn> {
            let groups = group_members::current();
            let mut turns: Vec<Turn> = groups.turns.clone();
            turns.retain(|turn| turn.stopped && turn.latest.is_some());
            turns
        };
        let mut watching = WATCHING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *watching || stopped().is_empty() {
            return;
        }
        let terminals: Arc<_> = self.terminals.clone();
        let spawned = vendetta_instance::Builder::new()
            .name("group-stops".into())
            .spawn(move || {
                let mut control = Self::new(terminals).local_only();
                let every = vendetta_protocol::timer("GROUP_STOPS", STOPS);
                loop {
                    let turns = stopped();
                    let mut watching = WATCHING
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if turns.is_empty() {
                        *watching = false;
                        return;
                    }
                    drop(watching);
                    for turn in &turns {
                        match control.end_turn(turn) {
                            Ok(true) => over(&turn.id),
                            Ok(false) => {}
                            Err(error) => eprintln!("Group turns: not stopped yet: {error:#}"),
                        }
                    }
                    std::thread::sleep(every);
                }
            });
        *watching = spawned.is_ok();
    }
}

/// Goes on with the stops the last worker had not carried out.
pub(crate) fn resume_stops(socket: std::path::PathBuf) -> Result<()> {
    let host = vendetta_agents::terminals::terminal::open(Some(socket))?;
    Control::new(host).watch_stops();
    Ok(())
}

/// What [`Control::prepare`] found: the agent, at rest, and what its turn takes.
struct Ready {
    id: String,
    provider: String,
    conversation: String,
    process: String,
    /// Its own background work runs.
    background: bool,
    files: Vec<(usize, std::path::PathBuf)>,
    cursor: Option<String>,
    /// The turn's prompt is its conversation's first.
    new: bool,
    standing: Standing,
}

/// A member's name among this worker's: what its files are kept under.
fn lane(member: &Member) -> String {
    format!("group {}/{}", member.group, member.no)
}

/// A turn's record before anything is known of it.
fn record(args: &GroupTurnStart, state: State) -> Turn {
    Turn {
        id: args.turn.clone(),
        group: args.member.group.clone(),
        no: args.member.no,
        conversation: args.conversation.clone(),
        process: String::new(),
        at_ms: now_ms_i64(),
        state,
        cursor: None,
        stopped: false,
        latest: None,
        answer: None,
    }
}

/// What a turn's record answers its call with.
fn recorded(turn: &Turn, member: &Member) -> Result<TurnStarted> {
    ensure!(
        turn.group == member.group && turn.no == member.no,
        "This turn is another member's"
    );
    Ok(turn.answer.clone().unwrap_or(TurnStarted {
        not_confirmed: true,
        ..TurnStarted::default()
    }))
}

/// Records that a turn did not start, and never will under its ID; or answers
/// as the record it got meanwhile says.
fn refuse(args: &GroupTurnStart, refused: Refused) -> Result<TurnStarted> {
    let answer = TurnStarted {
        rejected: true,
        reason: Some(refused.why),
        resets_ms: refused.resets_ms,
        conversation: refused.conversation,
        ..TurnStarted::default()
    };
    let claimed = group_members::update(|groups| {
        groups.claim(Turn {
            answer: Some(answer.clone()),
            ..record(args, State::Rejected)
        })
    })?;
    match claimed {
        Claimed::New => Ok(answer),
        Claimed::Known(turn) => recorded(&turn, &args.member),
    }
}

/// A turn's prompt is about to go again to its restarted agent: quiet as the
/// first time. Not one that was stopped meanwhile.
pub(super) fn sent_again(prompt: &str) -> Result<()> {
    let turn = prompt
        .lines()
        .next()
        .and_then(group_prompt::turn_of)
        .context("Not a group's prompt")?;
    let conversation = group_members::update(|groups| {
        let known = groups.turn(turn).context("No record of this turn")?;
        ensure!(!known.stopped, "This turn was stopped");
        let conversation = known.conversation.clone();
        groups.latest(turn);
        Ok(conversation)
    })?;
    relay::begin_group_quiet(&conversation, now_ms_i64(), turn);
    Ok(())
}

/// Turn `id` is over: nothing of it is quiet any more.
fn over(id: &str) {
    let saved = group_members::update(|groups| {
        if let Some(turn) = groups.turn_mut(id) {
            turn.latest = None;
        }
        Ok(())
    });
    if let Err(error) = saved {
        eprintln!("Group turns: {error:#}");
    }
}

/// The pictures a harness takes with the prompt itself, as many as go in one,
/// and the other files, each by its message's number.
fn pictures(
    provider: &str,
    files: &[(usize, std::path::PathBuf)],
) -> (Vec<vendetta_media::Image>, Vec<(usize, String)>) {
    let native = vendetta_agents::agents::harness::capabilities(provider).native_images;
    let mut pictures: Vec<vendetta_media::Image> = Vec::new();
    let mut others = Vec::new();
    let mut room = MAX_PICTURES_BYTES;
    for (entry, path) in files {
        let fits = native
            && pictures.len() < MAX_PICTURES
            && std::fs::metadata(path)
                .is_ok_and(|file| file.len() <= vendetta_media::MAX_IMAGE_BYTES as u64);
        let picture = fits
            .then(|| std::fs::read(path).ok())
            .flatten()
            .and_then(|bytes| vendetta_media::Image::from_bytes(bytes).ok())
            .filter(|picture| picture.bytes().len() <= room);
        match picture {
            Some(picture) => {
                room -= picture.bytes().len();
                pictures.push(picture);
            }
            None => others.push((*entry, path.to_string_lossy().into_owned())),
        }
    }
    (pictures, others)
}

/// Whether an agent may join a group, and with `join`, its joining.
fn group_member(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupMember = serde_json::from_value(arguments)?;
    let refused = |reason, place| {
        Ok(serde_json::to_value(MemberState {
            reason: Some(reason),
            place,
            ..MemberState::default()
        })?)
    };
    if peer_identity(&args.agent).is_some() {
        return refused(Why::Shared, None);
    }
    ensure!(
        worker_identity(&args.agent).is_none() && !args.agent.is_empty(),
        "This agent is on another worker"
    );
    let place = match keeper.place_of(&args.agent) {
        Ok(place) => place,
        Err(why) => return refused(why, None),
    };
    if let Some(join) = &args.join
        && keeper.place(&join.place) != place
    {
        return refused(Why::Place, Some(place));
    }
    let membership = |state: &MemberState, process: String| Membership {
        group: args
            .join
            .as_ref()
            .map_or_else(String::new, |join| join.group.clone()),
        no: args.join.as_ref().map_or(0, |join| join.no),
        keeper: keeper.id.clone(),
        place: place.clone(),
        sandbox: None,
        conversation: state.conversation.clone(),
        process,
        before: Vec::new(),
    };
    let mut state = if let Some((sandbox, inner)) = sandbox_identity(&args.agent) {
        let within = GroupMember {
            agent: inner.to_owned(),
            join: args.join.as_ref().map(within),
        };
        let mut state = if args.join.is_some() {
            let kept = Membership {
                sandbox: Some(sandbox.to_owned()),
                conversation: args.agent.clone(),
                ..membership(&MemberState::default(), String::new())
            };
            sandboxes::join(sandbox, kept, &within)?
        } else {
            serde_json::from_value(sandboxes::call(sandbox, name, &within)?)?
        };
        state.standing.shared_with = sandboxes::shared_with(&args.agent);
        state
    } else {
        let (mut state, agent) = control.member_state(&args.agent)?;
        if state.ok && args.join.is_some() {
            let process = text(&agent, "process_key").to_owned();
            state.cursor = control.cursor(text(&agent, "id"))?.0;
            let joins = membership(&state, process.clone());
            group_members::update(|groups| groups.join(joins))?;
            // A member stays: it is no longer one that goes once idle.
            let keys = [state.conversation.clone(), process];
            let keys: Vec<String> = keys.into_iter().filter(|key| !key.is_empty()).collect();
            kept::EPHEMERAL.update(|ephemeral| kept::set(ephemeral, &keys, false))?;
        }
        state
    };
    state.place = Some(place);
    Ok(serde_json::to_value(state)?)
}

/// A member as its sandbox's own worker is told of it: there, every agent is
/// its own, and which sandbox it is the host has checked.
fn within(member: &Member) -> Member {
    Member {
        place: Place::Own {},
        ..member.clone()
    }
}

/// The sandbox whose own worker answers for this member, once its place is
/// the group's; none for this worker's own agent.
fn placed<'a>(
    keeper: &Keeper,
    agent: &'a str,
    member: &Member,
) -> Result<Option<(&'a str, &'a str)>> {
    ensure!(
        keeper.place_of(agent).as_ref() == Ok(&keeper.place(&member.place)),
        "group_place: this agent does not work in the group's place"
    );
    Ok(sandbox_identity(agent))
}

fn group_file(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupFile = serde_json::from_value(arguments)?;
    if let Some((sandbox, inner)) = placed(&keeper, &args.agent, &args.member)? {
        let within = GroupFile {
            agent: inner.to_owned(),
            member: within(&args.member),
            ..args.clone()
        };
        return sandboxes::call(sandbox, name, &within);
    }
    ensure!(
        group_members::current().member(&args.member).is_some(),
        "group_member: this agent is not in the group"
    );
    Ok(serde_json::to_value(uploads::stage_for_group(
        &args,
        &lane(&args.member),
    )?)?)
}

fn group_turn_start(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupTurnStart = serde_json::from_value(arguments)?;
    ensure!(
        vendetta_protocol::text_ok(&args.text, group_prompt::MAX_PROMPT),
        "A turn's prompt is 1 byte to 64 KiB of text"
    );
    let title = match group_prompt::find(&args.text).as_slice() {
        [found] if found.turn == args.turn && found.at == (0..args.text.len()) => {
            found.title.clone()
        }
        _ => bail!("Not the prompt of this turn"),
    };
    let Ok(within_sandbox) = placed(&keeper, &args.agent, &args.member) else {
        return Ok(serde_json::to_value(refuse(&args, Why::Place.into())?)?);
    };
    let Some((sandbox, inner)) = within_sandbox else {
        return Ok(serde_json::to_value(control.start_turn(&args, &title)?)?);
    };
    let mut started: TurnStarted = serde_json::from_value(sandboxes::call(
        sandbox,
        name,
        &GroupTurnStart {
            agent: inner.to_owned(),
            member: within(&args.member),
            ..args.clone()
        },
    )?)?;
    started.standing.shared_with = sandboxes::shared_with(&args.agent);
    Ok(serde_json::to_value(started)?)
}

fn group_turn_stop(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupTurnStop = serde_json::from_value(arguments)?;
    ensure!(group_prompt::turn_id(&args.turn), "Not a turn's ID");
    if let Some((sandbox, inner)) = placed(&keeper, &args.agent, &args.member)? {
        let within = GroupTurnStop {
            agent: inner.to_owned(),
            member: within(&args.member),
            turn: args.turn.clone(),
        };
        return sandboxes::call(sandbox, name, &within);
    }
    let start = GroupTurnStart {
        agent: args.agent.clone(),
        member: args.member.clone(),
        turn: args.turn.clone(),
        conversation: String::new(),
        text: String::new(),
        files: Vec::new(),
    };
    // Not seen yet: it never starts, however late its call comes.
    let claimed = group_members::update(|groups| {
        let claimed = groups.claim(Turn {
            stopped: true,
            answer: Some(TurnStarted {
                rejected: true,
                reason: Some(Why::Stopped),
                ..TurnStarted::default()
            }),
            ..record(&start, State::Rejected)
        })?;
        if let Some(turn) = groups.turn_mut(&args.turn) {
            turn.stopped = true;
        }
        Ok(claimed)
    })?;
    let over = match claimed {
        Claimed::New => true,
        Claimed::Known(turn) if turn.state == State::Rejected || turn.latest.is_none() => true,
        Claimed::Known(turn) => {
            let ended = turn.state != State::Sending && control.end_turn(&turn).unwrap_or(false);
            if ended {
                over(&turn.id);
            } else {
                control.watch_stops();
            }
            ended
        }
    };
    Ok(serde_json::to_value(TurnStopped { over })?)
}

fn group_leave(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let keeper = control.keeper(name)?;
    let args: GroupLeave = serde_json::from_value(arguments)?;
    let ends = |member: &Membership| {
        member.keeper == keeper.id
            && match (&args.gone, &args.kept) {
                (Some(gone), None) => member.group == gone.group && member.no == gone.no,
                (None, Some(kept)) => !kept
                    .iter()
                    .any(|kept| kept.group == member.group && kept.no == member.no),
                _ => false,
            }
    };
    ensure!(
        args.gone.is_some() != args.kept.is_some(),
        "group_leave names one member, or all that are kept"
    );
    end_memberships(ends)?;
    Ok(serde_json::to_value(Done {})?)
}

/// Ends the memberships whose groups a worker that is `lost` keeps.
pub(crate) fn end_keepers(lost: impl Fn(&str) -> bool) -> Result<()> {
    let gone = |member: &Membership| member.keeper.as_deref().is_some_and(&lost);
    if group_members::checked()
        .map_err(anyhow::Error::msg)?
        .members
        .iter()
        .any(gone)
    {
        end_memberships(gone)?;
    }
    Ok(())
}

/// Ends the memberships `gone` says; the sandboxes they were in are told, one
/// out of reach once it is linked again.
fn end_memberships(gone: impl Fn(&Membership) -> bool) -> Result<()> {
    let within: BTreeSet<String> = group_members::current()
        .members
        .iter()
        .filter(|member| gone(member))
        .filter_map(|member| member.sandbox.clone())
        .collect();
    group_members::update(|groups| {
        groups.leave(&gone);
        Ok(())
    })?;
    relay::members_left();
    for sandbox in within {
        sandboxes::changed(&sandbox);
    }
    Ok(())
}
