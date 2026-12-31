//! Prompt delivery, model/effort switching, interrupts, prompt tracking, and caller identity.

use super::super::*;
use std::cell::Cell;
use vendetta_agents::agents::message_log::{Sending, Went};
use vendetta_agents::agents::prompts::NotWithdrawn;
use vendetta_harness::wire::Took;
use vendetta_protocol::rpc::control::{
    AgentPlace, Caller, CallerIdentity, Flagged, NotifyReply, WorkTree,
};
use vendetta_protocol::rpc::conversation::{
    CancelPrompt, Cancelled, ChoiceApplied, ChoiceSet, InterruptAgent, Interrupted, RecordPrompt,
    Recorded, Refused, SendMessage, SendRefusal, Sent, SetAgentChoice,
};

/// Without its words a message goes nowhere.
pub(in crate::control::methods) const NOT_HEARD: &str =
    "Recordings are not taken for this message: transcribe them first";

pub(in crate::control::methods) const PLAN_OFF: &str = "owner_only: /plan off is the owner's to send: only they end an agent's planning. Nothing was sent.";

/// `send_message`: from the owner (their terminal, the app, Telegram,
/// Discord), a read-only panel holding a Mod-bridged agent's terminal is
/// closed with Esc and the message sent then, its receipt naming the panel;
/// and to an agent stopped with Escape there, it is entered at its prompt,
/// which only the owner's input goes on from.
/// It is saved first where its agent's are.
pub(super) fn send_message(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: SendMessage = serde_json::from_value(arguments.clone())?;
    if let Some(given) = args.given {
        return give_under(control, name, arguments, given);
    }
    if let Some(sent) = super::inbox::take(control, name, &args)? {
        return Ok(serde_json::to_value(sent)?);
    }
    ensure!(!args.after_turn, super::queue::NO_LOG);
    ensure!(args.recordings.is_empty(), NOT_HEARD);
    if let Ok((conversation, _)) = control.identity_keys(&args.id) {
        vendetta_agents::agents::homes::ensure_here(&conversation)?;
    }
    // However often it is given here, or tried again under its sender's id, it is one message.
    let mut message = Sending::of(args.request);
    let mut sent = deliver(control, name, arguments, &mut message)?;
    if let Some(row) = message.row() {
        sent["row"] = serde_json::to_value(row)?;
    }
    let reason = serde_json::from_value::<Option<InputBlockReason>>(sent["reason"].clone());
    if sent["rejected"] == true && matches!(reason, Ok(Some(reason)) if reason.may_pass()) {
        message.waits();
    }
    Ok(sent)
}

/// Gives a message its host has in its log, under the id it has there: one that comes again under
/// it is not run twice, and is answered as it stands. An error says that this is not known.
fn give_under(control: &mut Control, name: &str, arguments: Value, given: String) -> Result<Value> {
    ensure!(
        control.is_sandbox_link()
            && vendetta_base::settings::sandboxes::inside()
            && SendMessage::is_given(&given),
        "Only a sandbox's host gives a message under an id"
    );
    let args: SendMessage = serde_json::from_value(arguments.clone())?;
    if control
        .identity_keys(&args.id)
        .is_ok_and(|(_, process)| super::inbox::is_stopping(&process))
    {
        return Ok(serde_json::to_value(Sent {
            reason: Some(SendRefusal::Blocked(InputBlockReason::Ended)),
            ..Sent::refused(&args.id)
        })?);
    }
    let mut message = Sending::under(given.clone());
    // A new manager's brief names it by its request alone, and is noted here, where its team is.
    let brief = args
        .origin
        .clone()
        .filter(|origin| *origin == vendetta_protocol::prompt_lines::Own::ManagerBrief.origin());
    let naming = brief.as_ref().map(|_| {
        let request = vendetta_agents::agents::teams::request_in(&args.text);
        super::super::handoff::naming_of(request)
    });
    let before = (
        control.given_as.replace(given),
        std::mem::replace(&mut control.naming, naming),
    );
    let sent = deliver(control, name, arguments, &mut message);
    (control.given_as, control.naming) = before;
    let went = message.went();
    if let Some(origin) = brief.filter(|_| went == Went::Yes) {
        control.note_briefed(&args.id, &origin, &args.text);
    }
    let mut sent = match sent {
        Err(error) if went != Went::Yes => {
            let mut sent = Sent::refused(&args.id);
            sent.reason = Some(match error.downcast_ref::<InputBlockReason>() {
                Some(reason) => SendRefusal::Blocked(*reason),
                None => SendRefusal::Blocked(InputBlockReason::NativeInspection),
            });
            serde_json::to_value(sent)?
        }
        sent => sent?,
    };
    if went == Went::Refused {
        sent["asked"] = true.into();
    }
    let command = args.text.trim_start().starts_with('/') && sent["submitted"] == true;
    if args.owner_waits
        && (command || sent["reason"] == serde_json::json!(InputBlockReason::TerminalPrompt))
    {
        close_shown(control, &args.id);
    }
    Ok(sent)
}

/// Gives a message to its agent, now or not at all.
pub(super) fn deliver(
    control: &mut Control,
    name: &str,
    arguments: Value,
    message: &mut Sending,
) -> Result<Value> {
    let mut typing_lock = None;
    let mut sent = send_once(control, name, arguments.clone(), &mut typing_lock, message)?;
    let refused =
        |sent: &Value, reason: InputBlockReason| sent["reason"] == serde_json::json!(reason);
    if refused(&sent, InputBlockReason::TerminalPrompt)
        && match control.saved_owners {
            Some(owners) => owners,
            None => control.is_owner()? && control.require_owner_decision(name).is_ok(),
        }
        && let Some((pane, agent, start)) = typed_target(control, &arguments)
        && let Some(panel) = vendetta_agents::agents::dialogs::close_panel(
            &agent,
            &start,
            pane.as_ref(),
            &*control.terminals,
            Some(&mut typing_lock),
        )?
    {
        // The panel of the command itself: it ran, and does not run again.
        if message.opened_dialog() {
            let id = arguments["id"].as_str().unwrap_or_default();
            return Ok(serde_json::to_value(Sent::submitted(id))?);
        }
        sent = send_once(control, name, arguments.clone(), &mut typing_lock, message)?;
        sent["closed_panel"] = serde_json::json!(panel);
    }
    if refused(&sent, InputBlockReason::Stopped) {
        let args = serde_json::from_value(arguments)?;
        if let Some(entered) = enter_stopped(control, name, args, &mut typing_lock, message)? {
            return Ok(entered);
        }
    }
    Ok(sent)
}

/// Closes the panel that only shows, if one holds the terminal of the agent `id`.
pub(super) fn close_shown(control: &mut Control, id: &str) {
    let Some((pane, agent, start)) = typed_target(control, &serde_json::json!({"id": id})) else {
        return;
    };
    let closed = vendetta_agents::agents::dialogs::close_panel(
        &agent,
        &start,
        pane.as_ref(),
        &*control.terminals,
        Some(&mut None),
    );
    if let Err(error) = closed {
        eprintln!("Waiting messages: a panel in the terminal was not closed: {error}");
    }
}

