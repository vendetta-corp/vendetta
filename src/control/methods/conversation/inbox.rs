//! Messages saved before they are given (`message_log::inbox`): taking one under its sender's
//! request, and giving each conversation's, one at a time and in their order, until its agent
//! has it. What the log says is where it goes on after any crash.

use super::prompts::{close_shown, declared_quit, deliver, owners_own};
use super::voice::{self, Unheard};
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::sync::Mutex;
use vendetta_agents::agents::{
    annotations::worker_note,
    message_log::{
        Sending, Went, attached,
        inbox::{self, Error, Kept, Message, Voice},
    },
    prompts::{Delivery, withdraw},
    stopping,
};
use vendetta_protocol::rpc::agents::EndedBy;
use vendetta_protocol::rpc::conversation::{
    Cancelled, EditPrompt, Edited, OriginKind, SendMessage, SendRefusal, Sent,
};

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
/// How many conversations are given to at once, and how many voice notes transcribed.
const GIVERS: usize = 8;
const HEARERS: usize = 2;
/// How long a voice note waits for a speech service that isn't there.
const UNSERVED: Duration = Duration::from_secs(10 * 60);
/// How often a conversation is started again for one message, and how long after a start that was
/// not seen to come to anything it is tried once more: until then it may still come.
const STARTS: u32 = 3;
const START_AGAIN: Duration = Duration::from_secs(60);
/// How long a restart is left to bring its conversation back itself.
const RESTARTS: Duration = Duration::from_secs(120);
/// How often the files of what waits are kept from expiring where its text names them.
const FRESH: Duration = Duration::from_secs(60 * 60);

