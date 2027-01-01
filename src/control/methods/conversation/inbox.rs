//! Messages saved before they are given (`message_log::inbox`): taking one under its sender's
//! request, and giving each conversation's, one at a time and in their order, until its agent
//! has it. What the log says is where it goes on after any crash.

use super::prompts::{close_shown, deliver, owners_own};
use super::*;
use super::{hearing, queue};
use std::sync::{Condvar, Mutex};
use vendetta_agents::agents::{
    annotations::worker_note,
    bindings, harness, homes,
    launch::last_start,
    message_log::{
        Sending, Went, attached,
        inbox::{self, Error, Kept, Message, Starts},
    },
    prompts::{Delivery, withdraw},
};
use vendetta_people::people::sandboxes::route::saved as sandboxes;
use vendetta_protocol::rpc::conversation::{
    Cancelled, EditPrompt, Edited, GivenRow, Origin, OriginKind, SendMessage, SendRefusal, Sent,
};
use vendetta_protocol::rpc::{Request, homes::TakeWaiting};

/// How soon one that waits is tried again, and how seldom at last: the longer it has waited, the
/// less often. `VENDETTA_TEST_INBOX_AGAIN_MS` and `VENDETTA_TEST_INBOX_RARELY_MS` in a test.
const AGAIN: Duration = Duration::from_secs(1);
const RARELY: Duration = Duration::from_secs(5);
/// The same for an agent that isn't running.
const ENDED_RARELY: Duration = Duration::from_secs(30);
/// How often one its harness holds is asked for again, as one it lost would never go.
const LOOKS: Duration = Duration::from_secs(30);
/// How often, and for how long, one is asked for that no answer says has arrived, before it is told
/// as one that may have. `VENDETTA_TEST_INBOX_UNSURE_MS` in a test.
const UNSURE_TRIES: u32 = 10;
const UNSURE: Duration = Duration::from_secs(60);
/// How many conversations are given to at once, and how many of one sandbox beside them: one that
/// answers slowly holds up its own alone.
const GIVERS: usize = 8;
const GIVERS_OF_SANDBOX: usize = 2;
/// How long a restart or an idle stop waits for a message that is being given.
const GIVES: Duration = Duration::from_secs(5);
/// How often the files of what waits are dated on.
const FILES: Duration = Duration::from_secs(60 * 60);

/// When this worker last tried a message, and what it found.
struct Asked {
    at: Instant,
    /// Since when it is as it is.
    since: Instant,
    now: Now,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Now {
    /// Its harness has it.
    Has,
    /// Its harness has this command, which holds what comes until it ends.
    Runs,
    /// Nothing went, for a reason that may pass, where it is known.
    Waits(Option<InputBlockReason>),
    Ended,
    /// Asked this often without a clear answer.
    Unsure(u32),
    /// Its turn has not come.
    Queued,
}

vendetta_instance::instance_local! {
    static ASKED: Mutex<HashMap<String, Asked>> = Mutex::new(HashMap::new());
}
vendetta_instance::instance_local! {
    /// The conversations given to at this moment.
    static GIVING: (Mutex<HashSet<String>>, Condvar) =
        (Mutex::new(HashSet::new()), Condvar::new());
}

/// Gives to one conversation: nobody else does meanwhile.
pub(in crate::control::methods) struct Claim(String);

impl Claim {
    fn take(conversation: &str) -> Option<Self> {
        let mut giving = GIVING.0.lock().unwrap();
        let sandbox = |key| vendetta_protocol::sandbox_identity(key).map(|(name, _)| name);
        let of = sandbox(conversation);
        let most = of.map_or(GIVERS, |_| GIVERS_OF_SANDBOX);
        let beside = giving.iter().filter(|key| sandbox(key) == of).count();
        (beside < most && giving.insert(conversation.to_owned()))
            .then(|| Self(conversation.to_owned()))
    }

    /// For a restart or an idle stop, which nothing is given during: the process that ends would have it. One being
    /// given is waited for; none when that takes too long.
    pub(in crate::control::methods) fn of_restart(conversation: &str) -> Option<Self> {
        let giving = GIVING.0.lock().unwrap();
        let limit = vendetta_protocol::deadline("INBOX_GIVES", GIVES);
        let gives = |giving: &mut HashSet<String>| giving.contains(conversation);
        let (mut giving, _) = GIVING.1.wait_timeout_while(giving, limit, gives).unwrap();
        giving
            .insert(conversation.to_owned())
            .then(|| Self(conversation.to_owned()))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        GIVING.0.lock().unwrap().remove(&self.0);
        GIVING.1.notify_all();
        inbox::look();
    }
}

pub(super) fn asked(request: &str, now: Now) {
    let mut asked = ASKED.lock().unwrap();
    let at = Instant::now();
    let since = asked
        .get(request)
        .filter(|asked| std::mem::discriminant(&asked.now) == std::mem::discriminant(&now))
        .map_or(at, |asked| asked.since);
    asked.insert(request.to_owned(), Asked { at, since, now });
}

impl Asked {
    /// How long until it is tried again.
    fn rests(&self) -> Duration {
        let soon = vendetta_protocol::timer("INBOX_AGAIN", AGAIN);
        let waited = self.at.duration_since(self.since) / 8;
        let every = match self.now {
            Now::Has => LOOKS,
            Now::Runs => soon.max(vendetta_protocol::timer("INBOX_RARELY", RARELY)),
            Now::Waits(_) => waited.clamp(
                soon,
                soon.max(vendetta_protocol::timer("INBOX_RARELY", RARELY)),
            ),
            Now::Ended => waited.clamp(soon, soon.max(ENDED_RARELY)),
            Now::Unsure(_) | Now::Queued => soon * 2,
        };
        every.saturating_sub(self.at.elapsed())
    }
}

/// What waits for `conversation` is tried at once: something changed there.
pub(in crate::control::methods) fn soon(conversation: &str) {
    if let Ok(messages) = inbox::unsettled() {
        let mut asked = ASKED.lock().unwrap();
        for message in messages {
            if message.conversation_key() == conversation {
                asked.remove(&message.request);
            }
        }
    }
    inbox::look();
}

/// Shows `message` as its row has it.
pub(super) fn show(control: &Control, message: &Message) {
    // The queue shows what is in it.
    if !message.is_queued()
        && let Some(prompts) = &control.prompts
    {
        let now = chrono::Utc::now().timestamp_millis();
        prompts.lock().unwrap().keep(message, now);
    }
}

/// Whether its agent did not read it yet, as far as its harness said.
fn unread(control: &Control, message: &Message) -> bool {
    let prompts = control.prompts.as_ref();
    prompts
        .and_then(|prompts| prompts.lock().unwrap().still_waits(&message.request))
        .unwrap_or(true)
}

/// How `message` stands, as its sender hears it.
fn stands(control: &mut Control, id: &str, message: &Message) -> Sent {
    use inbox::State;
    let delivery = match message.state {
        State::Waiting => Some(Delivery::Waiting),
        State::Given if unread(control, message) => Some(Delivery::Waiting),
        State::Given | State::Read => Some(Delivery::Read),
        State::Cancelled => Some(Delivery::Cancelled),
        State::Refused => {
            if let Some(reason) = message.reason() {
                return refused(id, reason);
            }
            Some(Delivery::Dropped)
        }
        // Asked for by its id, it is not known any more.
        State::MayHaveArrived => Some(Delivery::Waiting),
    };
    Sent {
        prompt: Some(message.request.clone()),
        delivery,
        reason: (message.state == State::Waiting)
            .then(|| {
                // One just taken starts the sandbox those before it wait for.
                let holds = || {
                    holds_up(message).filter(|why| {
                        *why != InputBlockReason::SandboxStopped
                            || stays_stopped(&message.conversation_key())
                    })
                };
                let known = message.reason().or_else(holds);
                let known = known.or_else(|| asks(control, id, message));
                // Just taken for an agent that is to be started.
                known.or_else(|| {
                    message
                        .kept
                        .starts
                        .as_ref()
                        .map(|_| InputBlockReason::Ended)
                })
            })
            .flatten()
            .map(SendRefusal::Blocked),
        ..Sent::submitted(id)
    }
}

/// Why the message waits that `message`, not tried yet, is behind. While that one is tried again its
/// row has no reason: the last try's stands.
fn holds_up(message: &Message) -> Option<InputBlockReason> {
    let messages = inbox::unsettled().ok()?;
    let last = |request: &str| match ASKED.lock().unwrap().get(request)?.now {
        Now::Waits(reason) => reason,
        _ => None,
    };
    messages
        .iter()
        .take_while(|other| other.request != message.request)
        .filter(|other| other.conversation_key() == message.conversation_key())
        .filter(|other| !hearing::steps_aside(other))
        .find_map(|other| other.reason().or_else(|| last(&other.request)))
}

/// The approval the agent `id` waits for. It holds up a message behind one not read yet too, though
/// no try has said so.
fn asks(control: &mut Control, id: &str, message: &Message) -> Option<InputBlockReason> {
    let asks = if message.in_sandbox() {
        matches!(sandboxes::runs(&message.session), sandboxes::Runs::Yes(agent) if agent.asks)
    } else {
        let (_, agent) = control.resolve_recent(id).ok()?;
        agent.state == super::super::State::Approval
    };
    asks.then_some(InputBlockReason::Approval)
}

/// `sent` with the row of `message`, which is saved.
fn named(sent: Sent, message: &Message) -> Sent {
    Sent {
        row: Some(GivenRow {
            source: message.request.clone(),
            ts_ms: message.at_ms,
        }),
        ..sent
    }
}

/// Its id is another message's: that one's state says nothing of it.
const ID_TAKEN: &str = "id_taken: Another message already has this one's id, so this one was not \
     saved or sent. Send it again.";
/// The same of its own sender, whose agent went on to a new conversation since.
const ID_SAVED_BEFORE: &str = "id_taken: A message with this id was already saved to the earlier \
     conversation. Nothing more was sent.";

fn id_taken(id: &str, message: &Message, origin: &Origin) -> Sent {
    let why = match is_from(message, origin) {
        true => ID_SAVED_BEFORE,
        false => ID_TAKEN,
    };
    Sent {
        reason: Some(SendRefusal::Other(why.into())),
        ..Sent::refused(id)
    }
}

/// Whether `message` is one of the sender `origin` names. What it is called may change, but of a
/// person nothing else is known.
fn is_from(message: &Message, origin: &Origin) -> bool {
    let from = &message.kept.origin;
    from.kind == origin.kind
        && from.conversation_key == origin.conversation_key
        && (from.kind != OriginKind::Person || from.name == origin.name)
}

fn refused(id: &str, reason: InputBlockReason) -> Sent {
    Sent {
        reason: Some(SendRefusal::Blocked(reason)),
        ..Sent::refused(id)
    }
}

/// Takes a message, once, where its agent's are saved: it is on the disk when this answers, and
/// given at once when nothing is before it. One sent under no request gets an ID of its own, by
/// which it is asked for again when no answer says whether it went. None for one that is sent
/// directly, whose fate the log has no part in.
pub(super) fn take(control: &mut Control, name: &str, args: &SendMessage) -> Result<Option<Sent>> {
    let past = control.archives.get(&args.id).cloned();
    let saves = match (control.agents.get(&args.id), &past) {
        (Some(identity), _) => !identity.session_id.is_empty() && inbox::saves(identity.can()),
        (None, Some(entry)) => {
            !entry.session_id.is_empty() && inbox::saves(harness::of_entry(entry))
        }
        // It may be saved from before, under an ID its agent no longer has.
        (None, None) => args.request.is_some(),
    };
    let saves = saves || args.after_turn;
    // Which conversation that is, where it is known.
    let named = match (control.agents.get(&args.id), &past) {
        (Some(held), _) => Some((held.provider.to_string(), held.session_id.clone())),
        (None, Some(entry)) => Some((entry.provider.clone(), entry.session_id.clone())),
        (None, None) => None,
    }
    .filter(|(_, session)| !session.is_empty());
    let known = control.agents.contains_key(&args.id) || past.is_some();
    ensure!(
        !args.after_turn || named.is_some() || !known,
        queue::STARTING
    );
    let whom = |control: &mut Control, kept: &Kept| match &past {
        Some(_) if !may_start(control, kept) => Ok(None),
        Some(entry) => Ok(Some(Whom {
            key: (entry.provider.clone(), entry.session_id.clone()),
            conversation: vendetta_agents::agents::lifecycle::conversation(entry),
            process: process_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
            ),
            // Not where the listing that calls it over is old.
            ended: control.agent_ended(&args.id),
            starts: true,
        })),
        None => {
            let starts = may_start(control, kept);
            let held = control.agents.get(&args.id);
            let held = held.map(|held| (held.provider.to_string(), held.session_id.clone()));
            let key = match (control.resolve(&args.id), held) {
                (Ok((_, agent)), _) => (agent.provider.to_string(), agent.session_id),
                // It ended since it was listed: to who may start it that is a past one.
                (Err(_), Some(held)) if starts && control.agent_ended(&args.id) => held,
                (Err(error), _) => return Err(InputBlockReason::from_error(error).into()),
            };
            let (conversation, process) = control.identity_keys(&args.id)?;
            Ok(Some(Whom {
                key,
                conversation,
                process,
                ended: control.agent_ended(&args.id),
                starts,
            }))
        }
    };
    save(control, name, args, (saves, false), named, whom)
}

/// [`take`] for an agent in a sandbox of this host's: `chat`, when messages to it are saved here.
pub(in crate::control::methods) fn take_for_sandbox(
    control: &mut Control,
    chat: Option<sandboxes::Chat>,
    args: &SendMessage,
) -> Result<Option<Sent>> {
    let saves =
        (chat.as_ref()).is_some_and(|chat| chat.saves || args.after_turn) && args.files.is_empty();
    let named = (chat.as_ref()).map(|chat| (chat.provider.clone(), chat.conversation.clone()));
    let whom = |control: &mut Control, kept: &Kept| {
        let Some(chat) = chat else {
            return Ok(None);
        };
        let starts = may_start(control, kept);
        let ended =
            chat.ended || matches!(sandboxes::runs(&chat.conversation), sandboxes::Runs::Ended);
        if ended && !starts {
            ensure!(chat.ended, InputBlockReason::Ended);
            return Ok(None);
        }
        Ok(Some(Whom {
            key: (chat.provider, chat.conversation.clone()),
            conversation: chat.conversation,
            process: chat.process,
            // Nothing is started before it is known to have ended.
            ended: ended || chat.unsure && starts,
            starts,
        }))
    };
    save(control, "send_message", args, (saves, true), named, whom)
}

/// Whether a message to an agent that ended, or is being stopped, starts it: its owner's, and that of anyone else
/// who may resume it with `resume_agent`. Not one of a person it is shared with, whose resume is
/// checked where it is asked for, nor one of this worker's own, as a team update.
fn may_start(control: &Control, kept: &Kept) -> bool {
    kept.owners || !control.worker_caller() && control.person.is_none()
}

/// Whose message it is to be: the conversation as the log files it and by its key, and the agent
/// that runs it, or last did.
struct Whom {
    key: (String, String),
    conversation: String,
    process: String,
    ended: bool,
    /// Its message starts an agent that ended.
    starts: bool,
}