/// The agent a call names, its pane and process start, when it can be typed to.
fn typed_target(control: &mut Control, arguments: &Value) -> Option<(Option<Pane>, Agent, String)> {
    let id = arguments["id"].as_str()?;
    let (pane, agent) = control.controllable(id).ok()?;
    let start = control.agents.get(id)?.start.clone();
    Some((pane, agent, start))
}

/// Whether the owner wrote this message themselves: never an agent, a
/// schedule, a person a chat is shared with, a plugin or this worker. One
/// another worker or a sandbox's host relays says whose it is.
pub(in crate::control::methods) fn owners_own(
    control: &mut Control,
    name: &str,
    claimed: Option<&vendetta_agents::agents::prompts::Origin>,
) -> Result<bool> {
    if let Some(owners) = control.saved_owners {
        return Ok(owners);
    }
    Ok(!control.worker_caller()
        && (claimed.is_some() || !control.relays_decided_origins())
        && (!control.is_coordinator_link() || control.is_linked_owner())
        && control.is_owner()?
        && control.require_owner_decision(name).is_ok()
        && control.prompt_origin(claimed.cloned())?.kind
            == vendetta_agents::agents::prompts::OriginKind::Owner)
}

/// The owner's message to an agent stopped with Escape, entered at its prompt
/// in the terminal; `None` for anyone else's, or when it could not be typed.
fn enter_stopped(
    control: &mut Control,
    name: &str,
    mut args: SendMessage,
    typing_lock: &mut Option<vendetta_agents::agents::screen_input::TypingLock>,
    message: &mut Sending,
) -> Result<Option<Value>> {
    use vendetta_agents::agents::prompts::{Delivery, Watch};
    if !owners_own(control, name, args.origin.as_ref())? {
        return Ok(None);
    }
    let origin = control.prompt_origin(args.origin.clone())?;
    if !control.already_written() {
        args.text = vendetta_protocol::prompt_lines::written(&origin, &args.text);
    }
    message.from(&origin);
    let Some((pane, agent, start)) = typed_target(control, &serde_json::json!({"id": args.id}))
    else {
        return Ok(None);
    };
    let entered = vendetta_agents::agents::after_escape::enter(
        &agent,
        &start,
        pane.as_ref(),
        &*control.terminals,
        typing_lock,
        &args.text,
        message,
    );
    let (command, delivery) = match entered {
        Ok(entered) => entered,
        // Another types there now: the message waits as for any other.
        Err(InputBlockReason::Busy) => {
            return Ok(Some(serde_json::to_value(Sent {
                reason: Some(SendRefusal::Blocked(InputBlockReason::Busy)),
                ..Sent::refused(&args.id)
            })?));
        }
        Err(_) => return Ok(None),
    };
    control.prompted(&args.id, None);
    let mut receipt = Sent::submitted(&args.id);
    if !args.text.trim_start().starts_with('/') || delivery == Delivery::Waiting {
        let tracked = control
            .prompt_target(&args.id)
            .map(|target| (target, origin));
        let watch = Some(Watch::Bridge { command });
        control.track_prompt(&mut receipt, tracked, &args.text, delivery, watch);
    }
    Ok(Some(serde_json::to_value(receipt)?))
}

