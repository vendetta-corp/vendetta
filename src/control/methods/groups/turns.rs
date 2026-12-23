//! A group's turn on this worker's own agent: checked, recorded, submitted
//! once, and followed until the agent took it.

use super::{
    Claimed, Control, Duration, GroupTurnStart, InputBlockReason, Instant, Keeper, LANES,
    Membership, PoisonError, Resume, Standing, State, Turn, TurnStarted, Value, Why, asks,
    group_members, group_prompt, json, now_ms_i64, relay, stops, text, uploads,
};
use crate::control::methods::{Context, Result, ensure};
use vendetta_agents::agents::{limit_resume, prompts, restarts};
use vendetta_protocol::rpc::conversation::Sent;

/// How long a member started again has to take input before its turn waits for
/// the keeper's next try.
const READY: Duration = Duration::from_secs(120);
/// How long an agent at rest has to take a prompt before nobody saw it taken.
const TAKEN: Duration = Duration::from_secs(20);
/// How long after a prompt a listing may still show the agent as before it.
const SETTLED_MS: i64 = 60_000;
/// The most pictures a prompt carries itself; more go as files.
const MAX_PICTURES: usize = 10;
const MAX_PICTURES_BYTES: usize = 16 * 1024 * 1024;

/// Why a turn did not start, and what the keeper needs to know with it.
struct Refused {
    why: Why,
    resets_ms: Option<i64>,
    conversation: Option<String>,
}

impl From<Refused> for TurnStarted {
    fn from(refused: Refused) -> Self {
        Self {
            resets_ms: refused.resets_ms,
            conversation: refused.conversation,
            ..Self::refused(refused.why)
        }
    }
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

/// Why a turn is not ready to go.
enum NotReady {
    /// It does not start, and never will under its ID.
    Refused(Refused),
    /// That is not known: something could not be read.
    Unknown(anyhow::Error),
}

impl From<Refused> for NotReady {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}

impl From<Why> for NotReady {
    fn from(why: Why) -> Self {
        Self::Refused(why.into())
    }
}

impl From<InputBlockReason> for NotReady {
    fn from(reason: InputBlockReason) -> Self {
        Self::Refused(reason.into())
    }
}

/// What could not be read refuses nothing.
fn unknown(error: anyhow::Error) -> NotReady {
    NotReady::Unknown(error)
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

/// A turn's prompt, checked to be its own.
pub(super) struct Prompt<'a> {
    text: &'a str,
    /// The group's.
    title: String,
}

impl<'a> Prompt<'a> {
    pub fn of(turn: &str, text: &'a str) -> Result<Self> {
        ensure!(
            vendetta_protocol::text_ok(text, group_prompt::MAX_PROMPT),
            "A turn's prompt is 1 byte to 64 KiB of text"
        );
        let title = match group_prompt::find(text).as_slice() {
            [found] if found.turn == turn && found.at == (0..text.len()) => {
                Some(found.title.clone())
            }
            _ => None,
        };
        let title = title.context("Not the prompt of this turn")?;
        Ok(Self { text, title })
    }
}

/// Whether a listed agent is at rest, so a turn would mix with nothing:
/// idle, or with only background work of its own.
fn rests(agent: &Value) -> Result<(), Refused> {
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

impl Control {
    /// The member's agent; one that exited started again if `word` may, and
    /// waited for until it takes input.
    fn member_agent(
        &mut self,
        membership: &Membership,
        word: Option<Resume>,
    ) -> Result<Value, NotReady> {
        let Membership {
            conversation,
            process,
            ..
        } = membership;
        if let Some(agent) = self.running(conversation, process).map_err(unknown)? {
            return Ok(agent);
        }
        // Being started already, by a restart or an earlier try.
        if restarts::is_coming(conversation, false) {
            return Err(Why::Starting.into());
        }
        let entry = self
            .exited(conversation)
            .map_err(unknown)?
            .ok_or(Why::Gone)?;
        let changes = stops::Changes::new();
        self.resume_for_group(text(&entry, "id"), word)
            .map_err(unknown)??;
        let until = Instant::now() + vendetta_protocol::deadline("GROUP_READY", READY);
        loop {
            if let Ok(Some(agent)) = self.running(conversation, "")
                && agent["starting"] != true
                && self
                    .prompt_preflight(text(&agent, "id"), false, false)
                    .is_ok()
            {
                return Ok(agent);
            }
            if !changes.wait_until(until) {
                return Err(Why::Starting.into());
            }
        }
    }

    /// Everything a turn needs, checked in order, up to its record.
    fn prepare(
        &mut self,
        args: &GroupTurnStart,
        membership: &Membership,
    ) -> Result<Ready, NotReady> {
        let agent = self.member_agent(membership, args.resume)?;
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
            }
            .into());
        }
        rests(&agent)?;
        let id = text(&agent, "id").to_owned();
        let background = agent["state"] == "running";
        self.prompt_preflight(&id, background, false)?;
        let to = super::lane(&args.member);
        let files = args
            .files
            .iter()
            .map(|file| Some((file.entry, uploads::group_file(&to, &file.upload)?)))
            .collect::<Option<Vec<_>>>()
            .ok_or(Why::Files)?;
        // Just before the submit, so settling it later knows where to look.
        let (cursor, new) = self.cursor(&id).map_err(unknown)?;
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