/// Saves a message for `whom`, where `saves` says that this is done, and gives it when nothing is
/// before it. An error that is an [`InputBlockReason`] refuses it. The same request again is the same
/// message from the same sender alone, and to the same conversation: `named`, where that is known.
fn save(
    control: &mut Control,
    name: &str,
    args: &SendMessage,
    (saves, in_sandbox): (bool, bool),
    named_as: Option<(String, String)>,
    whom: impl FnOnce(&mut Control, &Kept) -> Result<Option<Whom>>,
) -> Result<Option<Sent>> {
    ensure!(
        args.request.as_deref().is_none_or(SendMessage::is_request),
        "A request is 1 to 64 letters, digits, \"-\" or \"_\""
    );
    let cancelled = |request: &str| {
        Ok(Some(Sent {
            prompt: Some(request.to_owned()),
            delivery: Some(Delivery::Cancelled),
            ..Sent::submitted(&args.id)
        }))
    };
    if let Some(request) = &args.request
        && inbox::is_never_taken(request)
    {
        return cancelled(request);
    }
    // To a sandbox's it may be saved from before, whatever that sandbox takes now.
    let looks = saves || in_sandbox && args.request.is_some();
    if args.require_idle || !looks {
        return Ok(None);
    }
    let request = &match &args.request {
        Some(request) => request.clone(),
        None => vendetta_protocol_rt::process::uuid()?,
    };
    match inbox::find(request) {
        Ok(Some(message)) => {
            let there = (message.harness.clone(), message.session.clone());
            let origin = origin_of(control, args, in_sandbox)?;
            let same = named_as.is_none_or(|named| named == there) && is_from(&message, &origin);
            return Ok(Some(match same {
                true => named(stands(control, &args.id, &message), &message),
                false => id_taken(&args.id, &message, &origin),
            }));
        }
        Ok(None) if !saves => return Ok(None),
        // It was in the queue, and is not any more.
        Ok(None) if args.after_turn && inbox::is_over(request)? => {
            return Ok(Some(Sent {
                prompt: Some(request.clone()),
                ..Sent::submitted(&args.id)
            }));
        }
        Ok(None) => {}
        Err(Error::Damaged | Error::Newer(_)) => return Ok(None),
        Err(_) if inbox::never_opens() => return Ok(None),
        Err(Error::DiskFull) if args.request.is_none() => {
            return Ok(Some(refused(&args.id, InputBlockReason::DiskFull)));
        }
        // An earlier try may have saved it, also where the full disk keeps the log closed.
        Err(error) => return Err(error.into()),
    }
    let (text, mut kept) = match written(control, name, args, in_sandbox)? {
        Ok(written) => written,
        Err(reason) => return Ok(Some(refused(&args.id, reason))),
    };
    let Whom {
        key,
        conversation,
        process,
        ended,
        starts,
    } = match whom(control, &kept) {
        Ok(Some(whom)) => whom,
        Ok(None) if attached::are_kept(&kept.files) => return Ok(None),
        Ok(None) => return Ok(Some(refused(&args.id, InputBlockReason::FilesGone))),
        Err(error) => {
            let reason = error.downcast::<InputBlockReason>()?;
            return Ok(Some(refused(&args.id, reason)));
        }
    };
    if !inbox::has_files(&key, &kept) {
        return Ok(Some(refused(&args.id, InputBlockReason::FilesGone)));
    }
    homes::ensure_takes(&conversation)?;
    // Updates that wait for a manager go together, in one turn.
    if args.request.is_none()
        && is_team_update(&kept)
        && let Some(message) = inbox::join(&key, &text, &kept)?
    {
        show(control, &message);
        inbox::changed();
        return Ok(Some(named(stands(control, &args.id, &message), &message)));
    }
    // Sent after its agent ended, or a stop of it began.
    let ended = ended || is_stopping(&process);
    if args.after_turn {
        queue::check(&key, &text, &kept)?;
        kept.after_turn = Some(Default::default());
        queue::begins(&conversation);
    }
    let starts = starts && !args.after_turn;
    let after = process.clone();
    let waiting_to_leave = homes::elsewhere(&conversation)
        .is_some_and(|home| home.state == vendetta_protocol::rpc::homes::HomeState::Waiting);
    kept.starts = ((ended || waiting_to_leave) && starts).then_some(Starts {
        after: process,
        times: 0,
        at_ms: 0,
    });
    let claim = (!args.after_turn)
        .then(|| Claim::take(&conversation))
        .flatten();
    let message = match inbox::accept(&key, request, &text, &kept) {
        Ok(message) => message,
        Err(Error::DiskFull) => return Ok(Some(refused(&args.id, InputBlockReason::DiskFull))),
        // Its cancel came while this was on its way here.
        Err(Error::Settled(inbox::State::Cancelled)) => return cancelled(request),
        Err(error) => return Err(error.into()),
    };
    // Another came under its id since that was looked for.
    if (&message.harness, &message.session) != (&key.0, &key.1) || !is_from(&message, &kept.origin)
    {
        return Ok(Some(id_taken(&args.id, &message, &kept.origin)));
    }
    show(control, &message);
    // From here on it is saved: whatever happens, that is what its sender hears.
    if !message.kept.recordings.is_empty() {
        let _ = message.wait(InputBlockReason::Transcribing);
        inbox::changed();
        let message = inbox::find(request).ok().flatten().unwrap_or(message);
        show(control, &message);
        return Ok(Some(named(stands(control, &args.id, &message), &message)));
    }
    let first = claim.is_some()
        && homes::ensure_here(&conversation).is_ok()
        && !ended
        && !control.archives.contains_key(&args.id)
        && message.state == inbox::State::Waiting
        && inbox::unsettled().is_ok_and(|messages| {
            let before = |other: &&Message| other.request != message.request;
            messages
                .iter()
                .take_while(before)
                .filter(|other| other.conversation_key() == conversation)
                .all(|other| !unread(control, other) || hearing::steps_aside(other))
        });
    if first {
        let sent = give(control, &args.id, &message, false);
        // Its sandbox was first to know that it ends.
        if in_sandbox
            && starts
            && matches!(
                sent.reason,
                Some(SendRefusal::Blocked(InputBlockReason::Ended))
            )
        {
            let _ = message.starts(Starts {
                after,
                times: 0,
                at_ms: 0,
            });
        }
        return Ok(Some(named(sent, &message)));
    }
    if ended {
        // Those before it are looked at again, as this one may start their agent.
        soon(&conversation);
    }
    inbox::changed();
    Ok(Some(named(stands(control, &args.id, &message), &message)))
}

/// Who sends the message.
fn origin_of(control: &mut Control, args: &SendMessage, in_sandbox: bool) -> Result<Origin> {
    if let Some(origin) = &args.origin
        && !control.relays_decided_origins()
    {
        claimed_origin(origin)?;
    }
    match in_sandbox {
        // Whether it is the owner's own is decided here.
        true => {
            let claimed = args.origin.as_ref().map(serde_json::to_value).transpose()?;
            Ok(serde_json::from_value(
                control.origin_for_sandbox(claimed)?,
            )?)
        }
        false => control.prompt_origin(args.origin.clone()),
    }
}

/// The words of a message as its agent gets them, and what giving it needs; or why it is not taken.
fn written(
    control: &mut Control,
    name: &str,
    args: &SendMessage,
    in_sandbox: bool,
) -> Result<std::result::Result<(String, Kept), InputBlockReason>> {
    let origin = origin_of(control, args, in_sandbox)?;
    let owners = owners_own(control, name, args.origin.as_ref())?;
    // Its sender's lines are written once it has all its words.
    let hears = !args.recordings.is_empty();
    ensure!(!hears || owners, super::prompts::NOT_HEARD);
    // What is said is never a command; what is typed before it may be.
    let said = hears && hearing::said_first(&args.text, &args.recordings);
    let text = if hears || control.already_written() {
        args.text.clone()
    } else {
        vendetta_protocol::prompt_lines::written(&origin, &args.text)
    };
    let ends_planning = !said && vendetta_protocol::prompt_lines::ends_planning(&text);
    ensure!(
        !ends_planning || owners || !control.resolve(&args.id).is_ok_and(|(_, to)| to.headless),
        super::prompts::PLAN_OFF
    );
    if !said && never_taken(&text) {
        return Ok(Err(InputBlockReason::NativeInspection));
    }
    let takes = match hears {
        true => text.len() <= inbox::MAX_TEXT && hearing::fit(&text, &args.recordings),
        false => vendetta_protocol::text_ok(&text, inbox::MAX_TEXT),
    };
    if !takes {
        return Ok(Err(InputBlockReason::Unavailable));
    }
    let kept = Kept {
        origin,
        owners,
        command: !said && text.trim_start().starts_with('/'),
        schedule: control.schedule_sent(args),
        naming: control.naming.clone(),
        to: None,
        given_ms: None,
        cancelled: false,
        starts_by: None,
        starts: None,
        about: match text == args.text {
            true => control.about.clone(),
            false => Vec::new(),
        },
        files: args.files.clone(),
        recordings: args.recordings.clone(),
        after_turn: None,
        group: None,
    };
    Ok(Ok((text, kept)))
}

fn is_team_update(kept: &Kept) -> bool {
    kept.origin == vendetta_protocol::prompt_lines::Own::TeamUpdate.origin()
}

/// Saves a team update for the declared manager `stopped`, which is not running: whether its harness
/// has that done. Nothing here starts it.
pub(in crate::control::methods) fn save_for(
    control: &mut Control,
    stopped: &vendetta_agents::agents::bindings::Declared,
    text: &str,
) -> Result<bool> {
    let (Some(conversation), Some(session)) = (stopped.conversation_key(), &stopped.session_id)
    else {
        return Ok(false);
    };
    let whom = Whom {
        key: (stopped.provider.clone(), session.clone()),
        conversation: conversation.to_owned(),
        process: stopped.process_key.clone().unwrap_or_default(),
        ended: true,
        // Its declaration does, not the row.
        starts: false,
    };
    let args = SendMessage {
        text: text.to_owned(),
        ..Default::default()
    };
    let saves = (
        inbox::saves(harness::of_conversation(stopped.provider.as_str(), session)),
        false,
    );
    let saved = save(control, "send_message", &args, saves, None, |_, _| {
        Ok(Some(whom))
    })?;
    match saved {
        Some(sent) if sent.rejected => match sent.reason {
            Some(SendRefusal::Blocked(reason)) => Err(reason.into()),
            _ => anyhow::bail!("It was not saved"),
        },
        saved => Ok(saved.is_some()),
    }
}

/// `message`, a team update that waited, as it is to go now; none when nothing of it is left to
/// tell, or it changed meanwhile and is looked at again.
fn as_it_stands(control: &Control, message: Message) -> Option<Message> {
    use vendetta_agents::agents::relay::{Left, left};
    let manager = message.conversation_key();
    match left(&manager, &message.text, &message.kept.about) {
        Left::All => Some(message),
        Left::Some(text, about) => {
            let now = inbox::rewrite(&message, &text, about).ok().flatten()?;
            show(control, &now);
            Some(now)
        }
        Left::Nothing => {
            // Not with an update that was added since it was read.
            if let Ok(true) = inbox::over(&message)
                && let Ok(Some(now)) = inbox::find(&message.request)
            {
                show(control, &now);
            }
            None
        }
    }
}

const IN_USE: &str = "That chat's id is in use";

/// Refuses a create with the id of a conversation there is, which would go on with that: one with a
/// session file, or messages other than its own first. A chat starts again for its owner.
pub(in crate::control::methods) fn refuse_used(
    control: &mut Control,
    provider: &str,
    chat: &str,
) -> Result<()> {
    if !harness::capabilities(provider).session_at_launch || control.goes_on_with_a_chat()? {
        return Ok(());
    }
    let begun = harness::capabilities(provider).transcripts
        && harness::sessions::locate(provider, chat, None)?.is_some();
    ensure!(!begun && !inbox::has_others(provider, chat)?, IN_USE);
    // It starts in the folder and on the model its first message was saved with.
    let first = match inbox::never_opens() {
        true => None,
        false => inbox::find(chat)?,
    };
    let saved_by = first.map(|first| first.kept.origin.conversation_key);
    let own = control.prompt_origin(None)?.conversation_key;
    ensure!(saved_by.is_none_or(|by| by.is_some() && by == own), IN_USE);
    Ok(())
}

/// Saves the first message of the conversation `chat` that `provider` is about to begin, filed as
/// `session`, under that id as its request, once: whether it is saved. False where no message to its agents is. `waits`
/// for a chat that starts its agent later; else this call does.
pub(in crate::control::methods) fn save_first(
    control: &mut Control,
    provider: &str,
    (chat, session): (&str, &str),
    (text, images, files): (&str, &[vendetta_media::Image], &[String]),
    waits: bool,
) -> Result<bool> {
    let its = harness::capabilities(provider);
    if !its.session_at_launch || !inbox::saves(its) {
        return Ok(false);
    }
    let failed = |error: Error| match error {
        Error::DiskFull => InputBlockReason::DiskFull.into(),
        error => anyhow::Error::from(error).context("The first message could not be saved"),
    };
    match inbox::find(chat) {
        Ok(Some(message)) => {
            ensure!(message.session == session, IN_USE);
            return Ok(true);
        }
        // Told of one saved before, whose row is gone.
        Ok(None) if text.is_empty() && images.is_empty() => return Ok(false),
        Ok(None) => {}
        Err(_) if inbox::never_opens() => return Ok(false),
        Err(error) => return Err(failed(error)),
    }
    let (mut text, mut files) = (text.to_owned(), files.to_vec());
    for image in images {
        let path = vendetta_agents::agents::staged::keep_image(image)?;
        text = vendetta_protocol::with_photo_file(&text, &path);
        files.push(path.to_string_lossy().into_owned());
    }
    let args = SendMessage {
        text,
        files,
        ..SendMessage::default()
    };
    let in_sandbox = session != chat;
    let (text, mut kept) = written(control, "create_agent", &args, in_sandbox)??;
    let waits = if waits { STARTS } else { Duration::ZERO };
    kept.starts_by = Some(chrono::Utc::now().timestamp_millis() + waits.as_millis() as i64);
    let key = (provider.to_owned(), session.to_owned());
    ensure!(inbox::has_files(&key, &kept), InputBlockReason::FilesGone);
    let message = inbox::accept(&key, chat, &text, &kept).map_err(failed)?;
    show(control, &message);
    Ok(true)
}

/// Refuses a chat whose agent, were it to move here, could not be told first where it is: that is
/// saved until the chat lives here, and what became of it must be known from its harness's word or
/// from its transcript.
pub(crate) fn ensure_can_be_told(provider: &str, session: &str) -> Result<()> {
    let its = harness::of_conversation(provider, session);
    ensure!(
        its.saves_messages || its.matches_messages,
        "unsupported: no message to a {provider} agent is saved"
    );
    ensure!(
        !inbox::never_opens(),
        "unsupported: the message log of this computer can't be opened, and what a moved chat is \
         told first is saved there"
    );
    Ok(())
}

/// Whether `message` was typed to an agent whose harness knows it under no id: its transcript alone
/// tells what became of it, and asked for again it would be typed twice.
fn is_typed_once(message: &Message) -> bool {
    let its = harness::of_conversation(&message.harness, &message.session);
    !message.in_sandbox() && its.matches_messages && !its.saves_messages
}

/// Saves what the agent of `conversation`, which moves here, is told first, once under `request`: it
/// starts the agent as soon as the chat lives here ([`homes::holds`]).
pub(crate) fn save_moved(conversation: &str, request: &str, text: &str) -> Result<()> {
    let (provider, session) = vendetta_protocol::conversation_identity(conversation)
        .context("It names no conversation")?;
    ensure_can_be_told(provider, session)?;
    // One of a move given up may wait here still, where nothing was heard of that.
    take_back_moved(|message| {
        message.conversation_key() == conversation && message.request != request
    })?;
    let origin = vendetta_protocol::prompt_lines::Own::Moved.origin();
    let kept = Kept {
        origin,
        owners: false,
        command: false,
        schedule: None,
        naming: None,
        to: None,
        given_ms: None,
        cancelled: false,
        after_turn: None,
        group: None,
        starts_by: None,
        starts: Some(starts_after_all(conversation)),
        about: Vec::new(),
        files: Vec::new(),
        recordings: Vec::new(),
    };
    inbox::accept(
        &(provider.to_owned(), session.to_owned()),
        request,
        text,
        &kept,
    )?;
    Ok(())
}

/// Whether an agent runs `conversation`; an error where that is not known.
pub(in crate::control::methods) fn runs(control: &mut Control, conversation: &str) -> Result<bool> {
    Ok(running(control, conversation)?.is_some())
}

/// Saves a group's turn for the member in `conversation`, once under its id. With `starts` it
/// starts an agent that has exited, as an owner's message does.
pub(in crate::control::methods) fn accept_group(
    control: &mut Control,
    conversation: &str,
    (turn, text): (&str, &str),
    of: inbox::GroupTurn,
    files: Vec<String>,
    starts: bool,
) -> Result<()> {
    let (harness, session) =
        vendetta_protocol::logged_identity(conversation).context("It names no conversation")?;
    let starts = starts && !runs(control, conversation)?;
    let kept = Kept {
        starts: starts.then(|| starts_after_all(conversation)),
        files,
        ..Kept::of_group(of)
    };
    queue::begins(conversation);
    let key = (harness.to_owned(), session.to_owned());
    match inbox::accept(&key, turn, text, &kept) {
        Err(Error::DiskFull) => bail!(InputBlockReason::DiskFull),
        saved => saved?,
    };
    inbox::changed();
    Ok(())
}

/// For a message that starts its agent here, whoever closed the run the chat had here before.
fn starts_after_all(conversation: &str) -> Starts {
    let last = super::super::moves::last_run(conversation);
    Starts {
        after: last.map(|run| run.process()).unwrap_or_default(),
        times: 0,
        at_ms: 0,
    }
}

vendetta_instance::instance_local! {
    /// The messages being handed on. One that comes back before it is over here is none of them any
    /// more: else it would be over at both.
    static HANDING: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::default();
}