fn send_once(
    control: &mut Control,
    name: &str,
    arguments: Value,
    typing_lock: &mut Option<vendetta_agents::agents::screen_input::TypingLock>,
    message: &mut Sending,
) -> Result<Value> {
    let mut args: SendMessage = serde_json::from_value(arguments)?;
    if let Some(origin) = &args.origin
        && !control.relays_decided_origins()
    {
        claimed_origin(origin)?;
    }
    let origin = control.prompt_origin(args.origin.clone())?;
    if !control.already_written() {
        args.text = vendetta_protocol::prompt_lines::written(&origin, &args.text);
    }
    message.from(&origin);
    // One saved for it before it had no terminal, too: who wrote it is known still.
    if vendetta_protocol::prompt_lines::ends_planning(&args.text)
        && control.resolve(&args.id)?.1.headless
        && !owners_own(control, name, args.origin.as_ref())?
    {
        return Ok(serde_json::to_value(Sent {
            reason: Some(SendRefusal::Blocked(InputBlockReason::TerminalOnly)),
            message: Some(PLAN_OFF.into()),
            ..Sent::refused(&args.id)
        })?);
    }
    let valid_text = vendetta_protocol::text_ok(
        &args.text,
        vendetta_agents::agents::message_log::inbox::MAX_TEXT,
    );
    let ready = if valid_text {
        control.typing_preflight(
            &args.id,
            !args.require_idle,
            args.text.trim_start().starts_with('/'),
            typing_lock,
        )
    } else {
        Err(InputBlockReason::Unavailable)
    };
    // All checks above are read-only. Unlike a failure after submit
    // starts, their rejection cannot leave uncertain terminal input.
    let target = match ready {
        Ok(target) => target,
        Err(reason) => {
            return Ok(serde_json::to_value(Sent {
                reason: Some(SendRefusal::Blocked(reason)),
                ..Sent::refused(&args.id)
            })?);
        }
    };
    let (pane, agent) = control.resolve(&args.id)?;
    let slash = args.text.trim_start().starts_with('/');
    let named = (!slash)
        .then(|| control.naming_for(&args.id, &args.text))
        .flatten();
    // Slash commands run as typed and have no read to wait for, unless a Mod
    // holds one behind its turn (below). A transcript watch starts before the
    // prompt can reach it.
    let tracked = control.prompt_target(&args.id);
    let watch = tracked
        .as_ref()
        .filter(|_| !slash)
        .and_then(|target| vendetta_agents::agents::prompts::Watch::transcript(target, &args.text));
    let proof = tracked.as_ref().filter(|_| !slash).and_then(|target| {
        vendetta_agents::agents::prompts::Proof::of(target, &args.text, watch.as_ref())
    });
    let tracked = tracked
        .filter(|_| control.prompts.is_some() || args.origin.is_some())
        .map(|target| (target, origin));
    let Some(target) = target else {
        let start = &control
            .agents
            .get(&args.id)
            .context("Agent identity unavailable")?
            .start;
        return match vendetta_agents::agents::interactive::send_text(
            &agent,
            start,
            &args.text,
            args.require_idle,
            named.as_ref().map(|named| &named.naming),
            message,
        ) {
            Ok(submitted) => {
                control.prompted(&args.id, control.schedule_sent(&args).as_deref());
                control.named(named, &agent.provider);
                let mut receipt = Sent::submitted(&args.id);
                // A command its bridge answered itself: its reply is this.
                if let Some(output) = submitted.output {
                    receipt.completed = Some(true);
                    receipt.output = Some(output);
                }
                match submitted.prompt {
                    // A slash command the Mod holds behind its turn waits as a prompt does.
                    Some((command, delivery))
                        if !slash
                            || delivery == vendetta_agents::agents::prompts::Delivery::Waiting =>
                    {
                        control.track_prompt(
                            &mut receipt,
                            tracked,
                            &args.text,
                            delivery,
                            Some(vendetta_agents::agents::prompts::Watch::Bridge { command }),
                        )
                    }
                    Some(_) => {}
                    None if slash => {}
                    None => control.track_prompt(
                        &mut receipt,
                        tracked,
                        &args.text,
                        vendetta_agents::agents::prompts::Delivery::Waiting,
                        watch,
                    ),
                }
                Ok(serde_json::to_value(receipt)?)
            }
            Err(error) if vendetta_agents::agents::interactive::rejected(&error) => {
                Ok(serde_json::to_value(Sent {
                    reason: Some(SendRefusal::Blocked(InputBlockReason::NativeInspection)),
                    ..Sent::refused(&args.id)
                })?)
            }
            // A command that opens a panel only its terminal shows: never run.
            Err(error) if error.is::<vendetta_agents::agents::interactive::TerminalOnly>() => {
                Ok(serde_json::to_value(Sent {
                    reason: Some(SendRefusal::Blocked(InputBlockReason::TerminalOnly)),
                    message: Some(error.to_string()),
                    ..Sent::refused(&args.id)
                })?)
            }
            // A slash command whose dialog waits in the terminal, text there
            // that the message would take off the screen, or Escape
            // pressed there.
            Err(error) => match error.downcast_ref::<InputBlockReason>() {
                Some(
                    reason @ (InputBlockReason::TerminalPrompt
                    | InputBlockReason::TerminalDraft
                    | InputBlockReason::Stopped),
                ) => Ok(serde_json::to_value(Sent {
                    reason: Some(SendRefusal::Blocked(*reason)),
                    message: Some(reason.message().into()),
                    ..Sent::refused(&args.id)
                })?),
                _ if vendetta_agents::agents::interactive::never_went(&error) => Err(error),
                // Written, and no answer says that it was not taken.
                _ => Err(error.context(vendetta_protocol_rt::Uncertain(
                    "The agent may have the message".into(),
                ))),
            },
        };
    };
    let Some(runs) = still_shown(&agent, &*control.terminals) else {
        return Ok(serde_json::to_value(Sent {
            reason: Some(SendRefusal::Blocked(InputBlockReason::ConversationUnknown)),
            ..Sent::refused(&args.id)
        })?);
    };
    // One a shared server runs gets its prompt there, wherever its terminal
    // goes meanwhile; what only the terminal runs is typed.
    let took = match &runs {
        discovery::Runs::Itself => Took::Typed { switches: false },
        discovery::Runs::Shared { server, session_id } => {
            // A command or `!` line is no message.
            let is_message = !args.text.trim_start().starts_with(['/', '!']);
            let names = vendetta_agents::agents::harness::of(&agent).names_messages;
            let name = (is_message && names)
                .then(|| message.name(&agent, &args.text))
                .flatten();
            let id = name.as_ref().map(|name| &*name.id);
            let took =
                discovery::prompt(agent.provider.as_str(), server, session_id, &args.text, id);
            // Noted only once it has it, or may: what is typed instead is stored with no name.
            let has_it = match &took {
                Ok(took) => *took == Took::Taken,
                Err(error) => vendetta_protocol_rt::uncertain(error),
            };
            if let Some(name) = name.filter(|_| has_it) {
                let start = control.agents.get(&args.id).map(|known| &*known.start);
                message.note(&agent, start.unwrap_or_default(), &args.text, name);
            }
            match took {
                // Its plugin was not reached, so the server was told nothing.
                Err(error)
                    if vendetta_harness::rpc::unavailable(&error)
                        && !vendetta_protocol_rt::uncertain(&error) =>
                {
                    return Ok(serde_json::to_value(Sent {
                        reason: Some(SendRefusal::Blocked(InputBlockReason::HarnessUnavailable)),
                        ..Sent::refused(&args.id)
                    })?);
                }
                took => took?,
            }
        }
    };
    let switches = match took {
        Took::Taken => None,
        Took::Typed { switches } => Some(switches),
        Took::Refused(why) => {
            return Ok(serde_json::to_value(Sent {
                reason: Some(SendRefusal::Blocked(InputBlockReason::Unavailable)),
                message: Some(why),
                ..Sent::refused(&args.id)
            })?);
        }
    };
    if let Some(switches) = switches {
        // Noted first: its record may be read as soon as it is typed. A `!` line is no message.
        if vendetta_agents::agents::harness::of(&agent).matches_messages
            && !args.text.trim_start().starts_with('!')
            && let Some(listed) = control.agents.get(&args.id)
        {
            message.give(&agent, &listed.start, &args.text)?;
        }
        // A harness that shows where typed text went confirms it was taken.
        match submit_guarded(
            &agent,
            pane.as_ref(),
            &*control.terminals,
            &*target,
            (&args.text, proof.as_ref()),
            typing_lock.as_ref(),
            (&runs, switches),
        ) {
            Err(reason) => {
                message.refused();
                return Ok(serde_json::to_value(Sent {
                    reason: Some(SendRefusal::Blocked(reason)),
                    ..Sent::refused(&args.id)
                })?);
            }
            Ok(result) => result?,
        }
    }
    control.prompted(&args.id, control.schedule_sent(&args).as_deref());
    control.named(named, &agent.provider);
    let mut receipt = Sent::submitted(&args.id);
    if !slash {
        control.track_prompt(
            &mut receipt,
            tracked,
            &args.text,
            vendetta_agents::agents::prompts::Delivery::Waiting,
            watch,
        );
    }
    Ok(serde_json::to_value(receipt)?)
}

/// Where the conversation `agent` is listed with runs, while its terminal
/// still shows it: one whose terminals share a server may have been switched
/// to another since the last scan.
fn still_shown(
    agent: &Agent,
    host: &dyn vendetta_agents::terminals::terminal::Terminal,
) -> Option<discovery::Runs> {
    discovery::still_shows(agent.provider.as_str(), agent.pid, host, &agent.session_id)
}

/// How long a terminal may take to take what was typed, and then to say which
/// conversation it shows. `VENDETTA_TEST_TAKEN_MS` in a test.
const DRAWN: Duration = Duration::from_secs(3);
const NAMED: Duration = Duration::from_secs(2);
const LOOKS: Duration = Duration::from_millis(50);
/// How long a turn stopped over a draft may take to end, how often it is
/// looked at, a scan each, and how many looks in a row it stays ended while
/// something waited behind it. `VENDETTA_TEST_STOPPED_MS` in a test.
const STOPPED: Duration = Duration::from_secs(5);
const STOP_LOOKS: Duration = Duration::from_millis(250);
const SETTLED: u32 = 6;
/// How long an empty prompt is looked for: one being drawn may not show as one.
const EMPTY: Duration = Duration::from_millis(300);
/// How long after the paste its Enter may still go: a harness holds most of its
/// questions back a moment from someone typing (Codex, for a second). An MCP
/// server's form is not, so one that opens between the last look and the Enter
/// is told as [`MET`]. `VENDETTA_TEST_ENTERED_MS` in a test.
const ENTERED: Duration = Duration::from_millis(900);