/// When this worker last tried a message, and what it found.
struct Asked {
    at: Instant,
    /// Since when it is as it is.
    since: Instant,
    now: Now,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Now {
    /// Its harness has it.
    Has,
    /// Its harness has this command, which holds what comes until it ends.
    Runs,
    /// Nothing went, for a reason that may pass.
    Waits,
    Ended,
    /// Asked this often without a clear answer.
    Unsure(u32),
}

vendetta_instance::instance_local! {
    static ASKED: Mutex<HashMap<String, Asked>> = Mutex::new(HashMap::new());
}
vendetta_instance::instance_local! {
    /// The conversations given to at this moment.
    static GIVING: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
}

vendetta_instance::instance_local! {
    /// The voice notes being transcribed.
    static HEARING: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
}
vendetta_instance::instance_local! {
    /// One message is taken at a time, so two tries of one never share its files.
    static TAKING: Mutex<()> = const { Mutex::new(()) };
}

/// Whether the messages to the conversation of `entry` are saved, and start it again.
pub(in crate::control::methods) fn saves(entry: &history::Entry) -> bool {
    !entry.session_id.is_empty() && inbox::saves(&entry.provider)
}

/// Gives to one conversation: nobody else does meanwhile.
struct Claim(String);

impl Claim {
    fn take(conversation: &str) -> Option<Self> {
        let mut giving = GIVING.lock().unwrap();
        (giving.len() < GIVERS && giving.insert(conversation.to_owned()))
            .then(|| Self(conversation.to_owned()))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        GIVING.lock().unwrap().remove(&self.0);
        inbox::changed();
    }
}

fn asked(request: &str, now: Now) {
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
            Now::Waits => waited.clamp(
                soon,
                soon.max(vendetta_protocol::timer("INBOX_RARELY", RARELY)),
            ),
            Now::Ended => waited.clamp(soon, soon.max(ENDED_RARELY)),
            Now::Unsure(_) => soon * 2,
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
    inbox::changed();
}

/// Shows `message` as its row has it.
fn show(control: &Control, message: &Message) {
    if let Some(prompts) = &control.prompts {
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
fn stands(control: &Control, id: &str, message: &Message) -> Sent {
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
            .then(|| message.reason().map(SendRefusal::Blocked))
            .flatten(),
        ..Sent::submitted(id)
    }
}

fn refused(id: &str, reason: InputBlockReason) -> Sent {
    Sent {
        reason: Some(SendRefusal::Blocked(reason)),
        ..Sent::refused(id)
    }
}

/// Takes a message sent under a request, once, where its agent's are saved: it is on the disk when
/// this answers, and given at once when nothing is before it. None for one that is sent as any
/// other, whose fate the log has no part in.
pub(super) fn take(control: &mut Control, name: &str, args: &SendMessage) -> Result<Option<Sent>> {
    let Some(request) = &args.request else {
        return Ok(None);
    };
    ensure!(
        SendMessage::is_request(request),
        "A request is 1 to 64 letters, digits, \"-\" or \"_\""
    );
    let target = control.message_target(&args.id).ok();
    let saves = target
        .as_ref()
        .is_none_or(|(provider, session, ..)| !session.is_empty() && inbox::saves(provider));
    if args.require_idle || !saves {
        return Ok(None);
    }
    match inbox::find(request) {
        Ok(Some(message)) => return Ok(Some(stands(control, &args.id, &message))),
        Ok(None) => {}
        Err(Error::DiskFull) => return Ok(Some(refused(&args.id, InputBlockReason::DiskFull))),
        Err(Error::Damaged | Error::Newer(_)) => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    if let Some(origin) = &args.origin
        && !control.relays_decided_origins()
    {
        claimed_origin(origin)?;
    }
    let origin = control.prompt_origin(args.origin.clone())?;
    let text = if control.already_written() {
        args.text.clone()
    } else {
        vendetta_protocol::prompt_lines::written(&origin, &args.text)
    };
    if let Some(quit) = declared_quit(control, &args.id, &text)? {
        return Ok(Some(quit));
    }
    if !vendetta_protocol::text_ok(&text, 64 * 1024) {
        return Ok(Some(refused(&args.id, InputBlockReason::Unavailable)));
    }
    // One that ended meanwhile is started again, as one of the history is.
    let runs = match control.agents.get(&args.id) {
        Some(identity) => {
            let (pid, start) = (identity.pid, identity.start.clone());
            match control.resolve(&args.id) {
                Ok(_) => true,
                Err(_) if history::process_exited(pid, &start) => false,
                Err(error) => {
                    return Ok(Some(refused(&args.id, InputBlockReason::from_error(error))));
                }
            }
        }
        None => false,
    };
    let Some((provider, session, conversation, _)) = target else {
        return Ok(Some(refused(&args.id, InputBlockReason::Unavailable)));
    };
    let audio = match &args.recording {
        Some(recording) => {
            ensure!(
                !recording.place.is_empty() && text.contains(&recording.place),
                "The message has no place for its recording"
            );
            let audio = STANDARD.decode(&recording.audio);
            Some(audio.context("The recording is not base64")?)
        }
        None => None,
    };
    let kept = Kept {
        origin,
        owners: owners_own(control, name, args.origin.as_ref())?,
        command: text.trim_start().starts_with('/'),
        to: None,
        files: args.files.clone(),
        voice: args.recording.as_ref().map(|recording| Voice {
            place: recording.place.clone(),
            max_seconds: recording.max_seconds,
        }),
        heard: None,
        started: None,
    };
    let claim = Claim::take(&conversation);
    let accepted = {
        let _taking = TAKING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Another try of it may have been first.
        match inbox::find(request) {
            Ok(None) => attached::keep(request, &args.files, audio.as_deref())
                .map_err(Error::from)
                .and_then(|()| inbox::accept((&provider, &session), request, &text, &kept))
                .inspect_err(|_| attached::release(request)),
            Ok(Some(message)) => Ok(message),
            Err(error) => Err(error),
        }
    };
    let message = match accepted {
        Ok(message) => message,
        Err(Error::DiskFull) => return Ok(Some(refused(&args.id, InputBlockReason::DiskFull))),
        Err(error) => return Err(error.into()),
    };
    show(control, &message);
    // From here on it is saved: whatever happens, that is what its sender hears.
    let first = claim.is_some()
        && runs
        && message.state == inbox::State::Waiting
        && !message.unheard()
        && inbox::unsettled().is_ok_and(|messages| {
            let before = |other: &&Message| other.request != message.request;
            messages
                .iter()
                .take_while(before)
                .all(|other| other.conversation_key() != conversation || !unread(control, other))
        });
    if first {
        return Ok(Some(give(control, &args.id, &message, false)));
    }
    inbox::changed();
    Ok(Some(stands(control, &args.id, &message)))
}

/// Whether no later try can go another way.
fn for_good(reason: InputBlockReason) -> bool {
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
    )
}

/// Gives `message` to the agent `id` through the same checks and ways as any message, `again` under
/// the id it was last given under, and notes what came of it.
fn give(control: &mut Control, id: &str, message: &Message, again: bool) -> Sent {
    if let Err(error) = attached::put_back(&message.request, &message.kept.files) {
        eprintln!("Waiting messages: a message's files are not in place: {error}");
        asked(&message.request, Now::Waits);
        return stands(control, id, message);
    }
    let mut sending = Sending::kept(message.clone(), again);
    let arguments = json!({"id": id, "text": message.text, "require_idle": false});
    let before = (
        control.sending_as.replace(message.kept.origin.clone()),
        std::mem::replace(&mut control.as_written, true),
        control.saved_owners.replace(message.kept.owners),
    );
    let sent = deliver(control, "send_message", arguments, &mut sending)
        .and_then(|sent| Ok(serde_json::from_value::<Sent>(sent)?));
    (control.sending_as, control.as_written, control.saved_owners) = before;
    let went = sending.went();
    drop(sending);
    // Its panel in the terminal would hold the owner's next message until someone closed it there.
    if again && message.kept.command && unread(control, message) && owner_waits_behind(message) {
        close_shown(control, id);
    }
    let now = match inbox::find(&message.request) {
        Ok(Some(now)) => now,
        // Its row has it as given: asked for again once it can be read.
        _ => message.clone(),
    };
    let noted = came_of(control, &now, sent, (went, again));
    if let Ok(Some(now)) = inbox::find(&message.request) {
        show(control, &now);
        return noted.unwrap_or_else(|| stands(control, id, &now));
    }
    noted.unwrap_or_else(|| stands(control, id, &now))
}

/// Whether another message of the owner's waits for the conversation of `message`.
fn owner_waits_behind(message: &Message) -> bool {
    inbox::unsettled().is_ok_and(|messages| {
        messages.iter().any(|other| {
            other.request != message.request
                && other.kept.owners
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
    let reason = match &error {
        Ok(sent) => match &sent.reason {
            Some(SendRefusal::Blocked(reason)) => Some(*reason),
            _ => None,
        },
        Err(error) => error.downcast_ref().copied(),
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
            asked(request, Now::Waits);
        }
        return None;
    }
    if let Ok(sent) = error
        && reason.is_none_or(for_good)
    {
        let why = reason.map(inbox::code);
        settled(message.settle(State::Refused, why.as_deref().or(Some("refused"))));
        return Some(sent);
    }
    asked(request, Now::Waits);
    settled(message.wait(told));
    None
}

/// One more try no answer came to: past the last, it is told as one that may have arrived, and
/// never sent again.
fn unsure(message: &Message) {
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
            let mut fresh: Option<Instant> = None;
            loop {
                heartbeat.beat();
                let rests = pass(&tmux_socket, scans.as_ref(), &mut shown);
                if fresh.is_none_or(|at| at.elapsed() >= FRESH) && keep_files() {
                    fresh = Some(Instant::now());
                }
                inbox::rest(rests.max(Duration::from_millis(20)));
            }
        })?;
    Ok(())
}

/// Keeps the files of what waits where its text names them, and drops those nothing waits with;
/// whether it could look.
fn keep_files() -> bool {
    let Ok(messages) = inbox::unsettled() else {
        return false;
    };
    for message in &messages {
        if let Err(error) = attached::put_back(&message.request, &message.kept.files) {
            eprintln!("Waiting messages: a message's files are not in place: {error}");
        }
    }
    let open = messages.iter().map(|message| message.request.as_str());
    attached::sweep(&open.collect());
    true
}

/// Starts to give each conversation the first of its messages that waits, when it is time; until
/// when there is nothing to do. Each voice note is transcribed at once, whatever waits before it.
fn pass(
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
        for message in &messages {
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
    let mut rests = LOOKS;
    let mut seen = HashSet::new();
    for message in messages {
        let conversation = message.conversation_key();
        if message.unheard() {
            seen.insert(conversation);
            rests = rests.min(start_hearing(&message));
            continue;
        }
        if seen.contains(&conversation) || message.state == inbox::State::Given && !unread(&message)
        {
            continue;
        }
        seen.insert(conversation.clone());
        // What became of it with its process is read from its transcript.
        if message.state == inbox::State::Given && !message.its_process_runs() {
            continue;
        }
        let due = ASKED
            .lock()
            .unwrap()
            .get(&message.request)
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
    // Whatever follows, it is not tried again at once.
    let before = ASKED.lock().unwrap().get(request).map(|asked| asked.now);
    asked(request, before.unwrap_or(Now::Waits));
    let Ok(terminals) = vendetta_agents::terminals::terminal::open(Some(tmux_socket.to_owned()))
    else {
        return;
    };
    let mut control = Control::opened(
        terminals,
        vendetta_agents::agents::handle::Open {
            local_only: true,
            scans,
            ..Default::default()
        },
    );
    let id = match control.live_agent(&claim.0) {
        Ok(Some((id, _))) => id,
        Ok(None) => {
            asked(request, Now::Ended);
            if !again && message.wait(InputBlockReason::Ended).unwrap_or(false) {
                start_again(&mut control, &claim.0, request);
                if let Ok(Some(now)) = inbox::find(request) {
                    show(&control, &now);
                }
            }
            return;
        }
        // Whether it runs is not known.
        Err(_) => return,
    };
    let sent = give(&mut control, &id, &message, again);
    // Its sender heard that it waits: what only the receipt says is told in the chat.
    if let Some(output) = &sent.output {
        worker_note(&claim.0, output);
    }
    if sent.rejected {
        let why = match (&sent.message, &sent.reason) {
            (Some(message), _) => message.clone(),
            (None, Some(SendRefusal::Blocked(reason))) => reason.message().to_owned(),
            (None, Some(SendRefusal::Other(why))) => why.clone(),
            (None, None) => "refused".into(),
        };
        worker_note(
            &claim.0,
            &format!("A message that waited was not sent: {why}"),
        );
    }
}

/// Starts the conversation of the message under `request` again, which goes there once it runs. That
/// it is about to is in the message's row first, so a crash in between never starts it twice at
/// once.
fn start_again(control: &mut Control, conversation: &str, request: &str) {
    let Ok(Some(message)) = inbox::find(request) else {
        return;
    };
    let refuse = |why: &str| {
        if message
            .settle(inbox::State::Refused, Some("not_started"))
            .unwrap_or(false)
        {
            worker_note(
                conversation,
                &format!("A message was not sent, as its agent could not be started again: {why}"),
            );
        }
    };
    let entries = match control.call("list_history", json!({"conversation_key": conversation})) {
        Ok(listed) => listed["entries"].as_array().cloned().unwrap_or_default(),
        Err(_) => return,
    };
    let mut entries = entries
        .iter()
        .filter(|entry| entry["conversation_key"] == conversation);
    let Some(entry) = entries.next() else {
        return refuse("its conversation is no longer in the history");
    };
    // Its process is still ending, or runs and the scan did not name it.
    if entry["exited"] != true || entries.next().is_some() {
        return;
    }
    let process = entry["process_key"].as_str().unwrap_or_default();
    let ended_for = ASKED
        .lock()
        .unwrap()
        .get(request)
        .map_or(Duration::ZERO, |asked| asked.since.elapsed());
    if stopping::ended(process) == Some(EndedBy::Restarted) && ended_for < RESTARTS {
        return;
    }
    let now = chrono::Utc::now().timestamp_millis();
    let (times, last_ms) = message.kept.started.unwrap_or_default();
    let again = vendetta_protocol::timer("INBOX_START_AGAIN", START_AGAIN);
    if times > 0 && u128::try_from(now - last_ms).is_ok_and(|since| since < again.as_millis()) {
        return;
    }
    if times >= STARTS {
        return refuse("it ended each time before it took the message");
    }
    let noted = |started: Option<(u32, i64)>| {
        let kept = Kept {
            started,
            ..message.kept.clone()
        };
        message.change(&message.text, &kept)
    };
    if !matches!(noted(Some((times + 1, now))), Ok(Some(_))) {
        return;
    }
    let id = entry["id"].as_str().unwrap_or_default().to_owned();
    let before = control.saved_owners.replace(message.kept.owners);
    let started = control.call("resume_agent", json!({"id": id}));
    control.saved_owners = before;
    let Err(error) = started else {
        return;
    };
    eprintln!("Waiting messages: a conversation was not started again: {error:#}");
    // Whether it started is not known: it may still be seen to run.
    if control.resumed.contains(&id) {
        return;
    }
    if error.to_string().contains("already running") {
        let _ = noted(message.kept.started);
        return;
    }
    refuse(&format!("{error:#}"));
}

/// Starts to transcribe the voice note of `message`, when it is time; until when there is nothing to
/// do.
fn start_hearing(message: &Message) -> Duration {
    let due = ASKED
        .lock()
        .unwrap()
        .get(&message.request)
        .map_or(Duration::ZERO, Asked::rests);
    if !due.is_zero() {
        return due;
    }
    {
        let mut hearing = HEARING.lock().unwrap();
        if hearing.len() >= HEARERS || !hearing.insert(message.request.clone()) {
            // Who ends says so.
            return LOOKS;
        }
    }
    let message = message.clone();
    let request = message.request.clone();
    let spawned = vendetta_instance::Builder::new()
        .name("inbox-hear".into())
        .spawn(move || {
            hear(&message);
            HEARING.lock().unwrap().remove(&message.request);
            inbox::changed();
        });
    if let Err(error) = spawned {
        eprintln!("Waiting messages: {error}");
        HEARING.lock().unwrap().remove(&request);
        return AGAIN;
    }
    LOOKS
}

/// Puts what the voice note of `message` says in its place in the text.
fn hear(message: &Message) {
    let Some(voice) = &message.kept.voice else {
        return;
    };
    let heard = attached::voice(&message.request)
        .map_err(|error| Unheard::Failed(format!("the recording could not be read: {error}")))
        .and_then(|audio| voice::transcribe(&audio, voice.max_seconds));
    let failed = match heard {
        Ok(heard) => {
            let text = message.text.replace(&voice.place, &heard.text);
            let kept = Kept {
                voice: None,
                heard: Some(heard),
                ..message.kept.clone()
            };
            if vendetta_protocol::text_ok(&text, 64 * 1024) {
                match message.change(&text, &kept) {
                    Ok(Some(now)) => {
                        let _ = now.settle(inbox::State::Waiting, None);
                        ASKED.lock().unwrap().remove(&message.request);
                        show_row(&message.request);
                        return;
                    }
                    // Taken back meanwhile.
                    Ok(None) => return,
                    Err(error) => {
                        eprintln!("Waiting messages: a transcript could not be saved: {error}");
                        asked(&message.request, Now::Waits);
                        return;
                    }
                }
            }
            "it is too long for one message".to_owned()
        }
        Err(Unheard::Later) => {
            asked(&message.request, Now::Waits);
            let waited = ASKED
                .lock()
                .unwrap()
                .get(&message.request)
                .map_or(Duration::ZERO, |asked| asked.since.elapsed());
            if waited < UNSERVED {
                return;
            }
            "the speech service did not answer".to_owned()
        }
        Err(Unheard::Failed(why)) => why,
    };
    if message
        .settle(inbox::State::Refused, Some("not_transcribed"))
        .unwrap_or(false)
    {
        show_row(&message.request);
        worker_note(
            &message.conversation_key(),
            &format!(
                "Transcribing your voice note failed: {failed}. Check the configured transcription service, then send the voice note again. Nothing was sent."
            ),
        );
    }
}

/// Shows the message under `request` as its row has it, off any call.
fn show_row(request: &str) {
    if let (Some(prompts), Ok(Some(message))) = (
        vendetta_agents::agents::prompts::installed(),
        inbox::find(request),
    ) {
        let now = chrono::Utc::now().timestamp_millis();
        prompts.lock().unwrap().keep(&message, now);
    }
}

/// Takes back a message of the inbox; none for a prompt that is none.
pub(super) fn cancel(control: &Control, prompt: &str) -> Result<Option<Cancelled>> {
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
        let Some(message) = inbox::find(prompt)? else {
            return Ok(None);
        };
        let taken_back = match message.state {
            State::Waiting => message.settle(State::Cancelled, None)?,
            State::Given => {
                let (Some(target), Some(command)) = (message.target(), &message.attempt) else {
                    return answer(Some("unknown"));
                };
                if !unread(control, &message) {
                    return answer(Some("read"));
                }
                if !message.its_process_runs() {
                    return answer(Some("gone"));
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
            State::MayHaveArrived => return answer(Some("unknown")),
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
    match inbox::edit(&args.prompt, &text)? {
        Some(edited) => {
            show(control, &edited);
            answer(true)
        }
        None => answer(false),
    }
}

/// Has a message a restart withdrew from its agent wait for the one that comes.
pub(in crate::control::methods) fn waits_for_restart(control: &Control, request: &str) {
    if let Ok(Some(message)) = inbox::find(request)
        && message.state == inbox::State::Given
        && message.wait(InputBlockReason::Ended).is_ok()
        && let Ok(Some(now)) = inbox::find(request)
    {
        asked(request, Now::Ended);
        show(control, &now);
    }
}

/// Drops what still waits for a conversation its owner stopped, sent before `asked_ms`: what came
/// after the stop starts it again.
pub(in crate::control::methods) fn stopped(control: &Control, conversation: &str, asked_ms: i64) {
    let Ok(messages) = inbox::unsettled() else {
        return;
    };
    for message in messages {
        if message.state == inbox::State::Waiting
            && message.at_ms <= asked_ms
            && message.conversation_key() == conversation
        {
            let _ = message.settle(inbox::State::Cancelled, Some("stopped"));
            if let Ok(Some(now)) = inbox::find(&message.request) {
                show(control, &now);
            }
        }
    }
}