fn handing() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<String>> {
    HANDING.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Saves a message handed on from the computer the chat was at before, once under its id.
pub(in crate::control::methods) fn take_waiting(asked: &TakeWaiting) -> Result<()> {
    let (provider, session) = vendetta_protocol::conversation_identity(&asked.agent)
        .context("It names no conversation")?;
    homes::ensure_here(&asked.agent)?;
    let mut kept: Kept = serde_json::from_value(asked.kept.clone())?;
    // What was tried there says nothing here.
    (kept.to, kept.given_ms) = (None, None);
    // One of the queue waits for a turn to end, and starts nothing.
    let starts = kept.owners && kept.after_turn.is_none() || kept.starts.is_some();
    kept.starts = starts.then(|| starts_after_all(&asked.agent));
    let key = (provider.to_owned(), session.to_owned());
    let mut handing = handing();
    match inbox::accept_back(&key, &asked.request, &asked.text, &kept) {
        // Taken before, and over by now.
        Ok(_) | Err(Error::Settled(_)) => {}
        Err(error) => return Err(error.into()),
    }
    handing.remove(&asked.request);
    drop(handing);
    inbox::changed();
    Ok(())
}

/// Hands on what waits here for chats that another computer has now. Each goes under its own id, so
/// one whose answer was lost is one there still; it is over here once that computer has it.
pub(crate) fn hand_on(beat: &dyn Fn()) -> Result<()> {
    let mut stays = Ok(());
    let mut messages = inbox::unsettled()?;
    // A queue goes in its order, which the other computer keeps as it comes.
    messages.sort_by_key(|message| message.kept.after_turn.as_ref().map(|queued| queued.place));
    let mut held = HashSet::new();
    for message in messages {
        let key = message.conversation_key();
        if message.is_queued() && held.contains(&key) {
            continue;
        }
        let settled = homes::elsewhere(&key).is_some_and(|home| {
            home.state == vendetta_protocol::rpc::homes::HomeState::Settled && !home.deleted
        });
        // The keeper of its group gives that to its member there.
        if settled && message.is_groups() {
            if message.state == inbox::State::Waiting {
                message.settle(inbox::State::Cancelled, Some("moved"))?;
            }
            continue;
        }
        // The words still to come are sent here.
        if settled
            && message.state == inbox::State::Waiting
            && message.kept.recordings.is_empty()
            && let Some(there) = homes::present(&key)
        {
            beat();
            // One that can't go holds up no other, but those behind it in its queue.
            let gone = hand_on_one(&message, there, beat);
            if gone.is_err() && message.is_queued() {
                held.insert(key);
            }
            stays = gone.and(stays);
        }
    }
    stays
}

fn hand_on_one(message: &Message, there: String, beat: &dyn Fn()) -> Result<()> {
    let (mut text, mut kept) = (message.text.clone(), message.kept.clone());
    for file in &mut kept.files {
        // One that is gone is named as it was: its owner hears there that it lacks.
        if !Path::new(file).exists() {
            continue;
        }
        let path = stage(&there, file, beat)?;
        text = text.replace(file.as_str(), &path);
        *file = path;
    }
    let asked = serde_json::to_value(TakeWaiting {
        agent: there.clone(),
        request: message.request.clone(),
        text,
        kept: serde_json::to_value(kept)?,
    })?;
    handing().insert(message.request.clone());
    let taken = crate::worker::fleet::agent_call(&there, TakeWaiting::METHOD, asked);
    let mut handing = handing();
    if handing.remove(&message.request) && taken.is_ok() {
        message.settle(inbox::State::Cancelled, Some(inbox::HANDED_ON))?;
    }
    taken.map(|_| ())
}

/// Writes `file` at the computer of the agent `there`: its path there.
fn stage(there: &str, file: &str, beat: &dyn Fn()) -> Result<String> {
    use base64::Engine as _;
    use std::io::Read as _;
    use vendetta_protocol::rpc::people::{MAX_STAGED_PIECE, StageAgentFile, StagedAgentFile};
    let mut source = std::fs::File::open(file)?;
    let size = source.metadata()?.len();
    ensure!(size > 0, "An empty file cannot be sent");
    let extension = Path::new(file).extension().and_then(|end| end.to_str());
    let extension = extension.context("A file without an extension cannot be sent")?;
    let (mut upload, mut offset) = (None, 0);
    loop {
        beat();
        let mut piece = vec![0; (size - offset).min(MAX_STAGED_PIECE as u64) as usize];
        source.read_exact(&mut piece)?;
        let asked = StageAgentFile {
            id: String::new(),
            upload,
            offset,
            size,
            data: base64::engine::general_purpose::STANDARD.encode(&piece),
            video: ["mp4", "mov"].contains(&extension),
            extension: extension.to_owned(),
        };
        let staged = crate::worker::fleet::chat_call(
            there,
            StageAgentFile::METHOD,
            serde_json::to_value(asked)?,
        )?;
        let staged: StagedAgentFile = serde_json::from_value(staged)?;
        if let Some(path) = staged.path {
            return Ok(path.to_string_lossy().into_owned());
        }
        offset += piece.len() as u64;
        ensure!(offset < size, "The file was not taken");
        upload = Some(staged.upload);
    }
}

/// Takes back what [`save_moved`] saved for a chat that did not come after all.
pub(crate) fn forget_moved() -> Result<()> {
    let settled = |home: vendetta_protocol::rpc::homes::ChatHome| {
        home.state == vendetta_protocol::rpc::homes::HomeState::Settled
    };
    take_back_moved(|message| homes::elsewhere(&message.conversation_key()).is_some_and(settled))
}

fn take_back_moved(which: impl Fn(&Message) -> bool) -> Result<()> {
    let origin = vendetta_protocol::prompt_lines::Own::Moved.origin();
    for message in inbox::unsettled()? {
        if message.kept.origin == origin
            && message.state == inbox::State::Waiting
            && which(&message)
        {
            message.settle(inbox::State::Cancelled, None)?;
        }
    }
    Ok(())
}

/// What became of a first message saved under its conversation's id.
pub(in crate::control::methods) enum First {
    /// None is saved there.
    Unknown,
    Waits,
    /// Given to its agent, which has yet to take it into a turn.
    Given(GivenRow),
    Went(GivenRow),
    Not(String),
}

pub(in crate::control::methods) fn first(chat: &str) -> First {
    use inbox::State;
    if inbox::never_opens() {
        return First::Unknown;
    }
    let message = match inbox::find(chat) {
        Ok(Some(message)) => message,
        Ok(None) => return First::Unknown,
        Err(_) => return First::Waits,
    };
    let row = GivenRow {
        source: message.request.clone(),
        ts_ms: message.at_ms,
    };
    match message.state {
        State::Waiting => First::Waits,
        State::Given => First::Given(row),
        State::Read => First::Went(row),
        State::MayHaveArrived => {
            First::Not("Vendetta could not tell whether the agent got this message.".into())
        }
        State::Cancelled => First::Not("It was cancelled".into()),
        State::Refused => {
            let why = message
                .reason()
                .unwrap_or(InputBlockReason::NativeInspection);
            First::Not(why.message().into())
        }
    }
}

/// Waits, for `wait` at most, until the first message saved under `chat` went to the agent `started`,
/// its process: what became of it. One whose agent ended first never goes.
pub(in crate::control::methods) fn first_went(
    chat: &str,
    started: &str,
    wait: Duration,
) -> Handoff {
    let end = Instant::now() + wait;
    // To a sandbox it is noted as given before each try, which that may yet refuse.
    let there = vendetta_protocol::sandbox_identity(started).is_some();
    loop {
        match first(chat) {
            First::Given(_) if there => {}
            First::Given(_) | First::Went(_) => return Handoff::Sent,
            First::Not(why) => return Handoff::NotSent(why),
            First::Unknown => return Handoff::NotSent("It was deleted before it went".into()),
            First::Waits => {}
        }
        let gone = match there {
            true => sandboxes::is_gone(started),
            false => process_gone(started).is_ok_and(|(gone, _)| gone),
        };
        if gone {
            drop_first(chat);
            return Handoff::NotSent(
                "The agent exited before it took input; the first message was not sent".into(),
            );
        }
        if Instant::now() >= end || crate::control::server::stopping() {
            return Handoff::Held;
        }
        std::thread::sleep(vendetta_protocol::scaled(Duration::from_millis(200)));
    }
}

/// Whether the new manager `conversation` has its brief from here, or gets it: its row says so also
/// when the worker ended before that was noted with its team.
pub(in crate::control::methods) fn brief_saved(conversation: &str) -> bool {
    saved_brief(conversation).is_some()
}

fn saved_brief(conversation: &str) -> Option<Message> {
    let inner = vendetta_protocol::sandbox_identity(conversation).map_or(conversation, |at| at.1);
    let (_, chat) = vendetta_protocol::conversation_identity(inner)?;
    let brief = vendetta_protocol::prompt_lines::Own::ManagerBrief.origin();
    inbox::find(chat).ok().flatten().filter(|message| {
        let ended = [inbox::State::Refused, inbox::State::Cancelled].contains(&message.state);
        message.kept.origin == brief && !ended
    })
}

/// Has the brief of the new manager `conversation` say its team as it is now, by what `brief` makes
/// of its request; whether it still waited, so that it does.
pub(in crate::control::methods) fn brief_again(
    conversation: &str,
    brief: impl FnOnce(Option<&str>) -> String,
) -> bool {
    let Some(saved) =
        saved_brief(conversation).filter(|saved| saved.state == inbox::State::Waiting)
    else {
        return false;
    };
    let text = brief(vendetta_agents::agents::teams::request_in(&saved.text));
    let text = vendetta_protocol::prompt_lines::written(&saved.kept.origin, &text);
    matches!(inbox::edit(&saved.request, &text), Ok(Some(_)))
}

/// The first message saved under `chat` does not go: nothing runs for it. Whether that is noted.
fn drop_first(chat: &str) -> bool {
    let Ok(Some(message)) = inbox::find(chat) else {
        return false;
    };
    let why = inbox::code(InputBlockReason::NotStarted);
    if message.state != inbox::State::Waiting
        || !(message.settle(inbox::State::Refused, Some(&why))).unwrap_or(false)
    {
        return false;
    }
    if let (Ok(Some(now)), Some(prompts)) = (
        inbox::find(chat),
        vendetta_agents::agents::prompts::installed(),
    ) {
        let at_ms = chrono::Utc::now().timestamp_millis();
        prompts.lock().unwrap().keep(&now, at_ms);
    }
    true
}

/// Whether `text` is a command a Mod refuses whatever its agent does: kept, it would hold up all
/// behind it.
fn never_taken(text: &str) -> bool {
    matches!(text.split_whitespace().next(), Some("/new" | "/clear"))
}

/// Whether no later try can go another way.
pub(super) fn for_good(reason: InputBlockReason) -> bool {
    use InputBlockReason::*;
    matches!(
        reason,
        Stopped
            | TerminalOnly
            | StatusOnly
            | AmbiguousPane
            | OwnTerminal
            | NotForeground
            | NoTerminal
            | FilesGone
    )
}

/// `deliver_first` of a message saved for a sandbox's agent: how it stands, once that says more than
/// that it waits, or after `wait`. None for any other.
pub(in crate::control::methods) fn first_for_sandbox(
    args: &vendetta_protocol::rpc::launch::DeliverFirst,
) -> Option<vendetta_protocol::rpc::launch::Delivered> {
    use vendetta_protocol::rpc::launch::{Delivered, FirstOutcome};
    let chat = args.request.as_deref()?;
    let end = Instant::now() + Duration::from_millis(args.wait_ms.clamp(1, 15_000));
    let pause = || std::thread::sleep(vendetta_protocol::scaled(Duration::from_millis(200)));
    let message = loop {
        if inbox::never_opens() {
            return None;
        }
        match inbox::find(chat) {
            Ok(message) => break message.filter(Message::in_sandbox)?,
            Err(_) if Instant::now() < end => pause(),
            // It may be saved here: nothing goes past the log until that can be read.
            Err(_) => {
                return Some(Delivered {
                    outcome: FirstOutcome::Waiting,
                    reason: Some("Vendetta's saved messages can't be read yet".into()),
                    conversation_key: None,
                    row: None,
                });
            }
        }
    };
    let told = |outcome, reason: Option<&str>, row| Delivered {
        outcome,
        reason: reason.map(str::to_owned),
        conversation_key: Some(message.session.clone()),
        row,
    };
    soon(&message.session);
    loop {
        match first(chat) {
            First::Unknown => {
                let gone = "It was deleted before it went";
                return Some(told(FirstOutcome::Refused, Some(gone), None));
            }
            First::Not(why) => return Some(told(FirstOutcome::Refused, Some(&why), None)),
            First::Went(row) => return Some(told(FirstOutcome::Sent, None, Some(row))),
            First::Given(row) if Instant::now() >= end => {
                return Some(told(FirstOutcome::Sent, None, Some(row)));
            }
            First::Waits if sandboxes::is_gone(&args.agent) => {
                let gone = "The agent exited before it took input";
                return Some(told(FirstOutcome::Gone, Some(gone), None));
            }
            First::Waits if Instant::now() >= end => {
                let starts = "The agent has not started yet";
                return Some(told(FirstOutcome::Waiting, Some(starts), None));
            }
            First::Waits | First::Given(_) => {}
        }
        pause();
    }
}

/// A try at `message`, whose agent is in a sandbox: what came of it, and whether it was only asked
/// how one given before stands.
fn give_to_sandbox(message: &Message, again: bool) -> (Result<Sent>, Went, bool) {
    let no = |reason: InputBlockReason| (Err(reason.into()), Went::No, again);
    let line = match sandboxes::runs(&message.session) {
        sandboxes::Runs::Ended => return no(InputBlockReason::Ended),
        _ => sandboxes::reach(&message.session),
    };
    let Some(line) = line else {
        return no(InputBlockReason::Unavailable);
    };
    // Another that runs it since never had it: what became of it is read from the transcript.
    if again && !message.went_to(line.process.pid, &line.process.start) {
        return no(InputBlockReason::Unavailable);
    }
    let (provider, session) = (&message.harness, &message.session);
    let Some(agent) =
        vendetta_agents::agents::prompts::session_agent(provider, line.process.pid, session)
    else {
        return no(InputBlockReason::Unavailable);
    };
    // One that knows no ids is not asked again: it would run it twice.
    if again && !line.process.takes_given {
        let asked = ASKED.lock().unwrap();
        let lost = matches!(
            asked.get(&message.request),
            Some(Asked {
                now: Now::Unsure(_),
                ..
            })
        );
        return match lost {
            true => (Err(anyhow::anyhow!("Nobody can say")), Went::Yes, true),
            false => (Ok(Sent::submitted("")), Went::Yes, true),
        };
    }
    let mut sending = Sending::kept(message.clone(), again);
    let id = match sending.give(&agent, &line.process.start, &message.text) {
        Ok(id) => id,
        Err(error) => return (Err(error), sending.went(), again),
    };
    let mut arguments = json!({
        "text": message.text,
        "origin": message.kept.origin,
        "require_idle": message.is_queued() || message.is_groups(),
    });
    if line.process.takes_given {
        arguments["given"] = json!(id);
        arguments["owner_waits"] = json!(owner_waits_behind(message));
    }
    let answer = line
        .send(arguments)
        .and_then(|sent| Ok(serde_json::from_value::<Sent>(sent)?));
    match answer {
        Ok(sent) if sent.rejected => {
            // Of one it may have from before, only its Mod's own word says that it does not.
            if again && !sent.asked {
                return (Ok(sent), Went::No, true);
            }
            sending.refused();
            (Ok(sent), Went::Refused, false)
        }
        answer => (answer, Went::Yes, again),
    }
}

/// Gives `message` to the agent `id` through the same checks and ways as any message, `again` under
/// the id it was last given under, and notes what came of it.
fn give(control: &mut Control, id: &str, message: &Message, again: bool) -> Sent {
    if !again && !attached::are_kept(&message.kept.files) {
        let gone = InputBlockReason::FilesGone;
        let _ = message.settle(inbox::State::Refused, Some(&inbox::code(gone)));
        if let Ok(Some(now)) = inbox::find(&message.request) {
            show(control, &now);
        }
        return refused(id, gone);
    }
    let (sent, went, again) = match message.in_sandbox() {
        true => give_to_sandbox(message, again),
        false => give_here(control, id, message, again),
    };
    let now = match inbox::find(&message.request) {
        Ok(Some(now)) => now,
        // Its row has it as given: asked for again once it can be read.
        _ => message.clone(),
    };
    // Given back at once, it is in the queue again.
    let now = match &message.kept.after_turn {
        Some(queued) if went == Went::Refused => {
            let _ = now.is_queued_again(queued);
            inbox::find(&message.request).ok().flatten().unwrap_or(now)
        }
        _ => now,
    };
    let sent = sent.map(|sent| Sent {
        id: id.to_owned(),
        ..sent
    });
    let noted = came_of(control, &now, sent, (went, again));
    if let Ok(Some(now)) = inbox::find(&message.request) {
        attached::follow(now.state, &now.kept.files);
        show(control, &now);
        return noted.unwrap_or_else(|| stands(control, id, &now));
    }
    noted.unwrap_or_else(|| stands(control, id, &now))
}

/// A try at `message`, whose agent `id` runs here.
fn give_here(
    control: &mut Control,
    id: &str,
    message: &Message,
    again: bool,
) -> (Result<Sent>, Went, bool) {
    let mut sending = Sending::kept(message.clone(), again);
    let sent = as_its_sender(control, message, |control| {
        let require_idle = message.is_queued() || message.is_groups();
        let arguments = json!({"id": id, "text": message.text, "require_idle": require_idle});
        deliver(control, "send_message", arguments, &mut sending)
    });
    let went = sending.went();
    drop(sending);
    if went == Went::Yes {
        control.note_briefed(id, &message.kept.origin, &message.text);
    }
    // A panel in the terminal, its own or one another's message may not close, would hold the
    // owner's next message until someone closed it there.
    let holds = if again {
        message.kept.command && unread(control, message)
    } else {
        !message.kept.owners && why_not(&sent) == Some(InputBlockReason::TerminalPrompt)
    };
    if holds && owner_waits_behind(message) {
        close_shown(control, id);
    }
    (sent, went, again)
}

/// Has `send` give `message` as the one who sent it, in the words its agent gets.
pub(super) fn as_its_sender(
    control: &mut Control,
    message: &Message,
    send: impl FnOnce(&mut Control) -> Result<Value>,
) -> Result<Sent> {
    let before = (
        control.sending_as.replace(message.kept.origin.clone()),
        std::mem::replace(&mut control.as_written, true),
        control.saved_owners.replace(message.kept.owners),
        std::mem::replace(&mut control.saved_schedule, message.kept.schedule.clone()),
        std::mem::replace(&mut control.naming, message.kept.naming.clone()),
    );
    let sent = send(control).and_then(|sent| Ok(serde_json::from_value::<Sent>(sent)?));
    (
        control.sending_as,
        control.as_written,
        control.saved_owners,
        control.saved_schedule,
        control.naming,
    ) = before;
    sent
}

/// Why a try did not go, where it says.
pub(super) fn why_not(sent: &Result<Sent>) -> Option<InputBlockReason> {
    match sent {
        Ok(sent) => match &sent.reason {
            Some(SendRefusal::Blocked(reason)) => Some(*reason),
            _ => None,
        },
        Err(error) => error.downcast_ref().copied(),
    }
}

/// Whether another message of the owner's waits for the conversation of `message`.
fn owner_waits_behind(message: &Message) -> bool {
    inbox::unsettled().is_ok_and(|messages| {
        messages.iter().any(|other| {
            other.request != message.request
                && other.state == inbox::State::Waiting
                && other.kept.owners
                && !other.is_queued()
                && other.conversation_key() == message.conversation_key()
        })
    })
}

/// Notes what came of a try in the row of `message`; the receipt, when it says more than how the
/// message stands.
fn came_of(
    control: &Control,
    message: &Message,
    sent: Result<Sent>,
    (went, again): (Went, bool),
) -> Option<Sent> {
    use inbox::State;
    let request = &message.request;
    let settled = |done: Result<bool, Error>| {
        if let Err(error) = done {
            eprintln!("Message log: what came of a message could not be noted: {error}");
        }
    };
    let has = if message.kept.command {
        Now::Runs
    } else {
        Now::Has
    };
    let reason = why_not(&sent);
    let error = match sent {
        Ok(sent) if sent.submitted => {
            asked(request, has);
            if sent.completed == Some(true) {
                settled(message.ran().map(|()| true));
            }
            show(control, message);
            let read = sent.completed == Some(true) || sent.delivery == Some(Delivery::Read);
            if read && let Some(prompts) = &control.prompts {
                let now = chrono::Utc::now().timestamp_millis();
                prompts.lock().unwrap().was_read(request, now);
            }
            return Some(Sent {
                prompt: Some(request.clone()),
                delivery: Some(if read {
                    Delivery::Read
                } else {
                    Delivery::Waiting
                }),
                ..sent
            });
        }
        Ok(sent) => Ok(sent),
        Err(error) => Err(error),
    };
    let told = reason.unwrap_or(InputBlockReason::NativeInspection);
    let surely_not = match went {
        Went::Yes => false,
        Went::No => message.state == State::Waiting,
        // Of one it may have from before, only its Mod's own word says that it does not.
        Went::Refused => {
            !again
                || matches!(
                    reason,
                    Some(InputBlockReason::Stopped | InputBlockReason::TerminalPrompt)
                )
        }
    };
    if !surely_not {
        // Its own dialog waits: what became of it is told once that is closed.
        if went == Went::Yes && reason == Some(InputBlockReason::TerminalPrompt) {
            asked(request, has);
        } else if went == Went::Yes {
            unsure(message);
        } else {
            asked(request, Now::Waits(reason));
        }
        return None;
    }
    if let Ok(sent) = error
        && reason.is_none_or(for_good)
    {
        if message.is_queued() {
            settled(message.wait(told));
            settled(message.pause_queue(true).map(|()| true));
            return Some(sent);
        }
        let why = reason.map(inbox::code);
        settled(message.settle(State::Refused, why.as_deref().or(Some("refused"))));
        return Some(sent);
    }
    asked(request, Now::Waits(Some(told)));
    settled(message.wait(told));
    None
}

/// One more try no answer came to: past the last, it is told as one that may have arrived, and
/// never sent again. Its row says so when an older worker saw it read.
fn unsure(message: &Message) {
    if message.was_read().unwrap_or(false) {
        return;
    }
    let (tries, since) = {
        let asked = ASKED.lock().unwrap();
        match asked.get(&message.request) {
            Some(Asked {
                now: Now::Unsure(tries),
                since,
                ..
            }) => (tries + 1, *since),
            _ => (1, Instant::now()),
        }
    };
    let limit = vendetta_protocol::deadline("INBOX_UNSURE", UNSURE);
    if tries >= UNSURE_TRIES && since.elapsed() >= limit {
        let _ = message.settle(inbox::State::MayHaveArrived, None);
    }
    asked(&message.request, Now::Unsure(tries));
}

/// Gives what waits to its agents for as long as the worker runs.
pub(crate) fn start(
    tmux_socket: PathBuf,
    scans: Option<vendetta_agents::agents::handle::SharedScan>,
) -> std::io::Result<()> {
    vendetta_instance::Builder::new()
        .name("inbox".into())
        .spawn(move || {
            let heartbeat =
                vendetta_protocol_rt::Heartbeat::new("Waiting messages", Duration::from_secs(120));
            let mut shown = false;
            let mut dated: Option<Instant> = None;
            loop {
                heartbeat.beat();
                if dated.is_none_or(|at| at.elapsed() >= FILES)
                    && let Ok(messages) = inbox::unsettled()
                {
                    for message in messages {
                        attached::follow(message.state, &message.kept.files);
                    }
                    dated = Some(Instant::now());
                }
                let rests = pass(&tmux_socket, scans.as_ref(), &mut shown);
                inbox::rest(rests.max(Duration::from_millis(20)));
            }
        })?;
    Ok(())
}

/// Starts to give each conversation the first of its messages that waits, when it is time; until
/// when there is nothing to do.
pub(super) fn pass(
    tmux_socket: &Path,
    scans: Option<&vendetta_agents::agents::handle::SharedScan>,
    shown: &mut bool,
) -> Duration {
    let Ok(messages) = inbox::unsettled() else {
        return AGAIN;
    };
    let prompts = vendetta_agents::agents::prompts::installed();
    if !std::mem::replace(shown, true)
        && let Some(prompts) = &prompts
    {
        let mut prompts = prompts.lock().unwrap();
        for message in messages.iter().filter(|message| !message.is_queued()) {
            // One taken since is shown already.
            if prompts.still_waits(&message.request).is_none() {
                prompts.keep(message, message.at_ms);
            }
        }
    }
    let unread = |message: &Message| {
        let prompts = prompts.as_ref();
        prompts
            .and_then(|prompts| prompts.lock().unwrap().still_waits(&message.request))
            .unwrap_or(true)
    };
    ASKED
        .lock()
        .unwrap()
        .retain(|request, _| messages.iter().any(|message| message.request == *request));
    hearing::forget(&messages);
    let mut rests = LOOKS;
    let mut seen = HashSet::new();
    // Those whose queue stands still, with nothing else before it: what comes behind that goes on.
    let mut paused = HashSet::new();
    let (groups, messages): (Vec<_>, Vec<_>) = messages.into_iter().partition(Message::is_groups);
    let (mut queued, messages): (Vec<_>, Vec<_>) =
        messages.into_iter().partition(Message::is_queued);
    // Behind all else, in its own order; what is being handed on before the rest.
    queued.sort_by_key(|message| {
        let place = message.kept.after_turn.as_ref().map(|queued| queued.place);
        (message.state != inbox::State::Given, place)
    });
    for message in messages.into_iter().chain(queued).chain(groups) {
        let conversation = message.conversation_key();
        if message.is_groups() {
            let waits = message.state == inbox::State::Waiting;
            // One whose member went on to another conversation goes to neither, and one being handed
            // on is over soon.
            if waits && !message.is_its_members() || !waits && message.kept.to.is_none() {
                continue;
            }
            if paused.remove(&conversation) {
                seen.remove(&conversation);
            }
        }
        if seen.contains(&conversation) || message.state == inbox::State::Given && !unread(&message)
        {
            continue;
        }
        if message.state == inbox::State::Given && !message.is_queued() && is_typed_once(&message) {
            continue;
        }
        if let Some(queued) = &message.kept.after_turn
            && (queued.paused || message.state == inbox::State::Given)
        {
            if message.state != inbox::State::Given {
                paused.insert(conversation.clone());
            }
            seen.insert(conversation);
            continue;
        }
        if let Some(left) = hearing::holds(&message) {
            if !left.is_zero() {
                seen.insert(conversation);
                rests = rests.min(left);
            } else if message.reason() != Some(InputBlockReason::NotTranscribed)
                && message.wait(InputBlockReason::NotTranscribed).is_ok()
                && let (Ok(Some(now)), Some(prompts)) = (inbox::find(&message.request), &prompts)
            {
                let at_ms = chrono::Utc::now().timestamp_millis();
                prompts.lock().unwrap().keep(&now, at_ms);
            }
            continue;
        }
        let gone = message.state == inbox::State::Given && !message.its_process_runs();
        // Only a sandbox that runs sends the transcript that tells: the next may start it.
        if gone && message.in_sandbox() {
            continue;
        }
        seen.insert(conversation.clone());
        // What became of it with its process is read from its transcript.
        if gone {
            continue;
        }
        // One given before is only asked for.
        if message.state == inbox::State::Waiting
            && let Some(left) = homes::holds(&conversation, message.at_ms)
        {
            rests = rests.min(left);
            continue;
        }
        let due = ASKED
            .lock()
            .unwrap()
            .get(&message.request)
            // Its harness gave it back.
            .filter(|asked| {
                message.state != inbox::State::Waiting || !matches!(asked.now, Now::Has | Now::Runs)
            })
            .map_or(Duration::ZERO, Asked::rests);
        if !due.is_zero() {
            rests = rests.min(due);
            continue;
        }
        let Some(claim) = Claim::take(&conversation) else {
            continue;
        };
        let (socket, scans) = (tmux_socket.to_owned(), scans.cloned());
        let spawned = vendetta_instance::Builder::new()
            .name("inbox-give".into())
            .spawn(move || later(&socket, scans, &claim, &message.request));
        if let Err(error) = spawned {
            eprintln!("Waiting messages: {error}");
            rests = rests.min(AGAIN);
        }
    }
    rests
}

/// Gives the message under `request` now, some time after it was taken.
fn later(
    tmux_socket: &Path,
    scans: Option<vendetta_agents::agents::handle::SharedScan>,
    claim: &Claim,
    request: &str,
) {
    let Ok(Some(message)) = inbox::find(request) else {
        return;
    };
    let again = match message.state {
        inbox::State::Waiting => false,
        inbox::State::Given => true,
        _ => return,
    };
    if !again && !message.is_its_members() {
        return;
    }
    // Whatever follows, it is not tried again at once.
    let before = ASKED.lock().unwrap().get(request).map(|asked| asked.now);
    asked(request, before.unwrap_or(Now::Waits(None)));
    let Ok(terminals) = vendetta_agents::terminals::terminal::open(Some(tmux_socket.to_owned()))
    else {
        return;
    };
    let mut control = Control::opened(
        terminals,
        vendetta_agents::agents::handle::Open {
            // An agent in a sandbox is this worker's too, never another computer's or a person's.
            local_only: !message.in_sandbox(),
            without_peers: true,
            scans,
            ..Default::default()
        },
    );
    // One being stopped takes nothing more: what waits is for the next one.
    let live =
        running(&mut control, &claim.0).map(|live| live.filter(|live| !is_stopping(&live.process)));
    let (id, process) = match live {
        Ok(Some(live)) => (live.id, live.process),
        Ok(None) => {
            asked(request, Now::Ended);
            if message.is_queued() {
                return;
            }
            let ends = !again && nothing_starts(&message);
            let done = match ends {
                true => drop_first(request),
                false => {
                    let why = match stays_stopped(&claim.0) {
                        true => InputBlockReason::SandboxStopped,
                        false => InputBlockReason::Ended,
                    };
                    again || message.wait(why).is_ok()
                }
            };
            if !again
                && done
                && let Ok(Some(now)) = inbox::find(request)
            {
                show(&control, &now);
            }
            if !again && !ends {
                start_again(&mut control, &claim.0);
            }
            // The worker may have ended between saving it and waking its manager.
            if !again
                && is_team_update(&message.kept)
                && let Ok(Some(stopped)) = bindings::stopped_while_idle(&claim.0)
                && stopped.idle_stopped
                && let Err(error) = bindings::wake(&claim.0)
            {
                eprintln!("Waiting messages: a manager was not woken: {error:#}");
            }
            return;
        }
        // Whether it runs is not known.
        Err(_) => return,
    };
    if message.is_queued() || message.is_groups() && !again {
        if !queue::is_its_turn(&mut control, &claim.0, &id) {
            return asked(request, Now::Queued);
        }
        queue::goes(&claim.0, request);
        if !queue::is_given(&message) {
            return queue::hand_on(&mut control, &id, &message);
        }
    }
    let update = !again && is_team_update(&message.kept);
    let message = match update {
        true => match as_it_stands(&control, message) {
            Some(message) => message,
            None => return,
        },
        false => message,
    };
    let idle = update && !runs_a_turn(&mut control, &id);
    let quiet = idle && Control::begin_update(&claim.0, &process);
    let sent = give(&mut control, &id, &message, again);
    let went = inbox::find(request)
        .is_ok_and(|now| now.is_some_and(|now| now.state != inbox::State::Waiting));
    if quiet && !went {
        vendetta_agents::agents::relay::end_update_quiet(&claim.0);
    } else if idle && !quiet && went {
        vendetta_agents::agents::relay::end_quiet(&claim.0);
    }
    // Its sender heard that it waits: what only the receipt says is told in the chat.
    if let Some(output) = &sent.output {
        worker_note(&claim.0, output);
    }
    tell_refused(&claim.0, &sent);
}

/// Tells in the chat why a message that waited did not go, for good.
pub(super) fn tell_refused(conversation: &str, sent: &Sent) {
    if sent.rejected {
        let why = match (&sent.message, &sent.reason) {
            (Some(message), _) => message.clone(),
            (None, Some(SendRefusal::Blocked(reason))) => reason.message().to_owned(),
            (None, Some(SendRefusal::Other(why))) => why.clone(),
            (None, None) => "refused".into(),
        };
        worker_note(
            conversation,
            &format!("A message that waited was not sent: {why}"),
        );
    }
}

/// Whether the agent `id` is in a turn, by the listing.
fn runs_a_turn(control: &mut Control, id: &str) -> bool {
    let listing = control.call("list_agents", json!({})).unwrap_or_default();
    let mut agents = listing["agents"].as_array().into_iter().flatten();
    agents.any(|agent| agent["id"] == id && agent["state"] == "running")
}

/// The agent that runs a conversation now, here or in a sandbox.
struct Live {
    id: String,
    pid: u32,
    /// Its process, by its key.
    process: String,
}

/// The agent that runs `conversation`; an error where that is not known.
fn running(control: &mut Control, conversation: &str) -> Result<Option<Live>> {
    let Some((sandbox, _)) = vendetta_protocol::sandbox_identity(conversation) else {
        let Some((id, pid)) = control.live_agent(conversation)? else {
            return Ok(None);
        };
        let process = control.identity_keys(&id).map(|(_, process)| process);
        return Ok(Some(Live {
            id,
            pid,
            process: process.unwrap_or_default(),
        }));
    };
    match sandboxes::runs(conversation) {
        sandboxes::Runs::Yes(agent) => Ok(Some(Live {
            process: vendetta_protocol::sandbox_key(sandbox, &agent.key).unwrap_or_default(),
            pid: agent.pid,
            id: control.sandbox_handle(vendetta_people::people::sandboxes::route::Target {
                sandbox: sandbox.to_owned(),
                key: agent.key,
                history: false,
            }),
        })),
        sandboxes::Runs::Ended => Ok(None),
        sandboxes::Runs::Unknown => anyhow::bail!("Whether its agent runs is not known"),
    }
}

/// How long an agent begun for its first message has to be found, and how long that waits for a
/// chat to start it: its owner may press Retry. `VENDETTA_TEST_INBOX_STARTED_MS` in a test.
const STARTED: Duration = Duration::from_secs(60);
const STARTS: Duration = Duration::from_secs(24 * 60 * 60);

vendetta_instance::instance_local! {
    /// The conversations being launched at this moment.
    static LAUNCHING: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
}

/// A launch under way of the conversation `chat`, whose first message is saved. When it failed, the
/// message ends unless a chat may start it again.
pub(in crate::control::methods) struct Launching {
    chat: String,
    ends: bool,
}

impl Launching {
    pub(in crate::control::methods) fn of(chat: &str, ends: bool) -> Self {
        LAUNCHING.lock().unwrap().insert(chat.to_owned());
        Self {
            chat: chat.to_owned(),
            ends,
        }
    }

    /// Its agent runs.
    pub(in crate::control::methods) fn began(&mut self) {
        self.ends = false;
    }
}

impl Drop for Launching {
    fn drop(&mut self) {
        // From here on its agent has to be found.
        ASKED.lock().unwrap().remove(&self.chat);
        LAUNCHING.lock().unwrap().remove(&self.chat);
        if self.ends {
            drop_first(&self.chat);
        }
    }
}

/// Whether nothing is left that starts the agent of `message`, the first of its conversation, which
/// this worker looked for and did not find: who made the chat may be gone.
fn nothing_starts(message: &Message) -> bool {
    let Some(by) = message.kept.starts_by else {
        return false;
    };
    let limit = vendetta_protocol::timer("INBOX_STARTED", STARTED);
    let asked = ASKED.lock().unwrap();
    let sought = asked.get(&message.request).map(|asked| asked.since);
    by <= chrono::Utc::now().timestamp_millis()
        && !LAUNCHING.lock().unwrap().contains(&message.request)
        && sought.is_some_and(|since| since.elapsed() >= limit)
}

/// How often an agent is started for one message. Each has [`STARTED`] to be found.
const TRIES: u8 = 3;
/// How long after a start that ended by itself the next one comes, times how many there were.
const PAUSE: Duration = Duration::from_secs(3);
/// How long a Stop holds back what comes after it: a process that outlives that runs on.
const STOPPING: Duration = Duration::from_secs(15 * 60);

vendetta_instance::instance_local! {
    /// The processes in sandboxes a Stop was sent to, and when.
    static STOPS: Mutex<HashMap<String, Instant>> = Mutex::new(HashMap::new());
}

/// A Stop of the agent of `chat`, in a sandbox, begins, which that may refuse: the messages that wait
/// for it, which are not given meanwhile.
pub(in crate::control::methods) fn stop_begins(chat: &sandboxes::Chat) -> Vec<String> {
    let mut stops = STOPS.lock().unwrap();
    stops.retain(|_, since| since.elapsed() < STOPPING);
    stops.insert(chat.process.clone(), Instant::now());
    drop(stops);
    let waiting = waiting_for(&chat.conversation).into_iter();
    waiting.map(|message| message.request).collect()
}

/// That Stop is over: it takes back what had `waited` as it began, when the agent `ends`. Else all
/// goes on.
pub(in crate::control::methods) fn stop_over(
    control: &Control,
    chat: &sandboxes::Chat,
    waited: &[String],
    ends: bool,
) {
    if !ends {
        STOPS.lock().unwrap().remove(&chat.process);
        return soon(&chat.conversation);
    }
    for message in waiting_for(&chat.conversation) {
        if waited.contains(&message.request) {
            take_back(control, &message);
        }
    }
}

/// Whether a Stop of `process` is under way.
pub(super) fn is_stopping(process: &str) -> bool {
    if (STOPS.lock().unwrap().get(process)).is_some_and(|since| since.elapsed() < STOPPING) {
        return true;
    }
    let since = vendetta_agents::agents::stopping::since(process);
    since.is_some_and(|since| {
        vendetta_protocol::now_ms_i64().saturating_sub(since) < STOPPING.as_millis() as i64
    })
}

enum Next {
    Waits,
    Starts(Starts),
    GivesUp,
}

/// What to do now for a message of `sent_ms` that starts its agent, whose conversation history has
/// as `entry`. Not once someone closed a run that began since, nor while a deletion waits that was
/// asked for after it, nor beside a start that may be on its way.
fn next(starts: &Starts, sent_ms: i64, entry: Option<&Value>, now: i64) -> Next {
    let ran = entry.and_then(|entry| entry["process_key"].as_str());
    let ran = ran.unwrap_or(&starts.after);
    let runs = entry.is_some_and(|entry| entry["exited"] != true);
    let closed = entry.is_some_and(|entry| entry["closed"] == true) && ran != starts.after;
    let deletion = entry.map(|entry| &entry["deletion"]);
    let deleted = deletion.is_some_and(|deletion| {
        deletion["state"] != "refused"
            && (deletion["asked_ms"].as_i64()).is_some_and(|asked| sent_ms <= asked)
    });
    let limit = vendetta_protocol::timer("INBOX_STARTED", STARTED).as_millis() as i64;
    let coming = starts.times > 0
        && ran == starts.after
        && (0..limit).contains(&now.saturating_sub(starts.at_ms));
    if runs || closed || deleted || coming {
        return Next::Waits;
    }
    if starts.times >= TRIES {
        return Next::GivesUp;
    }
    Next::Starts(Starts {
        after: ran.to_owned(),
        times: starts.times + 1,
        at_ms: now,
    })
}

/// What waits for `conversation` and starts its agent. A group's turn does only by itself, for its
/// member.
fn starting(conversation: &str) -> Vec<Message> {
    let mut messages = inbox::unsettled().unwrap_or_default();
    messages.retain(|message| {
        message.state == inbox::State::Waiting
            && message.kept.starts.is_some()
            && message.conversation_key() == conversation
    });
    if messages.iter().any(|message| !message.is_groups()) {
        messages.retain(|message| !message.is_groups());
    } else {
        messages.retain(Message::is_its_members);
    }
    messages
}

/// Whether the owner stopped the sandbox of `conversation` and sent it nothing since that would
/// start it.
fn stays_stopped(conversation: &str) -> bool {
    let last = starting(conversation).last().map(|message| message.at_ms);
    sandboxes::stopped_since(conversation, last.unwrap_or(i64::MIN))
}

/// Starts the agent of `conversation`, which does not run, for the last message sent to it after it
/// ended, unless the owner stopped its sandbox after that. After [`TRIES`] the messages that would
/// start it are refused.
fn start_again(control: &mut Control, conversation: &str) {
    let messages = starting(conversation);
    let Some((last, starts)) = messages
        .last()
        .and_then(|message| Some((message, message.kept.starts.as_ref()?)))
    else {
        return;
    };
    // Not over other computers: the agent is this worker's own, or its sandbox's.
    let Ok(listed) = control.call_inner("list_history", json!({"conversation_key": conversation}))
    else {
        return;
    };
    let entries = listed["entries"].as_array().into_iter().flatten();
    let entry = { entries }.find(|entry| entry["conversation_key"] == conversation);
    if stays_stopped(conversation) {
        return;
    }
    let started = match next(starts, last.at_ms, entry, vendetta_protocol::now_ms_i64()) {
        Next::Waits => return,
        Next::Starts(started) => started,
        Next::GivesUp => {
            let why = inbox::code(InputBlockReason::NotStarted);
            for message in &messages {
                if (message.settle(inbox::State::Refused, Some(&why))).is_ok_and(|noted| noted)
                    && let Ok(Some(now)) = inbox::find(&message.request)
                {
                    show(control, &now);
                }
            }
            return;
        }
    };
    let last_try = started.times >= TRIES;
    // On the disk before anything starts.
    if !last.starts(started).is_ok_and(|noted| noted) {
        return;
    }
    let resumed = match entry {
        Some(entry) => {
            // As whoever sent the message, who might resume it: that was asked as it was taken.
            let before = control.saved_owners.replace(true);
            let resumed = control.call_inner("resume_agent", json!({"id": entry["id"]}));
            control.saved_owners = before;
            resumed
        }
        None => Err(anyhow::anyhow!("Its conversation is no longer saved")),
    };
    match resumed {
        Ok(receipt) => {
            let began = receipt["process_key"].as_str().unwrap_or_default();
            started_for(control, conversation, last, began);
        }
        Err(error) if last_try => worker_note(
            conversation,
            &format!("The agent could not be started for a message: {error:#}"),
        ),
        Err(_) => {}
    }
}

/// Whether the chat of `message` was deleted, and nothing waits that would start it again.
fn was_deleted(conversation: &str, message: &Message) -> bool {
    let another = |other: &Message| other.conversation_key() == conversation;
    message.chat_deleted().unwrap_or(false)
        && inbox::unsettled().is_ok_and(|messages| !messages.iter().any(another))
}

/// Deletes a chat again that was deleted while the process `started` came up for it, which ended since:
/// its record would have the chat listed. One that another process ran since stays, as does one its
/// owner keeps by now.
fn delete_again(
    control: &mut Control,
    conversation: &str,
    started: &vendetta_agents::agents::master_start::Receipt,
) {
    let runs = vendetta_agents::agents::history::recorded(conversation);
    let its = |run: &vendetta_agents::agents::history::Entry| {
        run.pid == started.pane_pid && run.process_start == started.pane_start
    };
    if runs.is_empty() || !runs.iter().all(its) {
        return;
    }
    let deleted = control.stop_and_delete(conversation, &[], true, true);
    if let Err(error) = deleted {
        eprintln!("Waiting messages: a deleted chat was started and is listed: {error:#}");
    }
}

/// Follows the start just made for `message` until its agent is listed. A start that surely ended is
/// over at once. Whose chat was deleted while nothing could be stopped yet is ended and deleted
/// again, when it is the very process this started: in a sandbox the one its receipt names as
/// `began`. Here, not in a sandbox, also where that ended by itself.
fn started_for(control: &mut Control, conversation: &str, message: &Message, began: &str) {
    let limit = vendetta_protocol::timer("INBOX_STARTED", STARTED);
    let since = Instant::now();
    let pause = vendetta_protocol::scaled(Duration::from_millis(300));
    let mut listed = false;
    while since.elapsed() < limit && !crate::control::server::stopping() {
        let last = last_start(&message.harness, &message.session);
        let live = match running(control, conversation) {
            Ok(Some(live)) => live,
            Ok(None) if listed || last.as_ref().is_some_and(|last| last.exited()) => {
                // A scan that saw it, or the log a deletion, may still be about to note it.
                std::thread::sleep(pause);
                if let Some(last) = last.filter(|_| was_deleted(conversation, message)) {
                    delete_again(control, conversation, &last);
                }
                if !listed
                    && let Ok(Some(now)) = inbox::find(&message.request)
                    && let Some(starts) = now.kept.starts.clone()
                {
                    let _ = now.starts(over(starts, vendetta_protocol::now_ms_i64()));
                }
                return;
            }
            _ => {
                std::thread::sleep(pause);
                continue;
            }
        };
        listed = true;
        if !was_deleted(conversation, message) {
            return soon(conversation);
        }
        // One started by hand stays.
        let own = match message.in_sandbox() {
            true => live.process == began,
            false => last.is_some_and(|last| last.is_process(live.pid)),
        };
        if !own {
            return;
        }
        // Once it takes input: refused before.
        if message.in_sandbox() {
            let delete = json!({"agent": conversation});
            match control.call_inner("delete_agent", delete) {
                Ok(deleted) if deleted["deleted"] == true => return,
                _ => std::thread::sleep(pause),
            }
            continue;
        }
        let closed = control.close_agent(&live.id, true, Some(conversation));
        if !closed.is_ok_and(|closed| closed.terminated) {
            std::thread::sleep(pause);
            continue;
        }
        if let Err(error) = control.stop_and_delete(conversation, &[], true, false) {
            eprintln!("Waiting messages: a deleted chat was started and is listed: {error:#}");
        }
        return;
    }
}

/// `starts`, whose last start ended by itself at `now`: the next comes after a pause, the longer the
/// more there were.
fn over(starts: Starts, now: i64) -> Starts {
    let limit = vendetta_protocol::timer("INBOX_STARTED", STARTED).as_millis() as i64;
    let pause = PAUSE.as_millis() as i64 * i64::from(starts.times);
    Starts {
        at_ms: now - (limit - pause).max(0),
        ..starts
    }
}

/// Takes back a message of the inbox; none for a prompt that is none, which is not taken any more
/// should it still come.
pub(in crate::control::methods) fn cancel(
    control: &Control,
    prompt: &str,
) -> Result<Option<Cancelled>> {
    use inbox::State;
    let answer = |reason: Option<&str>| {
        Ok(Some(Cancelled {
            prompt: prompt.to_owned(),
            cancelled: reason.is_none(),
            reason: reason.map(str::to_owned),
        }))
    };
    // One given, or taken back by its harness, while this looked is looked at again.
    for _ in 0..5 {
        let Some(message) = inbox::find_or_refuse(prompt)? else {
            return Ok(None);
        };
        let taken_back = match message.state {
            State::Waiting | State::MayHaveArrived if message.is_queued() => {
                message.leaves_queue()?
            }
            State::Given if message.is_queued() => return answer(Some("delivered")),
            State::Waiting => message.settle(State::Cancelled, None)?,
            State::Given if message.in_sandbox() => {
                let Some(given) = &message.attempt else {
                    return answer(Some("uncertain"));
                };
                if !unread(control, &message) {
                    return answer(Some("read"));
                }
                if !message.its_process_runs() {
                    return answer(Some("gone"));
                }
                if !message.cancels()? {
                    continue;
                }
                let asked = sandboxes::cancel(&message.session, given)
                    .context("Whether the message was withdrawn is unknown")?;
                match asked.reason.as_deref() {
                    _ if asked.cancelled => message.settle(State::Cancelled, None)?,
                    // It took this one back already.
                    Some("cancelled") => message.settle(State::Cancelled, None)?,
                    Some("read") => return answer(Some("read")),
                    // Its worker restarted since: what its Mod says of it is asked for at once.
                    Some("never" | "dropped") => {
                        soon(&message.session);
                        return answer(Some("uncertain"));
                    }
                    _ => return answer(Some("delivered")),
                }
            }
            State::Given => {
                let (Some(target), Some(command)) = (message.target(), &message.attempt) else {
                    return answer(Some("uncertain"));
                };
                if !unread(control, &message) {
                    return answer(Some("read"));
                }
                if !message.its_process_runs() {
                    return answer(Some("gone"));
                }
                if !message.cancels()? {
                    continue;
                }
                match withdraw(&target, command) {
                    Ok(()) => message.settle(State::Cancelled, None)?,
                    Err(error) if vendetta_agents::agents::interactive::rejected(&error) => {
                        return answer(Some("delivered"));
                    }
                    Err(error) => {
                        return Err(error.context("Whether the message was withdrawn is unknown"));
                    }
                }
            }
            State::Cancelled => {
                show(control, &message);
                return answer(None);
            }
            State::Read => return answer(Some("read")),
            State::Refused => return answer(Some("dropped")),
            State::MayHaveArrived => return answer(Some("uncertain")),
        };
        if taken_back {
            if let Some(now) = inbox::find(prompt)? {
                show(control, &now);
            }
            return answer(None);
        }
    }
    answer(Some("delivered"))
}

/// `edit_prompt`: changes the words of a message that waits in the inbox.
pub(super) fn edit_prompt(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: EditPrompt = serde_json::from_value(arguments)?;
    control.require_owner_or_worker(name)?;
    let answer = |edited: bool| {
        Ok(serde_json::to_value(Edited {
            prompt: args.prompt.clone(),
            edited,
        })?)
    };
    let Some(message) = inbox::find(&args.prompt)? else {
        return answer(false);
    };
    ensure!(
        message.kept.origin.kind == OriginKind::Owner,
        "Only a message of the owner's can be changed: another's would keep its sender's name. Cancel it and send your own"
    );
    let text = vendetta_protocol::prompt_lines::written(&message.kept.origin, &args.text);
    ensure!(
        vendetta_protocol::text_ok(&text, 64 * 1024),
        "The message is empty or too long"
    );
    ensure!(
        text.trim_start().starts_with('/') == message.kept.command,
        "A message can't become a command, nor a command a message; cancel it and send another"
    );
    ensure!(!never_taken(&text), InputBlockReason::NativeInspection);
    ensure!(
        message.kept.recordings.is_empty(),
        "A voice message can't be changed before it is transcribed; cancel it and send another"
    );
    ensure!(
        message.kept.files.is_empty(),
        "A message with files can't be changed; cancel it and send another"
    );
    match inbox::edit(&args.prompt, &text)? {
        Some(edited) => {
            show(control, &edited);
            answer(true)
        }
        None => answer(false),
    }
}

/// Has a message a restart withdrew from its agent wait for the one that comes; whether it does:
/// its owner may have cancelled it. The log may have heard first that it was withdrawn.
pub(in crate::control::methods) fn waits_for_restart(
    control: &Control,
    request: &str,
) -> Result<bool> {
    use inbox::State;
    while let Some(message) = inbox::find(request)? {
        if !matches!(message.state, State::Waiting | State::Given) {
            show(control, &message);
            return Ok(false);
        }
        if message.reason() == Some(InputBlockReason::Ended) {
            asked(request, Now::Ended);
            show(control, &message);
            return Ok(true);
        }
        message.wait(InputBlockReason::Ended)?;
    }
    Ok(false)
}

/// Drops what still waits for a conversation its owner stopped.
pub(in crate::control::methods) fn stopped(control: &Control, conversation: &str) {
    // A chat waiting to move or moving keeps its waiting messages to hand on to its new computer.
    if homes::elsewhere(conversation).is_some() {
        return;
    }
    for message in waiting_for(conversation) {
        take_back(control, &message);
    }
}

/// Marks messages already waiting for `conversation` (that may start it) with `starts` when its
/// agent is stopped for a move, so if the move is later given up they resume the agent here.
pub(in crate::control::methods) fn moving_stopped(conversation: &str, process: &str) {
    for message in waiting_for(conversation) {
        if message.is_groups() {
            continue;
        }
        let may_resume = message.kept.owners
            || (message.kept.origin.kind != OriginKind::Person && !is_team_update(&message.kept));
        if may_resume && message.kept.starts.is_none() && !message.is_queued() {
            let _ = message.starts(Starts {
                after: process.to_owned(),
                times: 0,
                at_ms: 0,
            });
        }
    }
}

fn waiting_for(conversation: &str) -> Vec<Message> {
    let mut messages = inbox::unsettled().unwrap_or_default();
    messages.retain(|message| {
        message.state == inbox::State::Waiting && message.conversation_key() == conversation
    });
    messages
}

/// What waits for a turn of its own stays, and goes on when its owner says so.
fn take_back(control: &Control, message: &Message) {
    if message.is_queued() {
        let _ = message.pause_queue(true);
        return;
    }
    let _ = message.settle(inbox::State::Cancelled, Some("stopped"));
    if let Ok(Some(now)) = inbox::find(&message.request) {
        show(control, &now);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use inbox::State;
    use vendetta_agents::agents::{discovery, message_log, owner::Owner, prompts};
    use vendetta_layers_testing::BRIDGED;

    const CHAT: &str = "0b9c3f0e-6c1d-4a55-9f0e-2f4f5a1d7c11";

    /// A worker of its own with an open log, and its owner.
    pub(in super::super) struct Desk {
        directory: tempfile::TempDir,
        pub(in super::super) instance: std::sync::Arc<vendetta_instance::Instance>,
    }

    impl Desk {
        pub(in super::super) fn new(name: &str) -> Self {
            vendetta_layers_testing::serve();
            let directory = vendetta_layers_testing::tempdir().unwrap();
            let instance = vendetta_instance::Instance::new(name);
            for (variable, folder) in [("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
                instance.set_var(variable, directory.path().join(folder));
            }
            instance.set_var("VENDETTA_TEST_LOG_ROOM", "none");
            Self {
                directory,
                instance,
            }
        }

        fn owner(&self) -> Control {
            let socket = self.directory.path().join("no-tmux");
            let host = vendetta_agents::terminals::terminal::open(Some(socket)).unwrap();
            Control::new(host).owner(Owner::Always)
        }

        pub(in super::super) fn begin(&self) -> Control {
            vendetta_agents::agents::message_log::begin();
            vendetta_agents::agents::message_log::start().unwrap();
            vendetta_agents::agents::prompts::install(Default::default());
            self.owner()
        }
    }

    fn save(control: &mut Control, provider: &str, waits: bool) -> Result<bool> {
        save_first(control, provider, (CHAT, CHAT), ("words", &[], &[]), waits)
    }

    pub(in super::super) fn stands(request: &str) -> (inbox::State, Option<InputBlockReason>) {
        let message = inbox::find(request).unwrap().expect("saved");
        (message.state, message.reason())
    }

    #[test]
    fn a_first_message_is_saved_once_and_refused_when_nothing_starts() {
        let desk = Desk::new("first-saved");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let conversation = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        for _ in 0..2 {
            assert!(save(&mut owner, BRIDGED, true).unwrap());
        }
        let saved = inbox::unsettled().unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].text, "words");
        assert_eq!(saved[0].conversation_key(), conversation);
        assert!(matches!(first(CHAT), First::Waits));
        drop_first(CHAT);
        let refused = (inbox::State::Refused, Some(InputBlockReason::NotStarted));
        assert_eq!(stands(CHAT), refused);
    }

    /// Its declaration starts a manager that stopped while idle: a saved update alone starts none.
    #[test]
    fn a_saved_team_update_starts_no_agent_by_itself() {
        let desk = Desk::new("update-starts-none");
        let _entered = desk.instance.enter();
        let mut control = desk.begin();
        let conversation = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let stopped = serde_json::from_value(json!({
            "folder": "/p", "id": "lead", "provider": BRIDGED, "cwd": "/p", "spec": vendetta_agents::agents::bindings::Spec::default(), "idle_stopped": true,
            "process_key": vendetta_protocol::process_key("before", BRIDGED, 7, "11"),
            "conversation_key": conversation, "session_id": CHAT,
        }));
        let text = format!("{}\n\n- it", vendetta_protocol::prompt_lines::TEAM_UPDATE);
        let own = vendetta_protocol::prompt_lines::Own::TeamUpdate;
        let saved = control.as_own(own, |control| save_for(control, &stopped.unwrap(), &text));
        assert!(saved.unwrap());
        let rows = inbox::unsettled().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, State::Waiting);
        assert!(rows[0].kept.starts.is_none() && is_team_update(&rows[0].kept));
    }

    #[test]
    fn an_update_that_waited_says_only_what_still_stands() {
        use vendetta_agents::agents::relay::{About, Part, let_go};
        use vendetta_agents::agents::teams;
        let desk = Desk::new("update-stands");
        let _entered = desk.instance.enter();
        let control = desk.begin();
        let manager = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let member = |name: &str| (format!("conv-{name}"), format!("process-{name}"));
        let team = ["stays", "asked", "replied", "failed"].map(|name| member(name).0);
        teams::update(|teams| teams.assign(&manager, &team)).unwrap();
        let reply = Part::Reply {
            anchor: "a".into(),
            at_ms: 1,
        };
        let save = |request: &str| {
            let mut text = format!("{}\n", vendetta_protocol::prompt_lines::TEAM_UPDATE);
            let parts = [
                ("stays", Part::News),
                ("asked", Part::News),
                ("replied", reply.clone()),
                ("failed", Part::Ended { at_ms: 1 }),
            ];
            let about = parts.map(|(name, part)| {
                let from = text.len();
                text.push_str(&format!("\n- {name}"));
                About {
                    from,
                    to: text.len(),
                    members: vec![member(name)],
                    part,
                }
            });
            let kept = Kept {
                origin: vendetta_protocol::prompt_lines::Own::TeamUpdate.origin(),
                owners: false,
                command: false,
                schedule: None,
                naming: None,
                to: None,
                given_ms: None,
                starts_by: None,
                starts: None,
                cancelled: false,
                about: about.to_vec(),
                files: Vec::new(),
                recordings: Vec::new(),
                after_turn: None,
                group: None,
            };
            let key = (BRIDGED.to_owned(), CHAT.to_owned());
            inbox::accept(&key, request, &text, &kept).unwrap()
        };
        let whole = save("update-1");
        assert_eq!(
            as_it_stands(&control, whole.clone()).unwrap().text,
            whole.text
        );
        teams::update(|teams| Ok(teams.release(&team[1..], Some(&manager)))).unwrap();
        // With no teams to be read, nobody is taken for gone.
        let saved = vendetta_protocol_rt::state_directory().join("teams.json");
        let teams_now = std::fs::read(&saved).unwrap();
        std::fs::write(&saved, "{").unwrap();
        let unread = as_it_stands(&control, whole.clone()).unwrap();
        assert_eq!(unread.text, whole.text);
        std::fs::write(&saved, teams_now).unwrap();
        // Gone, its question can't be answered; what it replied, nobody read yet, and that it
        // failed, its manager does not know.
        let left = as_it_stands(&control, whole).unwrap().text;
        assert!(
            ["- stays", "- replied", "- failed"]
                .iter()
                .all(|part| left.contains(part)),
            "{left}"
        );
        assert!(!left.contains("- asked"), "{left}");
        // Its manager let those go itself, and the last one goes too: nothing is told.
        let_go(&manager, &team[2..]);
        teams::update(|teams| Ok(teams.release(&team[..1], Some(&manager)))).unwrap();
        let whole = inbox::find("update-1").unwrap().unwrap();
        assert!(as_it_stands(&control, whole).is_none());
        assert_eq!(stands("update-1").0, State::Cancelled);
    }

    #[test]
    fn a_new_managers_brief_is_saved_before_it_starts_and_counts_as_its_brief() {
        let desk = Desk::new("brief-saved");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let conversation = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let there = vendetta_protocol::sandbox_key("demo", &conversation).unwrap();
        assert!(!brief_saved(&conversation));
        let first = |control: &mut Control, words: &str| {
            save_first(control, BRIDGED, (CHAT, CHAT), (words, &[], &[]), true)
        };
        assert!(
            owner
                .as_brief("work", &[], Some("Ship it"), false, None, first)
                .unwrap()
        );
        let saved = inbox::find(CHAT).unwrap().unwrap();
        let brief = vendetta_protocol::prompt_lines::Own::ManagerBrief.origin();
        assert_eq!(saved.kept.origin, brief);
        let request = vendetta_agents::agents::teams::request_in(&saved.text);
        assert_eq!(request, Some("Ship it"));
        // One put into a team, or taken out, hears of it once it has its brief, or will.
        let told = |control: &mut Control, manager: &str| {
            let mut told = json!({});
            let keys = [manager.to_owned()];
            control.tell_members(&mut told, &keys, None, |_, _| "led by another".into());
            !told["member_notice_error"].is_null() || told["members_notified"] != json!([])
        };
        let other = vendetta_protocol::conversation_key("", BRIDGED, 0, "", "another");
        for manager in [&conversation, &other] {
            let member = [format!("{manager}-member")];
            vendetta_agents::agents::teams::update(|teams| teams.assign(manager, &member)).unwrap();
        }
        assert!(told(&mut owner, &conversation));
        assert!(
            !told(&mut owner, &other),
            "it gets its whole team with its brief"
        );
        // A change of its team does not send it again.
        assert!(brief_saved(&conversation) && brief_saved(&there));
        // Its brief says the team it has by then, and what was asked.
        let line = vendetta_protocol::prompt_lines::Own::ManagerBrief.line();
        assert!(saved.text.starts_with(line), "{}", saved.text);
        let now = |request: Option<&str>| format!("now: {}\n{line}", request.unwrap());
        assert!(brief_again(&conversation, now));
        // As Vendetta's own, whose line no other may write.
        assert_eq!(
            inbox::find(CHAT).unwrap().unwrap().text,
            format!("{line}\nnow: Ship it\n> {line}")
        );
    }

    /// Each try over the link is noted as given first, and the sandbox may refuse it.
    #[test]
    fn a_first_message_went_to_a_sandbox_only_once_its_agent_has_it() {
        let desk = Desk::new("sandbox-first");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let inner = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let conversation = vendetta_protocol::sandbox_key("demo", &inner).unwrap();
        let words = ("words", &[][..], &[][..]);
        save_first(&mut owner, BRIDGED, (CHAT, &conversation), words, true).unwrap();
        let message = inbox::find(CHAT).unwrap().unwrap();
        message.settle(State::Given, None).unwrap();
        let inner = vendetta_protocol::process_key("boot", BRIDGED, 7, "11");
        let there = vendetta_protocol::sandbox_key("demo", &inner).unwrap();
        let went = |process: &str| first_went(CHAT, process, Duration::ZERO);
        assert!(matches!(went(&there), Handoff::Held));
        // Here it is given only as the agent's own Mod has it.
        assert!(matches!(went(&inner), Handoff::Sent));
    }

    #[test]
    fn a_brief_that_never_went_and_a_plain_first_message_are_no_brief() {
        let desk = Desk::new("brief-refused");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let conversation = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let first = |control: &mut Control, words: &str| {
            save_first(control, BRIDGED, (CHAT, CHAT), (words, &[], &[]), true)
        };
        owner
            .as_brief("work", &[], None, false, None, first)
            .unwrap();
        drop_first(CHAT);
        assert!(!brief_saved(&conversation));
        // Nor is one that ended written anew.
        assert!(!brief_again(&conversation, |_| "later".into()));
        let other = "7b9c3f0e-6c1d-4a55-9f0e-2f4f5a1d7c22";
        save_first(
            &mut owner,
            BRIDGED,
            (other, other),
            ("words", &[], &[]),
            true,
        )
        .unwrap();
        let other = vendetta_protocol::conversation_key("", BRIDGED, 0, "", other);
        assert!(!brief_saved(&other));
    }

    #[test]
    fn a_first_message_keeps_its_photo_beside_a_staged_file() {
        use crate::control::methods::decode_image;
        use vendetta_agents::agents::staged;
        let desk = Desk::new("first-photo");
        let _entered = desk.instance.enter();
        let args = vendetta_protocol::rpc::people::StageAgentFile {
            size: 5,
            extension: "txt".into(),
            data: "bm90ZXM=".into(),
            ..Default::default()
        };
        let now = std::time::SystemTime::now();
        let staged = staged::stage(&staged::folder(), &args, "7:11", now).unwrap();
        let image = decode_image("image/png", crate::world::create_photos::PNG).unwrap();
        let first = ("Crop it", std::slice::from_ref(&image), &[][..]);
        assert!(save_first(&mut desk.begin(), BRIDGED, (CHAT, CHAT), first, true).unwrap());
        let message = inbox::find(CHAT).unwrap().unwrap();
        let [photo] = &message.kept.files[..] else {
            panic!("{:?}", message.kept.files);
        };
        assert!(message.text.contains(photo), "{}", message.text);
        assert_eq!(std::fs::read(photo).unwrap(), image.bytes());
        assert_eq!(std::fs::read(staged.path.unwrap()).unwrap(), b"notes");
    }

    #[test]
    fn a_file_keeps_its_name_where_its_agents_would_make_the_text_too_long() {
        use vendetta_agents::agents::staged;
        let desk = Desk::new("long-with-file");
        let _entered = desk.instance.enter();
        save(&mut desk.begin(), BRIDGED, true).unwrap();
        let mut kept = inbox::find(CHAT).unwrap().unwrap().kept;
        kept.starts_by = None;
        kept.owners = true;
        let key = (BRIDGED.to_owned(), CHAT.to_owned());
        let prefix = vendetta_protocol_rt::agent_files_prefix(BRIDGED, CHAT);
        for (request, spare, renamed) in [
            ("fits", prefix.len(), true),
            ("one-over", prefix.len() - 1, false),
        ] {
            let args = vendetta_protocol::rpc::people::StageAgentFile {
                size: 5,
                extension: "txt".into(),
                data: "bm90ZXM=".into(),
                ..Default::default()
            };
            let now = std::time::SystemTime::now();
            let staged = staged::stage(&staged::folder(), &args, "7:11", now).unwrap();
            let path = staged.path.unwrap().to_str().unwrap().to_owned();
            let words = "x".repeat(inbox::MAX_TEXT - spare - path.len() - 1);
            let text = format!("{words} {path}");
            kept.files = vec![path.clone()];
            let taken = inbox::accept(&key, request, &text, &kept).unwrap();
            assert!(vendetta_protocol::text_ok(&taken.text, inbox::MAX_TEXT));
            assert_eq!(taken.kept.files[0] != path, renamed, "{request}");
            assert!(taken.text.ends_with(&taken.kept.files[0]));
            assert_eq!(std::fs::read(&taken.kept.files[0]).unwrap(), b"notes");
        }
    }

    /// A try moved the files and ended before its row was there, or still writes it.
    #[test]
    fn a_message_sent_again_finds_the_files_its_first_try_moved() {
        use vendetta_agents::agents::staged;
        let desk = Desk::new("again-with-file");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        owner.saved_owners = Some(true);
        let now = std::time::SystemTime::now();
        let moved = || {
            let args = vendetta_protocol::rpc::people::StageAgentFile {
                size: 5,
                extension: "txt".into(),
                data: "bm90ZXM=".into(),
                ..Default::default()
            };
            let staged = staged::stage(&staged::folder(), &args, "7:11", now).unwrap();
            let path = staged.path.unwrap().to_str().unwrap().to_owned();
            let mut files = [path.clone()];
            drop(staged::name_for(
                &staged::folder(),
                (BRIDGED, CHAT),
                &mut files,
                now,
            ));
            assert!(!std::path::Path::new(&path).exists());
            let [is] = files;
            (path, is)
        };

        let (was, is) = moved();
        let text = format!("See {was}");
        let first = (&*text, &[][..], std::slice::from_ref(&was));
        assert!(save_first(&mut owner, BRIDGED, (CHAT, CHAT), first, true).unwrap());
        let saved = inbox::find(CHAT).unwrap().unwrap();
        assert_eq!(saved.text, format!("See {is}"));
        assert_eq!(saved.kept.files, [is]);

        let mut sends = |request: &str, file: &str| {
            let args = json!({"id": "agent-1", "text": format!("See {file}"), "request": request,
                "files": [file]});
            let args: SendMessage = serde_json::from_value(args).unwrap();
            let whom = |_: &mut Control, _: &Kept| {
                Ok(Some(Whom {
                    key: (BRIDGED.into(), CHAT.into()),
                    conversation: vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT),
                    process: String::new(),
                    ended: true,
                    starts: false,
                }))
            };
            let sent = super::save(&mut owner, "send_message", &args, (true, false), None, whom);
            sent.unwrap().unwrap()
        };
        let (was, is) = moved();
        assert!(sends("again", &was).submitted);
        let saved = inbox::find("again").unwrap().unwrap();
        assert_eq!(saved.text, format!("See {is}"));
        std::fs::remove_file(&is).unwrap();
        let sent = sends("gone", &was);
        assert!(matches!(
            sent.reason,
            Some(SendRefusal::Blocked(InputBlockReason::FilesGone))
        ));
    }

    #[test]
    fn a_create_with_an_id_in_use_is_refused() {
        let desk = Desk::new("id-in-use");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        save(&mut owner, BRIDGED, true).unwrap();
        // One that has its own first message alone was not begun yet, and is made again.
        let used = "7b9c3f0e-6c1d-4a55-9f0e-2f4f5a1d7c22";
        let mut kept = inbox::find(CHAT).unwrap().unwrap().kept;
        kept.starts_by = None;
        let key = (BRIDGED.to_owned(), used.to_owned());
        inbox::accept(&key, "device-1", "before", &kept).unwrap();
        let mut agent = desk.owner();
        agent.sending_as = Some(prompts::Origin::of(
            vendetta_agents::agents::prompts::OriginKind::Agent,
            Some("Other".into()),
        ));
        assert!(refuse_used(&mut agent, BRIDGED, CHAT).is_err());
        assert!(refuse_used(&mut agent, BRIDGED, used).is_err());
        refuse_used(&mut owner, BRIDGED, CHAT).unwrap();
        agent.sending_as.as_mut().unwrap().conversation_key = Some("agent-1".into());
        let own = "9b9c3f0e-6c1d-4a55-9f0e-2f4f5a1d7c44";
        assert!(save_first(&mut agent, BRIDGED, (own, own), ("its own", &[], &[]), true).unwrap());
        refuse_used(&mut agent, BRIDGED, own).unwrap();
        refuse_used(&mut owner, BRIDGED, used).unwrap();
        // Nor is another message's name a chat's id.
        let name = "8b9c3f0e-6c1d-4a55-9f0e-2f4f5a1d7c33";
        inbox::accept(&key, name, "after", &kept).unwrap();
        let first = ("words", &[][..], &[][..]);
        assert!(save_first(&mut owner, BRIDGED, (name, name), first, true).is_err());
    }

    #[test]
    fn a_full_disk_refuses_a_first_message_before_anything_starts() {
        let desk = Desk::new("first-full");
        let _entered = desk.instance.enter();
        inbox::closed(&inbox::Error::DiskFull);
        let refused = save(&mut desk.owner(), BRIDGED, true).unwrap_err();
        assert_eq!(
            InputBlockReason::from_error(refused),
            InputBlockReason::DiskFull
        );
    }

    #[test]
    fn a_harness_that_names_its_own_conversations_saves_no_first_message() {
        let desk = Desk::new("first-other");
        let _entered = desk.instance.enter();
        assert!(!save(&mut desk.begin(), vendetta_layers_testing::STRICT, true).unwrap());
        assert!(inbox::find(CHAT).unwrap().is_none());
    }

    /// Who made the chat is gone: the worker, restarted between the row and the launch, finds no
    /// agent, and ends the message rather than let it wait for ever.
    #[test]
    fn a_first_message_nothing_starts_ends_and_one_whose_chat_may_start_it_waits() {
        let desk = Desk::new("first-ends");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let socket = desk.directory.path().join("no-tmux");
        let conversation = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let look = || {
            let claim = Claim::take(&conversation).unwrap();
            later(&socket, None, &claim, CHAT);
        };
        save(&mut owner, BRIDGED, false).unwrap();
        look();
        assert_eq!(stands(CHAT).0, inbox::State::Waiting, "it may be starting");
        desk.instance.set_var("VENDETTA_TEST_INBOX_STARTED_MS", "0");
        let launching = Launching::of(CHAT, false);
        look();
        assert_eq!(stands(CHAT).0, inbox::State::Waiting, "it is starting");
        drop(launching);
        look();
        let refused = (inbox::State::Refused, Some(InputBlockReason::NotStarted));
        assert_eq!(stands(CHAT), refused);
    }

    #[test]
    fn a_first_message_waits_for_its_chat_and_ends_with_a_launch_of_its_own_that_failed() {
        let desk = Desk::new("first-waits");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        desk.instance.set_var("VENDETTA_TEST_INBOX_STARTED_MS", "0");
        save(&mut owner, BRIDGED, true).unwrap();
        drop(Launching::of(CHAT, false));
        let conversation = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let claim = Claim::take(&conversation).unwrap();
        let socket = desk.directory.path().join("no-tmux");
        later(&socket, None, &claim, CHAT);
        assert_eq!(stands(CHAT).0, inbox::State::Waiting);
        drop(Launching::of(CHAT, true));
        assert_eq!(stands(CHAT).0, inbox::State::Refused);
    }

    /// A past conversation its owner writes to, by the handle of a history listing.
    pub(in super::super) fn past(control: &mut Control, boot: &str) -> String {
        let entry: history::Entry = serde_json::from_value(json!({
            "provider": BRIDGED, "session_id": CHAT, "pid": 1, "process_start": "1", "boot": boot,
            "server": "", "pane": "", "tmux_session": "p", "project": "p", "title": "t", "cwd": "/",
            "state": "idle", "tab": "", "first_ms": 1, "updated_ms": 1,
        }))
        .unwrap();
        let id = "history-1".to_owned();
        control.archives.insert(id.clone(), Arc::new(entry));
        control.saved_owners = Some(true);
        id
    }

    /// As after `/clear`: the process still runs, another conversation. A message to the one it
    /// left waits for a start of that one.
    #[test]
    fn a_message_to_a_conversation_its_process_went_on_from_starts_it() {
        let desk = Desk::new("went-on");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let id = past(&mut owner, vendetta_protocol_rt::process::boot_id().trim());
        let entry = Arc::make_mut(owner.archives.get_mut(&id).unwrap());
        entry.pid = std::process::id();
        entry.process_start = vendetta_protocol_rt::process::process_start(entry.pid);
        entry.updated_ms = vendetta_protocol::now_ms_i64();
        let mut next = entry.clone();
        assert!(!owner.agent_ended(&id), "it runs");
        next.session_id = "next".into();
        next.updated_ms += 1;
        history::save_before_idle_stop(&next).unwrap();
        let args = json!({"id": id, "text": "words", "request": "one"});
        let args = serde_json::from_value(args).unwrap();
        take(&mut owner, "send_message", &args).unwrap().unwrap();
        let saved = inbox::find("one").unwrap().unwrap();
        assert_eq!(saved.session, CHAT);
        assert!(saved.kept.starts.is_some());
    }

    /// Nothing gives what is saved for an agent whose harness has no Mod.
    #[test]
    fn a_message_to_a_harness_that_saves_none_goes_directly_also_under_a_request() {
        let desk = Desk::new("saves-none");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let id = past(&mut owner, "before");
        let entry = Arc::make_mut(owner.archives.get_mut(&id).unwrap());
        entry.provider = vendetta_layers_testing::STRICT.into();
        let args = json!({"id": id, "text": "words", "request": "one"});
        let args = serde_json::from_value(args).unwrap();
        assert!(take(&mut owner, "send_message", &args).unwrap().is_none());
        assert!(inbox::find("one").unwrap().is_none());
    }

    /// An id is its sender's, for one conversation: under another's nothing is saved, and it is told.
    #[test]
    fn a_message_under_the_id_of_another_is_refused_and_not_answered_as_saved() {
        let desk = Desk::new("id-taken");
        let _entered = desk.instance.enter();
        let mut control = desk.begin();
        let chat = |name: &str, saves| {
            let inner = vendetta_protocol::conversation_key("", BRIDGED, 0, "", name);
            let process = vendetta_protocol::process_key("boot", BRIDGED, 7, "11");
            Some(sandboxes::Chat {
                saves,
                provider: BRIDGED.into(),
                conversation: vendetta_protocol::sandbox_key("demo", &inner).unwrap(),
                process: vendetta_protocol::sandbox_key("demo", &process).unwrap(),
                ended: true,
                unsure: false,
            })
        };
        let person = |name: &str| {
            Some(vendetta_agents::agents::prompts::Origin {
                kind: OriginKind::Person,
                conversation_key: None,
                name: Some(name.into()),
                via: None,
            })
        };
        let mut send = |chat, from| {
            control.saved_owners = Some(true);
            control.speak_for(from);
            let args = json!({"id": "agent-1", "text": "words", "request": "one"});
            let args = serde_json::from_value(args).unwrap();
            take_for_sandbox(&mut control, chat, &args)
                .unwrap()
                .unwrap()
        };
        assert!(send(chat("a", true), None).submitted);
        // The same again, also where nothing more is saved now.
        for saves in [true, false] {
            assert_eq!(send(chat("a", saves), None).prompt.as_deref(), Some("one"));
        }
        for (chat, from, why) in [
            // Its own sender's, whose agent has a new conversation: sent again, it would run twice.
            (chat("b", true), None, ID_SAVED_BEFORE),
            (chat("a", true), person("Ana"), ID_TAKEN),
            (chat("a", false), person("Ana"), ID_TAKEN),
            (None, person("Ana"), ID_TAKEN),
        ] {
            let sent = send(chat, from);
            assert!(sent.rejected && !sent.submitted && sent.prompt.is_none());
            assert_eq!(sent.reason, Some(SendRefusal::Other(why.into())));
            assert!(sent.delivery.is_none() && sent.row.is_none());
        }
        assert_eq!(inbox::unsettled().unwrap().len(), 1);
    }

    /// The agent runs in a sandbox: its owner's message is saved here, by the sandbox's key, and
    /// starts the agent when it was sent after that ended.
    #[test]
    fn a_message_to_an_agent_in_a_sandbox_is_saved_here() {
        let desk = Desk::new("sandbox-saved");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        owner.saved_owners = Some(true);
        let inner = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let conversation = vendetta_protocol::sandbox_key("demo", &inner).unwrap();
        let inner = vendetta_protocol::process_key("boot", BRIDGED, 7, "11");
        let process = vendetta_protocol::sandbox_key("demo", &inner).unwrap();
        let chat = |ended| sandboxes::Chat {
            saves: true,
            provider: BRIDGED.into(),
            conversation: conversation.clone(),
            process: process.clone(),
            ended,
            unsure: false,
        };
        let args = |request: &str, files: &[&str]| -> SendMessage {
            let args =
                json!({"id": "agent-1", "text": "words", "request": request, "files": files});
            serde_json::from_value(args).unwrap()
        };
        for (request, ended) in [("runs", false), ("ended", true)] {
            for _ in 0..2 {
                let sent = take_for_sandbox(&mut owner, Some(chat(ended)), &args(request, &[]));
                let sent = sent.unwrap().unwrap();
                assert!(sent.submitted, "{request}");
                assert_eq!(sent.prompt.as_deref(), Some(request));
            }
            let saved = inbox::find(request).unwrap().unwrap();
            assert_eq!(saved.state, State::Waiting);
            assert!(saved.in_sandbox());
            assert_eq!(saved.conversation_key(), conversation);
            assert_eq!(
                saved.kept.starts.map(|starts| starts.after),
                ended.then(|| process.clone())
            );
        }
        // Its sandbox had just stopped, which this host did not know yet.
        let unsure = sandboxes::Chat {
            unsure: true,
            ..chat(false)
        };
        take_for_sandbox(&mut owner, Some(unsure), &args("unsure", &[])).unwrap();
        let saved = inbox::find("unsure").unwrap().unwrap();
        assert_eq!(saved.kept.starts.unwrap().after, process);
        assert_eq!(inbox::unsettled().unwrap().len(), 3);
        // A chat of an older sandbox, and a file, go as they always did.
        for (chat, args) in [
            (None, args("older", &[])),
            (Some(chat(false)), args("file", &["/tmp/file"])),
        ] {
            assert!(take_for_sandbox(&mut owner, chat, &args).unwrap().is_none());
        }
        // The worker's own start none.
        owner.saved_owners = Some(false);
        let sent = take_for_sandbox(&mut owner, Some(chat(true)), &args("another", &[]));
        assert!(sent.unwrap().is_none());
        owner.peer = Some(std::process::id());
        // An agent's does, also where the sandbox does not say, and while a Stop is under way.
        for (request, ended, unsure) in [
            ("agents", true, false),
            ("asks", false, true),
            ("stops", false, false),
        ] {
            let chat = sandboxes::Chat {
                unsure,
                ..chat(ended)
            };
            if request == "stops" {
                stop_begins(&chat);
            }
            let sent = take_for_sandbox(&mut owner, Some(chat), &args(request, &[]));
            let sent = sent.unwrap().unwrap();
            assert!(sent.submitted, "{request}");
            assert_eq!(sent.delivery, Some(Delivery::Waiting), "{request}");
            let saved = inbox::find(request).unwrap().unwrap();
            assert_eq!(saved.kept.starts.unwrap().after, process, "{request}");
            assert!(!saved.kept.owners);
        }
        // The worker's own waits behind that Stop, and starts nothing.
        owner.peer = None;
        take_for_sandbox(&mut owner, Some(chat(false)), &args("update", &[])).unwrap();
        assert!(
            inbox::find("update")
                .unwrap()
                .unwrap()
                .kept
                .starts
                .is_none()
        );
    }

    /// A Stop in a sandbox may be refused: only one that ends the agent takes back what waited, and
    /// never what its owner sent meanwhile.
    #[test]
    fn a_stop_in_a_sandbox_takes_back_what_waited_only_when_it_ends_the_agent() {
        let desk = Desk::new("sandbox-stops");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        owner.saved_owners = Some(true);
        let inner = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let process = vendetta_protocol::process_key("boot", BRIDGED, 7, "11");
        let chat = || sandboxes::Chat {
            saves: true,
            provider: BRIDGED.into(),
            conversation: vendetta_protocol::sandbox_key("demo", &inner).unwrap(),
            process: vendetta_protocol::sandbox_key("demo", &process).unwrap(),
            ended: false,
            unsure: false,
        };
        let say = |owner: &mut Control, request: &str| {
            let args = json!({"id": "agent-1", "text": "words", "request": request});
            let args = serde_json::from_value(args).unwrap();
            assert!(
                take_for_sandbox(owner, Some(chat()), &args)
                    .unwrap()
                    .is_some()
            );
        };
        say(&mut owner, "before");
        let waited = stop_begins(&chat());
        assert_eq!(waited, ["before"]);
        assert!(is_stopping(&chat().process));
        assert_eq!(stands("before").0, State::Waiting);
        stop_over(&owner, &chat(), &waited, false);
        assert!(!is_stopping(&chat().process));
        assert_eq!(stands("before").0, State::Waiting, "refused");

        let waited = stop_begins(&chat());
        say(&mut owner, "meanwhile");
        stop_over(&owner, &chat(), &waited, true);
        assert_eq!(stands("before").0, State::Cancelled);
        assert_eq!(stands("meanwhile").0, State::Waiting);
    }

    /// Its words are never sent past the log, which may have them.
    #[test]
    fn a_first_message_waits_while_the_log_cannot_say_whether_it_is_saved() {
        let desk = Desk::new("sandbox-first-hidden");
        let _entered = desk.instance.enter();
        let args = json!({"agent": "a", "prompt": "words", "request": CHAT, "wait_ms": 1});
        let args = serde_json::from_value(args).unwrap();
        desk.instance
            .set_var("VENDETTA_TEST_MESSAGE_LOG_OPEN_MS", "1");
        message_log::begin();
        assert!(inbox::find(CHAT).is_err());
        let told = first_for_sandbox(&args).expect("not another way");
        assert_eq!(
            told.outcome,
            vendetta_protocol::rpc::launch::FirstOutcome::Waiting
        );
        // Open, it says that none is saved here.
        desk.instance
            .set_var("VENDETTA_TEST_MESSAGE_LOG_OPEN_MS", "20000");
        let _owner = desk.begin();
        assert!(first_for_sandbox(&args).is_none());
    }

    #[test]
    fn a_stopped_agent_is_tried_three_times_for_a_message_over_restarts() {
        let desk = Desk::new("starts-thrice");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        // Another boot's, so its process surely ended.
        let id = past(&mut owner, "before");
        let sent = owner
            .call(
                "send_message",
                json!({"id": id, "text": "go on", "request": "m"}),
            )
            .unwrap();
        assert_eq!(sent["delivery"], "waiting", "{sent}");
        let kept = || inbox::find("m").unwrap().unwrap().kept.starts.unwrap();
        assert_eq!(kept().times, 0);
        let conversation = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let socket = desk.directory.path().join("no-tmux");
        let look = || {
            let claim = Claim::take(&conversation).unwrap();
            later(&socket, None, &claim, "m");
            // As in a worker just started.
            ASKED.lock().unwrap().clear();
        };
        for _ in 0..2 {
            look();
            assert_eq!(kept().times, 1, "that start may be on its way");
        }
        desk.instance.set_var("VENDETTA_TEST_INBOX_STARTED_MS", "0");
        for times in [2, 3] {
            look();
            assert_eq!(kept().times, times);
            assert_eq!(stands("m").0, State::Waiting);
        }
        look();
        assert_eq!(
            stands("m"),
            (State::Refused, Some(InputBlockReason::NotStarted))
        );
    }

    /// The conversation [`past`] has, as a member of group `g`.
    fn joined() -> String {
        let conversation = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        in_group(1, &conversation);
        conversation
    }

    fn in_group(no: u32, conversation: &str) {
        use vendetta_agents::agents::group_members::{Membership, update};
        let member = Membership {
            group: "g".into(),
            no,
            keeper: None,
            place: vendetta_protocol::rpc::groups::Place::Own {},
            conversation: conversation.into(),
            process: String::new(),
            stopped: None,
        };
        update(|groups| {
            groups.members.retain(|member| member.no != no);
            groups.join(member)
        })
        .unwrap();
    }

    /// A turn of member 1 of group `g`, which starts its agent or not.
    fn turn(request: &str, starts: bool) -> Message {
        let kept = json!({
            "origin": Origin::owner(), "owners": false, "command": false,
            "group": {"group": "g", "no": 1},
        });
        let mut kept: Kept = serde_json::from_value(kept).unwrap();
        kept.starts = starts.then(|| Starts {
            after: "before".into(),
            times: 0,
            at_ms: 0,
        });
        inbox::accept(&(BRIDGED.into(), CHAT.into()), request, "words", &kept).unwrap()
    }

    /// Which messages a pass tries, of those that are due.
    fn tried(desk: &Desk) -> Vec<String> {
        ASKED.lock().unwrap().clear();
        pass(&desk.directory.path().join("no-tmux"), None, &mut true);
        let giving = GIVING.0.lock().unwrap();
        let limit = vendetta_protocol::scaled(Duration::from_secs(20));
        let (giving, late) = (GIVING.1)
            .wait_timeout_while(giving, limit, |giving| !giving.is_empty())
            .unwrap();
        assert!(!late.timed_out());
        drop(giving);
        let mut tried: Vec<_> = ASKED.lock().unwrap().keys().cloned().collect();
        tried.sort();
        tried
    }

    #[test]
    fn a_slow_sandbox_holds_up_its_own_chats_alone() {
        let _entered = vendetta_instance::Instance::new("givers").enter();
        let here =
            |n: usize| vendetta_protocol::conversation_key("", BRIDGED, 0, "", &n.to_string());
        let there = |sandbox: &str, n| vendetta_protocol::sandbox_key(sandbox, &here(n)).unwrap();
        let slow = [there("slow", 0), there("slow", 1)].map(|key| Claim::take(&key).unwrap());
        assert!(Claim::take(&there("slow", 2)).is_none());
        let _other = Claim::take(&there("other", 0)).unwrap();
        let _all: Vec<_> = (0..GIVERS)
            .map(|n| Claim::take(&here(n)).unwrap())
            .collect();
        assert!(Claim::take(&here(GIVERS)).is_none());
        assert!(Claim::take(&here(0)).is_none(), "one at a time");
        drop(slow);
        assert!(Claim::take(&there("slow", 2)).is_some());
    }

    #[test]
    fn a_groups_turn_goes_behind_all_else_and_a_queue_that_stands_is_not_before_it() {
        let desk = Desk::new("group-order");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let id = past(&mut owner, "before");
        joined();
        turn("turn", false);
        turn("turn-2", false);
        assert_eq!(tried(&desk), ["turn"]);
        let mut send = |request: &str, after_turn: bool| {
            let args = json!({
                "id": id, "text": "words", "request": request, "after_turn": after_turn,
            });
            owner.call("send_message", args).unwrap()
        };
        send("queued", true);
        assert_eq!(tried(&desk), ["queued"], "the queue is before it");
        inbox::find("queued")
            .unwrap()
            .unwrap()
            .pause_queue(true)
            .unwrap();
        assert_eq!(tried(&desk), ["turn"], "the queue stands");
        send("owners", false);
        assert_eq!(tried(&desk), ["owners"], "the owner's is before all");
    }

    /// After a `/clear` its agent runs another conversation: a turn for the one before goes to
    /// neither, and starts nothing.
    #[test]
    fn a_groups_turn_waits_once_its_member_left_the_conversation_it_is_for() {
        let desk = Desk::new("group-cleared");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        past(&mut owner, "before");
        let conversation = joined();
        turn("turn", true);
        assert_eq!(starting(&conversation).len(), 1);
        in_group(1, "another");
        assert!(tried(&desk).is_empty());
        assert!(starting(&conversation).is_empty());
        let claim = Claim::take(&conversation).unwrap();
        let socket = desk.directory.path().join("no-tmux");
        later(&socket, None, &claim, "turn");
        drop(claim);
        assert_eq!(stands("turn"), (State::Waiting, None));
        let kept = inbox::find("turn").unwrap().unwrap().kept;
        assert_eq!(kept.starts.unwrap().times, 0);
        // Nor where that can't be read.
        in_group(1, &conversation);
        assert_eq!(starting(&conversation).len(), 1);
        let members = vendetta_protocol_rt::state_directory().join("group-members.json");
        std::fs::write(members, "{").unwrap();
        assert!(starting(&conversation).is_empty());
        assert!(tried(&desk).is_empty());
    }

    /// What the owner sent starts the agent by itself: the tries of a group's turn are not its.
    #[test]
    fn a_groups_turn_starts_its_agent_only_where_no_message_does() {
        let desk = Desk::new("group-starts");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let id = past(&mut owner, "before");
        let conversation = joined();
        let requests = || {
            let messages = starting(&conversation).into_iter();
            messages.map(|message| message.request).collect::<Vec<_>>()
        };
        turn("waits", false);
        assert!(requests().is_empty());
        turn("turn", true);
        assert_eq!(requests(), ["turn"]);
        let args = json!({"id": id, "text": "go on", "request": "owners"});
        owner.call("send_message", args).unwrap();
        turn("later", true);
        assert_eq!(requests(), ["owners"]);
        // A Stop takes back both, as it does any message.
        stopped(&owner, &conversation);
        for request in ["turn", "owners", "waits"] {
            assert_eq!(stands(request).0, State::Cancelled, "{request}");
        }
    }

    /// Tried at most three times, over restarts, as for the owner's.
    #[test]
    fn a_groups_turn_whose_agent_never_starts_is_refused() {
        let desk = Desk::new("group-starts-thrice");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        past(&mut owner, "before");
        let conversation = joined();
        desk.instance.set_var("VENDETTA_TEST_INBOX_STARTED_MS", "0");
        turn("turn", true);
        turn("waits", false);
        let socket = desk.directory.path().join("no-tmux");
        for _ in 0..=TRIES {
            assert_eq!(stands("turn").0, State::Waiting);
            ASKED.lock().unwrap().clear();
            let claim = Claim::take(&conversation).unwrap();
            later(&socket, None, &claim, "turn");
        }
        let not_started = Some(InputBlockReason::NotStarted);
        assert_eq!(stands("turn"), (State::Refused, not_started));
        assert_eq!(stands("waits").0, State::Waiting);
    }

    /// What waited as its owner stopped the sandbox starts nothing and keeps its tries; a message
    /// sent after that does.
    #[test]
    fn a_sandbox_its_owner_stopped_is_started_by_a_later_message_alone() {
        let desk = Desk::new("sandbox-stopped");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        owner.saved_owners = Some(true);
        let inner = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let conversation = vendetta_protocol::sandbox_key("demo", &inner).unwrap();
        let inner = vendetta_protocol::process_key("boot", BRIDGED, 7, "11");
        let process = vendetta_protocol::sandbox_key("demo", &inner).unwrap();
        let send = |owner: &mut Control, request: &str| {
            let chat = sandboxes::Chat {
                saves: true,
                provider: BRIDGED.into(),
                conversation: conversation.clone(),
                process: process.clone(),
                ended: true,
                unsure: false,
            };
            let args = json!({"id": "agent-1", "text": "words", "request": request});
            let args: SendMessage = serde_json::from_value(args).unwrap();
            let sent = take_for_sandbox(owner, Some(chat), &args).unwrap();
            sent.unwrap().reason
        };
        let row = |request: &str| inbox::find(request).unwrap().unwrap();
        let times = |request: &str| row(request).kept.starts.unwrap().times;
        let ended = Some(SendRefusal::Blocked(InputBlockReason::Ended));
        let folder = vendetta_protocol_rt::state_directory().join("sandboxes/demo");
        std::fs::create_dir_all(&folder).unwrap();
        let mark = folder.join(".stopped");

        send(&mut owner, "before");
        std::fs::write(&mark, row("before").at_ms.to_string()).unwrap();
        assert!(stays_stopped(&conversation));
        start_again(&mut owner, &conversation);
        assert_eq!(times("before"), 0);
        assert_eq!(stands("before").0, State::Waiting);

        std::fs::write(&mark, (row("before").at_ms - 1).to_string()).unwrap();
        row("before")
            .wait(InputBlockReason::SandboxStopped)
            .unwrap();
        assert_eq!(send(&mut owner, "after"), ended, "it starts the sandbox");
        start_again(&mut owner, &conversation);
        assert_eq!((times("before"), times("after")), (0, 1));

        // Stopped again meanwhile, then started by its owner.
        std::fs::write(&mark, i64::MAX.to_string()).unwrap();
        desk.instance.set_var("VENDETTA_TEST_INBOX_STARTED_MS", "0");
        start_again(&mut owner, &conversation);
        assert_eq!(times("after"), 1);
        std::fs::remove_file(&mark).unwrap();
        start_again(&mut owner, &conversation);
        assert_eq!(times("after"), 2);
    }

    /// The listing its owner wrote from was a moment old.
    #[test]
    fn a_message_to_an_agent_that_ended_since_it_was_listed_is_saved_and_starts_it() {
        let desk = Desk::new("ended-since");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let gone = |boot: &str| super::super::super::scan::Identity {
            boot: boot.into(),
            server: String::new(),
            pane: String::new(),
            pane_pid: 0,
            pane_start: String::new(),
            pid: std::process::id(),
            start: discovery::process_start(std::process::id()),
            provider: BRIDGED.parse().unwrap(),
            session_id: CHAT.into(),
            executable: PathBuf::new(),
        };
        let send = |control: &mut Control, request: &str| {
            let args = json!({"id": "agent-1", "text": "go on", "request": request});
            control.call("send_message", args).unwrap()
        };
        owner.agents.insert("agent-1".into(), gone("before"));
        owner.saved_owners = Some(true);
        let sent = send(&mut owner, "owners");
        assert_eq!(sent["delivery"], "waiting", "{sent}");
        assert!(
            inbox::find("owners")
                .unwrap()
                .unwrap()
                .kept
                .starts
                .is_some()
        );
        owner.saved_owners = Some(false);
        assert_eq!(send(&mut owner, "workers")["rejected"], true);
        // An agent may start it a moment later anyway.
        owner.peer = Some(std::process::id());
        assert_eq!(send(&mut owner, "agents")["delivery"], "waiting");
        let kept = inbox::find("agents").unwrap().unwrap().kept;
        assert!(kept.starts.is_some() && !kept.owners);
        // Not found, and not known to have ended.
        let boot = vendetta_ui_common::process::boot_id();
        owner.agents.insert("agent-1".into(), gone(boot));
        owner.saved_owners = Some(true);
        assert_eq!(send(&mut owner, "unknown")["rejected"], true);
        assert!(inbox::find("unknown").unwrap().is_none());
    }

    /// Deleted while the process for its message came up, which ended before anyone could stop it.
    #[test]
    fn a_deleted_chats_start_that_ended_by_itself_leaves_no_record() {
        vendetta_projects::above::install();
        let desk = Desk::new("deleted-starting");
        (desk.instance).set_var("VENDETTA_TEST_MESSAGE_LOG_FIRST_MS", "0");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let id = past(&mut owner, "before");
        let conversation = vendetta_protocol::conversation_key("", BRIDGED, 0, "", CHAT);
        let mut run = (*owner.archives[&id]).clone();
        history::save_before_idle_stop(&run).unwrap();
        let args = json!({"id": id, "text": "go on", "request": "m"});
        owner.call("send_message", args).unwrap();
        let message = inbox::find("m").unwrap().unwrap();
        assert!(!was_deleted(&conversation, &message));
        let deleted = owner.stop_and_delete(&conversation, &[], true, false);
        deleted.unwrap().unwrap();
        // The log takes it up on a thread of its own.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !was_deleted(&conversation, &message) {
            assert!(Instant::now() < deadline, "the log has it deleted");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(history::recorded(&conversation).is_empty());

        let mut agent = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        run.boot = vendetta_protocol_rt::process::boot_id().trim().to_owned();
        run.pid = agent.id();
        run.process_start = discovery::process_start(run.pid);
        history::save_before_idle_stop(&run).unwrap();
        agent.kill().unwrap();
        agent.wait().unwrap();
        assert_eq!(history::recorded(&conversation).len(), 1);
        let started = |pid: u32| vendetta_agents::agents::master_start::Receipt {
            target: String::new(),
            server: String::new(),
            pane_pid: pid,
            pane_start: run.process_start.clone(),
        };
        delete_again(&mut owner, &conversation, &started(1));
        let left = history::recorded(&conversation).len();
        assert_eq!(left, 1, "another process ran it");
        let keys = [conversation.clone()];
        let keep = |on| {
            let kept = &vendetta_agents::agents::kept::KEPT;
            kept.update(|kept| vendetta_agents::agents::kept::set(kept, &keys, on))
                .unwrap();
        };
        keep(true);
        delete_again(&mut owner, &conversation, &started(run.pid));
        let left = history::recorded(&conversation).len();
        assert_eq!(left, 1, "its owner keeps it");
        keep(false);
        delete_again(&mut owner, &conversation, &started(run.pid));
        assert!(history::recorded(&conversation).is_empty());
        assert!(history::conversation_deleted(BRIDGED, CHAT).unwrap());
    }

    #[test]
    fn a_start_that_ended_by_itself_is_not_waited_for() {
        let entry = json!({"process_key": "first", "exited": true, "closed": false});
        let mut starts = Starts {
            after: "first".into(),
            times: 1,
            at_ms: 100_000,
        };
        let next_at =
            |starts: &Starts, now| matches!(next(starts, 1, Some(&entry), now), Next::Starts(_));
        assert!(!next_at(&starts, 110_000));
        starts = over(starts, 101_000);
        assert!(!next_at(&starts, 103_000), "not at once");
        assert!(next_at(&starts, 104_000));
    }

    #[test]
    fn an_agent_closed_since_is_not_started_again() {
        let starts = |times| Starts {
            after: "first".into(),
            times,
            at_ms: 1_000,
        };
        let entry = |process: &str, exited: bool, closed: bool| json!({"process_key": process, "exited": exited, "closed": closed});
        let tried = |starts: Starts, entry: Value, now: i64| match next(
            &starts,
            1_000,
            Some(&entry),
            now,
        ) {
            Next::Starts(started) => Some((started.after, started.times)),
            Next::Waits => None,
            Next::GivesUp => Some(("over".into(), 0)),
        };
        // The close came first: the message was sent to a closed chat.
        assert_eq!(
            tried(starts(0), entry("first", true, true), 1_000),
            Some(("first".into(), 1))
        );
        assert_eq!(tried(starts(0), entry("first", false, true), 1_000), None);
        // A run began since, by whomever, and was closed before it took the message.
        for times in 0..=TRIES {
            assert_eq!(
                tried(starts(times), entry("next", true, true), 900_000),
                None
            );
        }
        // It ended by itself: tried again at once, as nothing is on its way.
        assert_eq!(
            tried(starts(1), entry("next", true, false), 1_001),
            Some(("next".into(), 2))
        );
        assert_eq!(tried(starts(1), entry("first", true, false), 1_001), None);
        assert_eq!(
            tried(starts(TRIES), entry("next", true, false), 1_001),
            Some(("over".into(), 0))
        );
        // Deleted while its computer was off: a message starts it only if it was sent after that,
        // and once its computer kept the chat.
        for (asked, state, starts_it) in [
            (1_000, "waits", false),
            (2_000, "sent", false),
            (2_000, "refused", true),
            (999, "waits", true),
        ] {
            let mut entry = entry("first", true, true);
            entry["deletion"] = json!({"asked_ms": asked, "state": state});
            let tried = tried(starts(0), entry, 3_000);
            assert_eq!(tried.is_some(), starts_it, "{asked} {state}");
        }
    }

    #[test]
    fn a_message_to_a_past_conversation_starts_it_for_whoever_may_resume_it() {
        let desk = Desk::new("starts-owner");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        // This very process, which runs: listed as over by a listing that is old.
        let boot = vendetta_ui_common::process::boot_id().to_owned();
        let id = past(&mut owner, &boot);
        let entry = Arc::make_mut(owner.archives.get_mut(&id).unwrap());
        entry.pid = std::process::id();
        entry.process_start = discovery::process_start(entry.pid);
        let send = |control: &mut Control, request: &str| {
            let args = json!({"id": "history-1", "text": "go on", "request": request});
            control.call("send_message", args)
        };
        send(&mut owner, "runs").unwrap();
        // It waits for that agent, and starts none should someone close it afterwards.
        let runs = inbox::find("runs").unwrap().unwrap();
        assert!(runs.state == State::Waiting && runs.kept.starts.is_none());
        let mut another = desk.owner();
        past(&mut another, "before");
        another.saved_owners = Some(false);
        // The worker's own, as a team update, and one of a person it is shared with.
        let _ = send(&mut another, "workers");
        assert!(inbox::find("workers").unwrap().is_none());
        another.peer = Some(std::process::id());
        let ana = vendetta_agents::agents::prompts::Origin::of(OriginKind::Person, None);
        another.speak_for(Some(ana));
        let _ = send(&mut another, "persons");
        assert!(inbox::find("persons").unwrap().is_none());
        another.speak_for(None);
        // An agent's: it waits as its sender hears, and does not become the owner's.
        let sent = send(&mut another, "agents").unwrap();
        assert_eq!(
            (&sent["submitted"], &sent["delivery"], &sent["reason"]),
            (&json!(true), &json!("waiting"), &json!("ended")),
            "{sent}"
        );
        let kept = inbox::find("agents").unwrap().unwrap().kept;
        assert!(kept.starts.is_some() && !kept.owners);
    }

    /// The log hears from the Mod that a message was taken back, and the restart notes it: whichever
    /// is first, it waits for the new process, and one its owner cancelled goes nowhere.
    #[test]
    fn what_a_restart_took_back_waits_whoever_says_so_first() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("restart-waits");
        instance.set_var("XDG_STATE_HOME", dir.path().join("state"));
        instance.set_var("VENDETTA_TEST_LOG_ROOM", "none");
        let _entered = instance.enter();
        message_log::begin();
        message_log::start().unwrap();
        let pid = std::process::id();
        let start = discovery::process_start(pid);
        let agent = prompts::session_agent("claude", pid, "session").unwrap();
        let host =
            vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
        let control = Control::new(host);
        let key = (agent.provider.to_string(), agent.session_id.clone());
        let kept = Kept {
            origin: prompts::Origin::owner(),
            owners: true,
            command: false,
            schedule: None,
            naming: None,
            to: None,
            given_ms: None,
            cancelled: false,
            about: Vec::new(),
            starts_by: None,
            starts: None,
            files: Vec::new(),
            recordings: Vec::new(),
            after_turn: None,
            group: None,
        };
        for (request, log_first, cancelled) in [
            ("restart-first", false, false),
            ("log-first", true, false),
            ("cancelled", false, true),
            ("cancelled-log-first", true, true),
        ] {
            let message = inbox::accept(&key, request, "words", &kept).unwrap();
            Sending::kept(message, false)
                .give(&agent, &start, "")
                .unwrap();
            let given = inbox::find(request).unwrap().unwrap();
            if cancelled {
                assert!(given.cancels().unwrap());
            }
            if log_first {
                // As the log settles it, with no reason.
                assert!(given.settle(State::Waiting, None).unwrap());
            }
            let waits = waits_for_restart(&control, request).unwrap();
            assert_eq!(waits, !cancelled, "{request}");
            let now = inbox::find(request).unwrap().unwrap();
            let (state, why) = match cancelled {
                true => (State::Cancelled, None),
                false => (State::Waiting, Some(InputBlockReason::Ended)),
            };
            assert_eq!((now.state, now.reason()), (state, why), "{request}");
        }
    }

    /// What the inbox holds is asked for again under its id, so its sender hears that it waits, and
    /// its row goes on the same, whether or not its lost answer is marked as uncertain.
    #[test]
    fn a_saved_message_whose_answer_was_lost_waits_and_is_never_uncertain() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("saved-lost-answer");
        instance.set_var("XDG_STATE_HOME", dir.path().join("state"));
        instance.set_var("VENDETTA_TEST_LOG_ROOM", "none");
        instance.set_var("VENDETTA_TEST_INBOX_UNSURE_MS", "0");
        let _entered = instance.enter();
        message_log::begin();
        message_log::start().unwrap();
        let pid = std::process::id();
        let start = discovery::process_start(pid);
        let agent = prompts::session_agent("claude", pid, "session").unwrap();
        let host =
            vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
        let mut control = Control::new(host);
        let kept = json!({"origin": prompts::Origin::owner(), "owners": true, "command": false});
        let kept: Kept = serde_json::from_value(kept).unwrap();
        let lost = || anyhow::anyhow!("The agent's helper was replaced before it answered");
        let unknown = || lost().context(vendetta_protocol_rt::Uncertain("It may have it".into()));
        for (request, error) in [("plain", &lost as &dyn Fn() -> _), ("marked", &unknown)] {
            let message = inbox::accept(
                &("claude".into(), "session".into()),
                request,
                "words",
                &kept,
            )
            .unwrap();
            let mut sending = Sending::kept(message, false);
            sending.give(&agent, &start, "").unwrap();
            for tries in 1..=UNSURE_TRIES {
                let given = inbox::find(request).unwrap().unwrap();
                assert!(given.state == State::Given, "{request}");
                let noted = came_of(&control, &given, Err(error()), (sending.went(), tries > 1));
                assert!(noted.is_none(), "{request}");
                let now = inbox::find(request).unwrap().unwrap();
                let told = super::stands(&mut control, "agent", &now);
                assert!(told.submitted && !told.rejected, "{request}");
                assert_eq!(told.delivery, Some(Delivery::Waiting), "{request}");
                assert!(told.reason.is_none(), "{request}");
            }
            // As before: only the last of its tries ends it.
            let now = inbox::find(request).unwrap().unwrap();
            assert!(now.state == State::MayHaveArrived, "{request}");
        }
    }

    #[test]
    fn nothing_is_given_to_a_conversation_while_its_agent_restarts() {
        let instance = vendetta_instance::Instance::new("restart-claims");
        let _entered = instance.enter();
        let given = Claim::take("one").unwrap();
        // What is being given is waited for.
        let restart = vendetta_instance::spawn(|| Claim::of_restart("one"));
        drop(given);
        let restart = restart.join().unwrap().unwrap();
        assert!(Claim::take("one").is_none());
        assert!(Claim::take("two").is_some());
        // One that never ends keeps no agent from being restarted.
        instance.set_var("VENDETTA_TEST_INBOX_GIVES_MS", "0");
        assert!(Claim::of_restart("one").is_none());
        drop(restart);
        assert!(Claim::take("one").is_some());
    }
}