/// Types `text` into the agent's terminal, whose conversation `runs` there, and
/// which `switches` to another when `text` tells it to. Refuses without typing
/// while something else holds the terminal. For a harness that tells what has
/// its terminal's keys, see [`submit_seen`]. For another, captures `before`,
/// refuses `Busy` without typing if `typing_lock` was preempted by an owner
/// Stop right before `target.submit`, marks the active paste across
/// `target.submit`, and confirms the typed input, by its transcript (`proof`)
/// where the screen shows no sign of it.
pub(in crate::control::methods) fn submit_guarded(
    agent: &Agent,
    pane: Option<&vendetta_agents::terminals::terminal::Pane>,
    host: &dyn vendetta_agents::terminals::terminal::Terminal,
    target: &dyn vendetta_agents::terminals::terminal::Input,
    (text, proof): (&str, Option<&vendetta_agents::agents::prompts::Proof>),
    typing_lock: Option<&vendetta_agents::agents::screen_input::TypingLock>,
    (runs, switches): (&discovery::Runs, bool),
) -> std::result::Result<Result<()>, InputBlockReason> {
    use vendetta_agents::agents::{
        dialogs,
        screen_input::{self, TakenBack, Unsent},
        screen_prompts,
    };
    let capabilities = vendetta_agents::agents::harness::of(agent);
    if capabilities.terminal_holds {
        let holds = |text: &str| screen_input::holds(agent, pane, host, text);
        // What an earlier one left there goes first.
        if let Some(pane) = pane
            && let Some(left) = screen_input::unsent(agent, pane, host)
            && screen_input::take_back(target, holds, &left) == TakenBack::Part
        {
            screen_input::left_unsent(pane, Unsent { cut: true, ..left });
            return Err(InputBlockReason::TerminalUnknown);
        }
        let asks = || {
            let now = |pane| screen_prompts::asks_now(agent, pane, host);
            pane.and_then(now).unwrap_or(true)
        };
        let took = if matches!(runs, discovery::Runs::Itself) {
            submit_seen(target, text, typing_lock, holds, (|| true, asks), true)
        } else {
            std::thread::sleep(discovery::switching());
            let shows = || still_shown(agent, host).as_ref() == Some(runs);
            submit_seen(target, text, typing_lock, holds, (shows, asks), switches)
        };
        if let (Ok(Err(error)), Some(pane)) = (&took, pane)
            && let Some(left) = error.downcast_ref::<Left>()
        {
            let (text, cut) = (pasted(text), left.cut);
            screen_input::left_unsent(pane, Unsent { text, cut });
        }
        return took;
    }
    // One may have opened since the checks before.
    if let Some(held) =
        dialogs::settled_hold(agent, pane, host).map_err(InputBlockReason::from_error)?
    {
        return Err(held);
    }
    submit_guarded_with(
        || screen_input::before(agent, pane, host, text),
        target,
        text,
        typing_lock,
        |before| {
            screen_input::confirm(
                agent,
                pane,
                host,
                target,
                (text, proof),
                before,
                typing_lock,
            )
        },
    )
}

/// Why what was pasted may stand in the prompt still, unsent; `cut` when only
/// its start may.
#[derive(Debug)]
struct Left {
    why: &'static str,
    cut: bool,
}

const NOT_ENTERED: Left = Left {
    why: "Not sent: something opened in the terminal as this was typed, or it was too slow to tell or could not be read; where it stands unsent in the terminal's prompt, the next message replaces it",
    cut: false,
};
const NOT_TAKEN: Left = Left {
    why: "The terminal did not take what was typed, or could not be read since, so whether it runs is not known; look at the terminal",
    cut: false,
};

const MET: Left = Left {
    why: "Something opened in the terminal just as this was sent: Enter may have answered it, and whether this runs is not known; look at the terminal",
    cut: false,
};

impl std::fmt::Display for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.why)
    }
}

impl std::error::Error for Left {}

/// Whether `text` is a slash command, not a message that starts with a path.
fn commands(text: &str) -> bool {
    let name = text.split_whitespace().next().unwrap_or_default();
    name.strip_prefix('/')
        .is_some_and(|name| !name.is_empty() && !name.contains(['/', '.']))
}

/// `text` as it is pasted.
fn pasted(text: &str) -> String {
    let mut text = text.trim().to_owned();
    // A space ends what a list under the prompt completes, which Enter would
    // pick from, and keeps a last backslash from continuing the line.
    if text.contains(char::is_whitespace) || !text.starts_with('/') {
        text.push(' ');
    }
    text
}

/// `text` in the pastes it goes in: a word that may be a file's path in two,
/// as a prompt may take a paste that names an image for the image.
fn pastes(text: &str) -> impl Iterator<Item = &str> {
    let word = text.trim_end();
    let quoted = word.starts_with(['"', '\'']);
    let spaced = word.replace("\\ ", "").contains(char::is_whitespace);
    let last = word.char_indices().next_back().map_or(0, |(at, _)| at);
    let names = word[..last].chars().skip(1).any(|c| "./\\".contains(c));
    // One too long to show is no path either, and stays one paste.
    let path = names && (quoted || !spaced) && !word.contains('\n') && word.len() <= 1000;
    let (first, rest) = text.split_at(if path { last } else { 0 });
    [first, rest].into_iter().filter(|part| !part.is_empty())
}

/// Types `text` into a terminal that `shows` the conversation it is for, as
/// long as it does, and says when it `asks` its owner, by what `holds` its keys: pastes it into an empty prompt
/// alone, and presses Enter once it stands there and nowhere else, so that
/// Enter never picks from a question, a menu, or another conversation. Refuses
/// with nothing typed, or all of it taken back, by its reason when what the
/// prompt holds cannot be read; errs when it may stand unsent, or when what
/// took it is not known.
pub(in crate::control::methods) fn submit_seen(
    target: &dyn vendetta_agents::terminals::terminal::Input,
    text: &str,
    typing_lock: Option<&vendetta_agents::agents::screen_input::TypingLock>,
    holds: impl Fn(&str) -> Result<Option<vendetta_harness::native::Holds>>,
    (shows, asks): (impl Fn() -> bool, impl Fn() -> bool),
    switches: bool,
) -> std::result::Result<Result<()>, InputBlockReason> {
    use vendetta_agents::agents::screen_input::{self, TakenBack, TypingLock, Unsent, blocks};
    use vendetta_agents::terminals::terminal::KeyPress;
    use vendetta_harness::native::Holds;
    let text = pasted(text);
    if !shows() {
        return Err(InputBlockReason::ConversationUnknown);
    }
    let held = Cell::new(None);
    let empty = || match holds(&text) {
        Ok(Some(Holds::Empty)) => true,
        Ok(other) => {
            held.set(blocks(other.as_ref()));
            false
        }
        Err(error) => {
            held.set(Some(InputBlockReason::from_error(error)));
            false
        }
    };
    if !within(EMPTY, empty) {
        return Err(held.get().unwrap_or(InputBlockReason::TerminalUnknown));
    }
    if typing_lock.is_some_and(TypingLock::preempted) {
        return Err(InputBlockReason::Busy);
    }
    let typing = typing_lock.map(TypingLock::typing);
    // None while that cannot be read: neither there nor taken.
    let stands = || {
        let now = holds(&text).ok()?;
        held.set(blocks(now.as_ref()));
        Some(now == Some(Holds::Text))
    };
    let there = || stands() == Some(true);
    let gone = || stands() == Some(false);
    let entered = vendetta_protocol::deadline("ENTERED", ENTERED);
    let by = std::time::Instant::now() + entered;
    for part in pastes(&text) {
        // It may have gone in all the same, or the part before it did.
        if let Err(error) = target.paste(part) {
            let cut = true;
            return Ok(Err(error.context(Left { cut, ..NOT_ENTERED })));
        }
    }
    let seen = within(entered, there) && shows() && there();
    if !seen || std::time::Instant::now() >= by {
        let held = held
            .get()
            .filter(|held| *held != InputBlockReason::TerminalDraft);
        let unsent = Unsent { text, cut: false };
        let back = if shows() {
            screen_input::take_back(target, &holds, &unsent)
        } else {
            TakenBack::No
        };
        if back == TakenBack::Yes {
            return Err(held.unwrap_or(InputBlockReason::TerminalUnknown));
        }
        let cut = back == TakenBack::Part;
        return Ok(Err(Left { cut, ..NOT_ENTERED }.into()));
    }
    if let Err(error) = target.key(KeyPress::plain("enter")) {
        return Ok(Err(error.context(NOT_TAKEN)));
    }
    drop(typing);
    // A terminal still switching draws nothing of it until it has.
    let met = Cell::new(false);
    let taken = || {
        gone() && {
            // A command may open a menu, which asks nothing; a message, nothing
            // this soon.
            met.set(match held.get() {
                Some(InputBlockReason::Approval) => true,
                Some(InputBlockReason::TerminalPrompt) => !commands(&text) || asks(),
                _ => false,
            });
            std::thread::sleep(LOOKS);
            gone()
        }
    };
    if !within(vendetta_protocol::deadline("TAKEN", DRAWN), taken) {
        return Ok(Err(NOT_TAKEN.into()));
    }
    if met.get() {
        return Ok(Err(MET.into()));
    }
    if !switches {
        std::thread::sleep(discovery::switching());
        if !within(NAMED, shows) {
            return Ok(Err(anyhow::anyhow!(
                "The terminal may have switched to another conversation as this was typed, so which one took it is not known; look at the terminal"
            )));
        }
    }
    Ok(Ok(()))
}