    /// Starts one of this worker's own members' turns, whose lane the caller
    /// is in, or answers what its record says. Without its prompt it is only
    /// asked about, and never starts if it has none.
    pub(super) fn start_turn(
        &mut self,
        keeper: &Keeper,
        args: &GroupTurnStart,
        prompt: Option<Prompt>,
    ) -> Result<TurnStarted> {
        let groups = group_members::checked().map_err(anyhow::Error::msg)?;
        if let Some(turn) = groups.turn(&args.turn) {
            return turn.answered(&args.member);
        }
        let refuse = |why| group_members::refuse(args, TurnStarted::refused(why));
        let Some(prompt) = prompt else {
            return refuse(Why::Unsent);
        };
        let Some(membership) = keeper.member(&groups, &args.member, None).cloned() else {
            return refuse(Why::NotMember);
        };
        // Two groups may ask one agent: one after the other.
        let lanes = LANES.instance_value();
        let _agent = lanes.enter(format!("agent {}", membership.conversation))?;
        let ready = match self.prepare(args, &membership) {
            Ok(ready) => ready,
            Err(NotReady::Refused(refused)) => {
                return group_members::refuse(args, refused.into());
            }
            Err(NotReady::Unknown(error)) => return Err(error),
        };
        let claimed = group_members::update(|groups| {
            // It left, or its turn was stopped, while this one got ready.
            if keeper.member(groups, &args.member, None).is_none() {
                return Ok(None);
            }
            let claimed = groups.claim(Turn {
                cursor: ready.cursor.clone(),
                conversation: ready.conversation.clone(),
                process: ready.process.clone(),
                ..Turn::new(&args.turn, &args.member, State::Sending)
            })?;
            if claimed == Claimed::New {
                groups.latest(&args.turn);
            }
            Ok(Some(claimed))
        })?;
        match claimed {
            None => return refuse(Why::NotMember),
            Some(Claimed::Known(turn)) => return turn.answered(&args.member),
            Some(Claimed::New) => {}
        }
        relay::begin_group_quiet(&ready.conversation, now_ms_i64(), &args.turn);
        let mut answer = self.submit(&prompt, &ready);
        answer.standing = ready.standing;
        let state = if answer.taken {
            State::Taken
        } else if answer.rejected {
            relay::undo_group_quiet(&ready.conversation, &args.turn);
            State::Rejected
        } else {
            State::NotConfirmed
        };
        let saved = group_members::update(|groups| {
            let Some(turn) = groups.turn_mut(&args.turn) else {
                return Ok(None);
            };
            turn.state = state;
            turn.answer = Some(answer.clone());
            turn.stopping &= state != State::Rejected;
            Ok(turn.stopping.then(|| turn.clone()))
        });
        match saved {
            // A Stop that came meanwhile found it on its way.
            Ok(Some(stopping)) => {
                self.carry_out_stop(&stopping);
            }
            Ok(None) => {}
            // What became of it is known all the same.
            Err(error) => {
                eprintln!("Group turns: an answer was not saved: {error:#}");
                self.watch_stops();
            }
        }
        Ok(answer)
    }