/// Whether `done` comes true by `limit`.
fn within(limit: Duration, done: impl FnMut() -> bool) -> bool {
    within_every(limit, LOOKS, done)
}

fn within_every(limit: Duration, every: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + limit;
    while !done() {
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(every);
    }
    true
}

pub(in crate::control::methods) fn submit_guarded_with(
    before: impl FnOnce() -> Result<Option<(String, vendetta_harness::native::Typed)>>,
    target: &dyn vendetta_agents::terminals::terminal::Input,
    text: &str,
    typing_lock: Option<&vendetta_agents::agents::screen_input::TypingLock>,
    confirm: impl FnOnce(Option<(String, vendetta_harness::native::Typed)>) -> Result<()>,
) -> std::result::Result<Result<()>, InputBlockReason> {
    let before = before().map_err(InputBlockReason::from_error)?;
    if typing_lock.is_some_and(vendetta_agents::agents::screen_input::TypingLock::preempted) {
        return Err(InputBlockReason::Busy);
    }
    let typing = typing_lock.map(vendetta_agents::agents::screen_input::TypingLock::typing);
    if let Err(error) = target.submit(text) {
        return Ok(Err(error));
    }
    drop(typing);
    Ok(confirm(before))
}

/// Moves a running agent to another model, effort, or both through its
/// provider's own commands, behind the same guards as a prompt: never into an
/// open question or approval. A Mod queues them behind a running turn; a
/// harness without one takes them typed, only while idle. The saved launch a restore repeats
/// takes them once the agent did. The owner's and supervised plugins' alone.
pub(super) fn set_agent_choice(
    control: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    control.require_owner(name)?;
    let args: SetAgentChoice = serde_json::from_value(arguments)?;
    let id = match (args.id, args.conversation_key) {
        (Some(id), None) => id,
        (None, Some(key)) => match control.live_agent(&key)? {
            Some((id, _)) => id,
            None => bail!("The agent isn't running."),
        },
        _ => bail!("Give either id or conversation_key"),
    };
    let choice = vendetta_agents::agents::harnesses::Choice {
        model: args.model,
        effort: args.effort,
    };
    let (_, agent) = control.resolve(&id)?;
    let commands = vendetta_agents::agents::harnesses::live_commands(&agent.provider, &choice)?;
    let reject = |reason: InputBlockReason| {
        Ok(serde_json::to_value(ChoiceSet {
            id: Some(id.clone()),
            changed: false,
            switching: false,
            refused: Some(Refused {
                rejected: true,
                reason,
                message: reason.message().into(),
            }),
            applied: None,
        })?)
    };
    // A bridge that changes them itself (omp's) does so at once, mid-turn too,
    // never as text a prompt would carry.
    let start = control
        .agents
        .get(&id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    let capabilities = vendetta_agents::agents::harness::of(&agent);
    if !capabilities.has_mod
        && capabilities.native_interaction
        && vendetta_agents::agents::interactive::inspect(&agent, &start)
            .ok()
            .flatten()
            .is_some_and(|inspection| inspection.choice_supported)
    {
        if agent.question_pending || agent.state == State::Approval {
            return reject(InputBlockReason::QuestionPending);
        }
        if let Err(error) = vendetta_agents::agents::interactive::choose(
            &agent,
            &start,
            choice.model.as_deref(),
            choice.effort.as_deref(),
        ) {
            if vendetta_agents::agents::interactive::rejected(&error) {
                return reject(InputBlockReason::Unavailable);
            }
            return Err(error);
        }
        return chosen(control, id, choice, false);
    }
    // Typed commands would reach a working agent's turn: only while idle.
    let queued = agent.state == State::Running;
    if queued && !capabilities.has_mod {
        return reject(InputBlockReason::Working);
    }
    let mut typing_lock = None;
    let mut unfinished = false;
    for (index, command) in commands.iter().enumerate() {
        let first = index == 0;
        let target = match control.typing_preflight(
            &id,
            vendetta_agents::agents::harness::of(&agent).has_mod,
            true,
            &mut typing_lock,
        ) {
            Ok(target) => target,
            // The switch just sent may ask, unseen: its Mod holds this one
            // behind it.
            Err(InputBlockReason::ScreenUnread | InputBlockReason::HarnessUnavailable)
                if !first && capabilities.has_mod =>
            {
                None
            }
            Err(reason) => return reject(reason),
        };
        let (pane, current) = control.resolve(&id)?;
        let runs = match &target {
            Some(_) => still_shown(&current, &*control.terminals),
            None => Some(discovery::Runs::Itself),
        };
        let Some(runs) = runs else {
            return reject(InputBlockReason::ConversationUnknown);
        };
        let start = control
            .agents
            .get(&id)
            .context("Agent identity unavailable")?
            .start
            .clone();
        match target {
            // A harness that shows where typed text went confirms the command
            // was taken, and not refused.
            Some(target) => {
                match submit_guarded(
                    &current,
                    pane.as_ref(),
                    &*control.terminals,
                    &*target,
                    (command, None),
                    typing_lock.as_ref(),
                    (&runs, false),
                ) {
                    Err(reason) => return reject(reason),
                    Ok(result) => result?,
                }
            }
            None => {
                match vendetta_agents::agents::interactive::send_text(
                    &current,
                    &start,
                    command,
                    false,
                    None,
                    &mut Sending::default(),
                ) {
                    // Accepted while Claude still runs it, or holds it behind
                    // another command: it may ask, which only the screen
                    // tells, or go on for as long as its hooks and network
                    // take, and be refused then.
                    Ok(submitted) => {
                        let inspection =
                            vendetta_agents::agents::interactive::inspect(&current, &start)
                                .ok()
                                .flatten();
                        let under_way = match submitted.prompt {
                            Some((held, vendetta_agents::agents::prompts::Delivery::Waiting)) => {
                                (!queued).then_some(held)
                            }
                            _ => inspection.as_ref().and_then(running_switch),
                        };
                        if let Some(command) = under_way {
                            unfinished = true;
                            follow_switch(control, &id, &current, &choice, first, command);
                        }
                        // Sent already: a screen that cannot be read now is no
                        // failure of it.
                        if inspection.is_some_and(|inspection| {
                            vendetta_agents::agents::dialogs::inspected(
                                &inspection,
                                &current,
                                pane.as_ref(),
                                &*control.terminals,
                            )
                            .is_ok_and(|open| open.is_some())
                        }) {
                            return reject(InputBlockReason::TerminalPrompt);
                        }
                    }
                    Err(error) if vendetta_agents::agents::interactive::rejected(&error) => {
                        return reject(InputBlockReason::Unavailable);
                    }
                    Err(error) if error.downcast_ref() == Some(&InputBlockReason::Stopped) => {
                        return reject(InputBlockReason::Stopped);
                    }
                    // Claude asks in its terminal to confirm the change, which
                    // waits for that answer.
                    Err(error)
                        if error.downcast_ref() == Some(&InputBlockReason::TerminalPrompt) =>
                    {
                        if let Some(command) =
                            vendetta_agents::agents::interactive::inspect(&current, &start)
                                .ok()
                                .flatten()
                                .as_ref()
                                .and_then(running_switch)
                        {
                            follow_switch(control, &id, &current, &choice, first, command);
                        }
                        return reject(InputBlockReason::TerminalPrompt);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    if unfinished {
        // Its effort is no switch to follow: saved now, as a queued one is.
        if choice.effort.is_some() {
            save_choice(
                control,
                &id,
                &vendetta_agents::agents::harnesses::Choice {
                    model: None,
                    ..choice.clone()
                },
            )?
            .ok();
        }
        control.prompted(&id, None);
        return Ok(serde_json::to_value(ChoiceSet {
            id: Some(id),
            changed: false,
            switching: true,
            refused: None,
            applied: Some(ChoiceApplied {
                model: choice.model,
                effort: choice.effort,
                ..ChoiceApplied::default()
            }),
        })?);
    }
    chosen(control, id, choice, queued)
}

/// The model switch its bridge still runs, by its command id.
fn running_switch(inspection: &vendetta_agents::agents::interactive::Inspection) -> Option<String> {
    inspection
        .switch
        .as_ref()
        .filter(|switch| switch.running)
        .map(|switch| switch.id.clone())
}

/// Has the saved launch take the model the agent runs on until `command`, the
/// switch and `first` of `choice`'s commands, is over.
fn follow_switch(
    control: &Control,
    id: &str,
    agent: &vendetta_agents::agents::discovery::Agent,
    choice: &vendetta_agents::agents::harnesses::Choice,
    first: bool,
    command: String,
) {
    let (Some(identity), Some(_), true) = (control.agents.get(id), &choice.model, first) else {
        return;
    };
    vendetta_agents::agents::switches::follow(vendetta_agents::agents::switches::Switch {
        agent: agent.clone(),
        start: identity.start.clone(),
        command,
        saved: None,
        server: identity.server.clone(),
        pane_pid: identity.pane_pid,
        pane_start: identity.pane_start.clone(),
    });
}

/// Whether the launch a restore of the agent repeats took `choice`.
fn save_choice(
    control: &Control,
    id: &str,
    choice: &vendetta_agents::agents::harnesses::Choice,
) -> Result<Result<bool>> {
    let identity = control
        .agents
        .get(id)
        .context("Agent identity unavailable")?;
    if choice.model.is_some() {
        vendetta_agents::agents::switches::forget(identity.pid);
    }
    Ok(vendetta_agents::agents::launch::rechoose(
        &identity.server,
        identity.pane_pid,
        &identity.pane_start,
        &identity.provider,
        &identity.session_id,
        choice,
    ))
}

/// The receipt of a change that reached the agent, its saved launch updated.
fn chosen(
    control: &mut Control,
    id: String,
    choice: vendetta_agents::agents::harnesses::Choice,
    queued: bool,
) -> Result<Value> {
    control.prompted(&id, None);
    // The change reached the agent: a launch that cannot be updated keeps
    // the agent's new model all the same, and says so.
    let saved = save_choice(control, &id, &choice)?;
    Ok(serde_json::to_value(ChoiceSet {
        id: Some(id),
        changed: true,
        switching: false,
        refused: None,
        applied: Some(ChoiceApplied {
            queued,
            model: choice.model,
            effort: choice.effort,
            saved: saved.as_ref().is_ok_and(|saved| *saved),
            save_error: saved.err().map(|error| format!("{error:#}")),
        }),
    })?)
}

/// What an interrupt is for: Send now of a prompt (`held`) that its bridge has as `command`. One that
/// `waits` in the inbox its bridge never had, and would tell as one the agent took: the turn just
/// ends, and the message goes after it.
fn send_now(
    held: bool,
    waits: bool,
    command: Option<&str>,
) -> vendetta_agents::agents::interactive::Ends<'_> {
    use vendetta_agents::agents::interactive::Ends;
    match command {
        _ if !held || waits => Ends::Any,
        Some(command) => Ends::ForPrompt(command),
        None => Ends::ForHeld,
    }
}

pub(super) fn interrupt_agent(
    control: &mut Control,
    _name: &str,
    arguments: Value,
) -> Result<Value> {
    let args: InterruptAgent = serde_json::from_value(arguments)?;
    ensure!(
        args.held.is_none() || args.turn.is_none(),
        "Send now names no turn"
    );
    let reject = |reason: InputBlockReason| {
        Ok(serde_json::to_value(Interrupted {
            id: args.id.clone(),
            interrupt_sent: false,
            rejected: true,
            reason: Some(reason),
        })?)
    };
    // Checks before sending are read-only; their rejection sends nothing.
    let target = match control
        .writable(&args.id, true)
        .map_err(InputBlockReason::from_error)
    {
        Err(InputBlockReason::Approval) if args.approval => control
            .controllable(&args.id)
            .map_err(InputBlockReason::from_error),
        target => target,
    };
    let (pane, agent) = match target {
        Ok(target) => target,
        Err(reason) => return reject(reason),
    };
    // The owner ends a turn that waits on an approval, through a bridge: a key
    // would be an answer.
    let approval = agent.state == State::Approval;
    if approval && !vendetta_agents::agents::harness::of(&agent).native_interaction {
        return reject(InputBlockReason::Approval);
    }
    // Its turn waits on the owner's answer, and a key would be one.
    if agent.question_pending {
        return reject(InputBlockReason::QuestionPending);
    }
    // A harness that reads its screen may show work its status does not.
    if agent.state != State::Running
        && !approval
        && !vendetta_agents::agents::screen_input::runs_on_screen(
            &agent,
            pane.as_ref(),
            &*control.terminals,
        )
    {
        return reject(InputBlockReason::NotRunning);
    }
    // A native bridge ends the turn as Escape does, with or without
    // a terminal; a turn a shared server runs ends there; others take Ctrl+C
    // in their pinned pane.
    if vendetta_agents::agents::harness::of(&agent).native_interaction {
        let start = &control
            .agents
            .get(&args.id)
            .context("Agent identity unavailable")?
            .start;
        use vendetta_agents::agents::{interactive, message_log::inbox};
        // Send now names its prompt to a Mod or a keeper, which tells one
        // still held from one the turn took.
        let tells = agent.headless || vendetta_agents::agents::harness::of(&agent).has_mod;
        let mut command = None;
        let waits = args.held.as_deref().is_some_and(inbox::waits);
        if let Some(prompt) = args.held.as_ref().filter(|_| !waits) {
            match control
                .prompts
                .as_ref()
                .map(|prompts| prompts.lock().unwrap().withdrawable(prompt))
            {
                Some(Err(vendetta_agents::agents::prompts::NotWithdrawn::Read)) => {
                    return reject(InputBlockReason::Taken);
                }
                Some(Ok((target, held))) if target.pid == agent.pid && tells => {
                    command = Some(held);
                }
                _ => {}
            }
        }
        // One that knows its messages knows which began the turn.
        let knows = agent.headless || vendetta_agents::agents::harness::of(&agent).saves_messages;
        let ends = match args.turn.as_deref().filter(|_| knows) {
            Some(turn) => interactive::Ends::Turn(turn),
            None => send_now(args.held.is_some(), waits, command.as_deref()),
        };
        match interactive::interrupt(&agent, start, ends, approval) {
            Ok(()) => {}
            Err(error) if error.is::<interactive::OtherTurn>() => {
                return reject(InputBlockReason::NotRunning);
            }
            Err(error) if error.is::<interactive::Taken>() => {
                return reject(InputBlockReason::Taken);
            }
            Err(error) if error.is::<interactive::ReadAndStopped>() => {
                return reject(InputBlockReason::ReadAndStopped);
            }
            Err(error) if interactive::rejected(&error) => {
                return reject(InputBlockReason::Unavailable);
            }
            Err(error) => {
                eprintln!(
                    "vendetta: native interrupt of {} failed: {error:#}",
                    args.id
                );
                return Err(error);
            }
        }
    } else {
        match still_shown(&agent, &*control.terminals) {
            None => return reject(InputBlockReason::ConversationUnknown),
            // The very conversation just seen there.
            Some(discovery::Runs::Shared { server, session_id }) => {
                discovery::end_turn(agent.provider.as_str(), server, session_id, false)?;
            }
            Some(discovery::Runs::Itself) => {
                // Asking took a moment: Ctrl+C is for the turn seen before, not
                // for a question opened since or an idle prompt.
                let now = match control.writable(&args.id, true) {
                    Ok((_, now)) => now,
                    Err(error) => return reject(InputBlockReason::from_error(error)),
                };
                if now.question_pending {
                    return reject(InputBlockReason::QuestionPending);
                }
                if agent.state == State::Running && now.state != State::Running {
                    return reject(InputBlockReason::NotRunning);
                }
                let waits = |control: &Control| {
                    let prompts = control.prompts.as_ref();
                    prompts.is_some_and(|prompts| prompts.lock().unwrap().waits(agent.pid))
                };
                let waited = waits(control);
                match type_stop(control, &args.id, &agent, pane.clone())? {
                    Ok(true) => {}
                    // Over a draft, whose Esc may have done something else, or
                    // have sent what waited behind the turn, in one of its own
                    // that is to be stopped too.
                    Ok(false) => {
                        let mut again = waited;
                        let mut quiet = 0;
                        let ended = || {
                            let now = control.writable(&args.id, true);
                            if now.is_ok_and(|(_, now)| now.state != State::Running) {
                                quiet += 1;
                            } else {
                                quiet = 0;
                                if again && !waits(control) {
                                    again = false;
                                    let _ = type_stop(control, &args.id, &agent, pane.clone());
                                }
                            }
                            quiet > if again { SETTLED } else { 0 }
                        };
                        let limit = vendetta_protocol::deadline("STOPPED", STOPPED);
                        if !within_every(limit, STOP_LOOKS, ended) {
                            return reject(InputBlockReason::TerminalDraft);
                        }
                    }
                    Err(reason) => return reject(reason),
                }
            }
        }
    }
    Ok(serde_json::to_value(Interrupted {
        id: args.id,
        interrupt_sent: true,
        ..Interrupted::default()
    })?)
}

/// Types `agent`'s stop into its pane: whether that surely stops its turn, or
/// is to be seen; why nothing was typed, when not.
fn type_stop(
    control: &Control,
    id: &str,
    agent: &Agent,
    pane: Option<Pane>,
) -> Result<std::result::Result<bool, InputBlockReason>> {
    use vendetta_agents::agents::screen_input::{self, Stop};
    let Some(pane) = pane else {
        return Ok(Err(InputBlockReason::NoTerminal));
    };
    let pin = || control.terminals.pin(&pane);
    // A harness that reads its screen types its own stop, key by key
    // (agy: Esc, then its background tasks killed); others take Ctrl+C.
    Ok(
        match screen_input::interrupt(agent, &pane, control.terminals.clone(), pin()?)? {
            Stop::Sent => Ok(true),
            Stop::Busy => Err(InputBlockReason::Busy),
            Stop::Unread => Err(InputBlockReason::ScreenUnread),
            // Nothing typed: the caller settles at once, nothing uncertain.
            Stop::Refused(why) => {
                eprintln!("vendetta: interrupt of {id} refused: {why}");
                Err(InputBlockReason::Unavailable)
            }
            Stop::Leaves => {
                let Ok(_lock) = screen_input::stop_lock_pane(&pane) else {
                    return Ok(Err(InputBlockReason::Busy));
                };
                match screen_input::stop_key(agent, &pane, &*control.terminals) {
                    Ok(key) => {
                        let sure = key.ctrl;
                        pin()?.key(key)?;
                        Ok(sure)
                    }
                    Err(reason) => Err(reason),
                }
            }
        },
    )
}

/// Who sent a prompt the scheduler submitted from its own process.
pub(super) fn record_prompt(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: RecordPrompt = serde_json::from_value(arguments)?;
    claimed_origin(&args.origin)?;
    ensure!(
        args.text_hash.len() == 64
            && args
                .text_hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && !args.conversation_key.is_empty()
            && args.conversation_key.len() <= 512,
        "Invalid prompt record"
    );
    ensure!(
        control.launcher()?.is_none(),
        "An agent's prompts are its own"
    );
    if !control.scheduler_caller() {
        control.require_owner_or_worker(name)?;
    }
    let prompts = control
        .prompts
        .as_ref()
        .context("Prompts are not tracked here")?;
    let id = prompts.lock().unwrap().record(
        args.conversation_key,
        args.text_hash,
        args.origin,
        chrono::Utc::now().timestamp_millis(),
    );
    Ok(serde_json::to_value(Recorded { prompt: id })?)
}

/// Withdraws a waiting prompt where its harness still holds it: the owner's
/// alone. `{prompt, cancelled: true}` once withdrawn, else `cancelled: false`
/// with a `reason`; an outcome the bridge leaves unknown is an error, never
/// tried again.
pub(super) fn cancel_prompt(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: CancelPrompt = serde_json::from_value(arguments)?;
    control.require_owner_or_worker(name)?;
    let prompts = control
        .prompts
        .clone()
        .context("Prompts are not tracked here")?;
    let refused = |reason: &str| {
        Ok(serde_json::to_value(Cancelled {
            prompt: args.prompt.clone(),
            cancelled: false,
            reason: Some(reason.to_owned()),
        })?)
    };
    let withdrawable = prompts.lock().unwrap().withdrawable(&args.prompt);
    if (withdrawable == Err(NotWithdrawn::Unknown) || prompts.lock().unwrap().is_kept(&args.prompt))
        && let Some(cancelled) = super::inbox::cancel(control, &args.prompt)?
    {
        return Ok(serde_json::to_value(cancelled)?);
    }
    let (target, command) = match withdrawable {
        Ok(held) => held,
        // The inbox has none either, and takes none of that request from now on.
        Err(NotWithdrawn::Unknown) => return refused("never"),
        Err(why) => return refused(why.reason()),
    };
    // Only the exact process it went to can still hold it.
    if vendetta_agents::agents::discovery::process_start(target.pid) != target.start {
        return refused("gone");
    }
    match vendetta_agents::agents::prompts::withdraw(&target, &command) {
        Ok(()) => {
            prompts
                .lock()
                .unwrap()
                .cancel(&args.prompt, chrono::Utc::now().timestamp_millis());
            Ok(serde_json::to_value(Cancelled {
                prompt: args.prompt.clone(),
                cancelled: true,
                reason: None,
            })?)
        }
        // No longer held: it went to the agent, or is going.
        Err(error) if vendetta_agents::agents::interactive::rejected(&error) => {
            refused("delivered")
        }
        Err(error) => {
            eprintln!(
                "vendetta: withdrawing prompt {} is uncertain: {error:#}",
                args.prompt
            );
            Err(error.context("Whether the prompt was withdrawn is unknown; it is not tried again"))
        }
    }
}

/// Where a listed agent works: its work tree's top and branch, read with
/// `rev-parse` in its working directory, which runs nothing of the repo's.
/// For a sandbox's agent the host asks the sandbox, which reads its own.
pub(super) fn agent_place(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    control.require_supervised("agent_place")?;
    let AgentPlace { id } = serde_json::from_value(arguments)?;
    let pid = control
        .agents
        .get(&id)
        .map(|identity| identity.pid)
        .context("Unknown agent handle; call list_agents first")?;
    let cwd = vendetta_protocol_rt::process::cwd(pid).context("Its working directory is gone")?;
    let place = vendetta_people::people::sandboxes::inside::with_place(
        json!({"cwd": cwd.to_string_lossy()}),
    );
    let text = |key: &str| place[key].as_str().map(str::to_owned);
    Ok(serde_json::to_value(WorkTree {
        top: text("top"),
        branch: text("branch"),
    })?)
}

/// Who is calling, as a plugin command's plugin is told: the nearest agent
/// among the caller's ancestors, its working directory, and whether it is
/// the owner (a supervised plugin, the chooser, or no agent's process). Refused
/// with the reason while the plugin of the caller's terminal does not answer.
pub(super) fn caller_identity(
    control: &mut Control,
    _name: &str,
    arguments: Value,
) -> Result<Value> {
    let _: CallerIdentity = serde_json::from_value(arguments)?;
    let (owner, agent) = match control.called_by()? {
        CalledBy::Agent(key) => (false, Some(key)),
        CalledBy::Unlisted(_) => (false, None),
        CalledBy::Owner => (true, None),
        CalledBy::Other(why) if why.is_silent_host() => bail!("owner_only: {why}"),
        CalledBy::Other(_) => (true, None),
    };
    let cwd = control
        .peer
        .and_then(vendetta_protocol_rt::process::cwd)
        .map(|path| path.display().to_string());
    Ok(serde_json::to_value(Caller {
        owner,
        conversation_key: agent,
        cwd,
    })?)
}

/// A manager settles reminders of members it needs nothing more from; the
/// owner settles every manager's.
pub(super) fn acknowledge_members(
    control: &mut Control,
    _name: &str,
    arguments: Value,
) -> Result<Value> {
    use vendetta_protocol::rpc::teams::{AcknowledgeMembers, Acknowledged};
    let request: AcknowledgeMembers = serde_json::from_value(arguments)?;
    ensure!(!request.agents.is_empty(), "Name a member to acknowledge");
    // A key as a reminder named it, and as this worker holds it: one of its own
    // agents wrapped in its own worker id is that agent.
    let own = vendetta_base::enrollment::worker_id();
    let mut keys = request.agents.clone();
    keys.extend(request.agents.iter().filter_map(|key| {
        let down = vendetta_agents::agents::shared::down(own.as_deref()?, key);
        (down != *key).then_some(down)
    }));
    let caller = match control.called_by()? {
        CalledBy::Agent(key) => key,
        CalledBy::Owner => {
            vendetta_agents::agents::relay::acted(None, &keys);
            return Ok(serde_json::to_value(Acknowledged {
                agents: request.agents,
                ..Acknowledged::default()
            })?);
        }
        _ => bail!("Only a manager or the owner acknowledges members"),
    };
    let teams = vendetta_agents::agents::teams::current();
    // A member, or any key a reminder to this manager names, as one left behind
    // by a member since released.
    let settles = |agent: &String| {
        let down = own.as_deref().map_or_else(
            || agent.clone(),
            |id| vendetta_agents::agents::shared::down(id, agent),
        );
        teams.manages(&caller, &down) || vendetta_agents::agents::relay::names(&caller, agent)
    };
    if let Some(other) = request.agents.iter().find(|agent| !settles(agent)) {
        return Ok(serde_json::to_value(Acknowledged {
            agents: Vec::new(),
            rejected: true,
            reason: Some(format!("{other} is not a member of your team")),
        })?);
    }
    vendetta_agents::agents::relay::acted(Some(&caller), &keys);
    Ok(serde_json::to_value(Acknowledged {
        agents: request.agents,
        ..Acknowledged::default()
    })?)
}

/// A manager's quiet turn, the calling agent's, needs the owner after all.
pub(super) fn notify_reply(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: NotifyReply = serde_json::from_value(arguments)?;
    let caller = control
        .launcher()?
        .context("Only an agent flags its own reply; the caller is not one")?;
    let flagged = if vendetta_agents::agents::relay::flag(&caller) {
        Flagged {
            conversation_key: caller,
            flagged: true,
            ..Flagged::default()
        }
    } else {
        Flagged {
            conversation_key: caller,
            flagged: false,
            rejected: true,
            reason: Some(
                "No quiet turn of yours is running: replies to the owner's prompts reach them anyway"
                    .into(),
            ),
        }
    };
    Ok(serde_json::to_value(flagged)?)
}

#[cfg(test)]
mod tests {
    use super::send_now;
    use vendetta_agents::agents::interactive::Ends;

    #[test]
    fn send_now_of_a_message_that_still_waits_here_just_ends_the_turn() {
        assert!(matches!(send_now(true, true, None), Ends::Any));
        // Given before, and waiting again.
        assert!(matches!(send_now(true, true, Some("a")), Ends::Any));
        assert!(matches!(
            send_now(true, false, Some("a")),
            Ends::ForPrompt("a")
        ));
        assert!(matches!(send_now(true, false, None), Ends::ForHeld));
        assert!(matches!(send_now(false, false, None), Ends::Any));
    }
}