    /// Submits a recorded turn's prompt, and waits until the agent took it.
    fn submit(&mut self, prompt: &Prompt, ready: &Ready) -> TurnStarted {
        let not_confirmed = TurnStarted {
            not_confirmed: true,
            ..TurnStarted::default()
        };
        let (pictures, files) = pictures(&ready.provider, &ready.files);
        let text = group_prompt::with_files(prompt.text, &files);
        let origin = prompts::Origin::of(prompts::OriginKind::Group, Some(prompt.title.clone()));
        self.sending_as = Some(origin.clone());
        // A harness would name it from the prompt's first lines, which are the
        // group's: Vendetta names it from the message.
        self.naming = ready
            .new
            .then(|| vendetta_harness::native::Naming::From(prompt.text.to_owned()));
        let sent = if pictures.is_empty() {
            self.call(
                "send_message",
                json!({"id": ready.id, "text": text, "require_idle": !ready.background}),
            )
        } else {
            // No picture is followed by its sender; a group's is, by its text.
            let target = self.prompt_target(&ready.id);
            let watch = target
                .as_ref()
                .and_then(|target| prompts::Watch::transcript(target, &text));
            let named = self.naming_for(&ready.id, &text);
            let sent = self.send_image(&ready.id, &pictures, &text, !ready.background);
            if sent.as_ref().is_ok_and(|sent| sent["submitted"] == true) {
                self.named(named, &ready.provider);
                self.track_prompt(
                    &mut Sent::submitted(&ready.id),
                    target.map(|target| (target, origin)),
                    &text,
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
            return TurnStarted::refused(why.why);
        }
        if self.taken(ready, &text) {
            return TurnStarted {
                taken: true,
                ..TurnStarted::default()
            };
        }
        not_confirmed
    }

    /// Whether the agent took `prompt` in time.
    fn taken(&mut self, ready: &Ready, prompt: &str) -> bool {
        let Some(prompts) = self.prompts.clone() else {
            return false;
        };
        let hash = vendetta_protocol::reference::prompt_hash(prompt);
        let until = Instant::now() + vendetta_protocol::deadline("GROUP_TAKEN", TAKEN);
        let mut conversation = ready.conversation.clone();
        loop {
            let delivery = prompts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .list_for(&conversation)
                .into_iter()
                .find(|sent| sent.text_hash == hash)
                .and_then(|sent| sent.delivery);
            match delivery {
                Some(prompts::Delivery::Read) => return true,
                Some(prompts::Delivery::Waiting) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                // Its harness names the conversation with its first prompt.
                None if conversation == ready.process => {
                    let Some(target) = self.named_with_prompt(&ready.process, until) else {
                        return false;
                    };
                    conversation.clone_from(&target.conversation_key);
                    let mut prompts = prompts.lock().unwrap_or_else(PoisonError::into_inner);
                    if !prompts.follow(&ready.process, target, prompt, now_ms_i64()) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
    }

    /// Waits until the harness of `process` named its conversation.
    fn named_with_prompt(&mut self, process: &str, until: Instant) -> Option<prompts::Target> {
        let changes = stops::Changes::new();
        loop {
            if let Ok(Some(agent)) = self.running(process, process)
                && text(&agent, "conversation_key") != process
            {
                return self.prompt_target(text(&agent, "id"));
            }
            if !changes.wait_until(until) {
                return None;
            }
        }
    }
}

/// A turn's prompt is about to go again to its restarted agent: quiet as the
/// first time. Not one that was stopped meanwhile.
pub(in crate::control::methods) fn sent_again(prompt: &str) -> Result<()> {
    let turn = prompt
        .lines()
        .next()
        .and_then(group_prompt::turn_of)
        .context("Not a group's prompt")?;
    let groups = group_members::checked().map_err(anyhow::Error::msg)?;
    let known = groups.turn(turn).context("No record of this turn")?;
    ensure!(!known.stopped, "This turn was stopped");
    let saved = group_members::update(|groups| {
        let stopped = groups.turn(turn).is_none_or(|turn| turn.stopped);
        if !stopped {
            groups.latest(turn);
        }
        Ok(stopped)
    });
    match saved {
        Ok(stopped) => ensure!(!stopped, "This turn was stopped"),
        // The worker after this one would not know it is quiet: no reason to
        // lose the prompt.
        Err(error) => eprintln!("Group turns: {error:#}"),
    }
    relay::begin_group_quiet(&known.conversation, now_ms_i64(), turn);
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Row 11: what a turn waits for, each with its own reason.
    #[test]
    fn a_member_takes_a_turn_only_at_rest() {
        let listed =
            |state: &str| json!({"conversation_key": "c1", "state": state, "updated_ms": 1});
        let with = |state: &str, field: &str, value: Value| {
            let mut agent = listed(state);
            agent[field] = value;
            agent
        };
        for (agent, why) in [
            (listed("idle"), None),
            (listed("input"), None),
            // Only work of its own in the background.
            (with("running", "background", json!({"jobs": 1})), None),
            (listed("running"), Some(Why::Working)),
            (listed("approval"), Some(Why::Approval)),
            (listed("limited"), Some(Why::LimitUnknown)),
            (
                with("limited", "limit_resets_ms", json!(5)),
                Some(Why::Limit),
            ),
            (
                with("input", "question_pending", json!(true)),
                Some(Why::Question),
            ),
            (with("idle", "starting", json!(true)), Some(Why::Starting)),
            (listed("unknown"), Some(Why::NoInput)),
        ] {
            let refused = rests(&agent).err();
            assert_eq!(refused.as_ref().map(|refused| refused.why), why, "{agent}");
            let resets_ms = refused.and_then(|refused| refused.resets_ms);
            assert_eq!(resets_ms, agent["limit_resets_ms"].as_i64());
        }
    }

    #[test]
    fn a_prompt_is_the_one_of_its_turn_and_nothing_else() {
        let first = "Vendetta group \"Plan\" (turn 7c1f09ab52e6d344).\n[7c1f09ab52e6d344 end]";
        let prompt = Prompt::of("7c1f09ab52e6d344", first);
        assert_eq!(
            prompt.map(|prompt| prompt.title).ok().as_deref(),
            Some("Plan")
        );
        assert!(Prompt::of("0000000000000000", first).is_err());
        assert!(Prompt::of("7c1f09ab52e6d344", &format!("{first}\nand more")).is_err());
        assert!(Prompt::of("7c1f09ab52e6d344", "").is_err());
    }
}
