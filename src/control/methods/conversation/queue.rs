//! What the owner queued with "After this turn": rows of the inbox that wait for a turn of their
//! own. A harness that says what became of each message is given it as any other; any other harness's
//! goes the ordinary way, and nothing here gives that a second time. A group's turn takes the same
//! way, and is in no queue.

use super::inbox::{self as giving, Now, as_its_sender, asked, tell_refused, why_not};
use super::prompts::deliver;
use super::*;
use std::sync::Mutex;
use vendetta_agents::agents::message_log::{
    Sending, Went, attached,
    inbox::{self, Kept, Message, State},
    turns,
};
use vendetta_people::people::sandboxes::route::saved as sandboxes;
use vendetta_protocol::rpc::conversation::{Edited, QueueAction, QueuePrompt};

/// How long an agent is idle before the next goes: one its owner just sent starts first.
/// `VENDETTA_TEST_QUEUE_SETTLE_MS` in a test.
const SETTLE: Duration = Duration::from_secs(3);
/// How long after one went the next goes when its turn was too short to be seen.
/// `VENDETTA_TEST_QUEUE_UNSEEN_MS` in a test.
const UNSEEN: Duration = Duration::from_secs(20);
const MOST: usize = 50;
const BYTES: usize = 256 * 1024;

pub(super) const STARTING: &str = "The chat is still starting. Send the message again in a moment.";
pub(super) const NO_LOG: &str = "Nothing was queued: this chat's messages can't be saved on its \
     computer. Send it now, or once the turn has ended.";

/// The turns of one conversation since a message of its queue went, or since it had one.
struct Turns {
    went: Instant,
    /// The message that went.
    request: String,
    /// One was seen since.
    ran: bool,
    idle: Option<Instant>,
}

vendetta_instance::instance_local! {
    static TURNS: Mutex<HashMap<String, Turns>> = Mutex::new(HashMap::new());
}

fn turns(request: &str, ran: bool) -> Turns {
    Turns {
        went: Instant::now(),
        request: request.to_owned(),
        ran,
        idle: None,
    }
}

/// A message comes to the queue of `conversation`: none of it is on its way unless noted.
pub(super) fn begins(conversation: &str) {
    let mut all = TURNS.lock().unwrap();
    all.entry(conversation.to_owned())
        .or_insert_with(|| turns("", true));
}

/// `request` goes now.
pub(super) fn goes(conversation: &str, request: &str) {
    let mut all = TURNS.lock().unwrap();
    all.insert(conversation.to_owned(), turns(request, false));
}

/// The turn of `request` is over: one that nothing waited behind was seen by nobody here.
pub(in crate::control::methods) fn ended(conversation: &str, request: &str) {
    let mut all = TURNS.lock().unwrap();
    if let Some(turns) = all.get_mut(conversation)
        && turns.request == request
    {
        turns.ran = true;
    }
}

/// Whether the turn of the agent `id` has ended, and that of the message that went last. After a
/// restart one may just have gone.
pub(super) fn is_its_turn(control: &mut Control, conversation: &str, id: &str) -> bool {
    let listing = control.call("list_agents", json!({})).unwrap_or_default();
    let mut agents = listing["agents"].as_array().into_iter().flatten();
    agents
        .find(|agent| agent["id"] == id)
        .is_some_and(|agent| is_over(conversation, agent))
}

fn is_over(conversation: &str, agent: &Value) -> bool {
    let is = |state: &str| agent["state"] == state;
    let idle = (is("idle") || is("input"))
        && agent["question_pending"] != true
        && agent["compacting_ms"].is_null();
    let mut all = TURNS.lock().unwrap();
    let turns = all
        .entry(conversation.to_owned())
        .or_insert_with(|| turns("", false));
    turns.ran |= is("running");
    if !idle {
        turns.idle = None;
        return false;
    }
    let since = turns.idle.get_or_insert_with(Instant::now).elapsed();
    let unseen = vendetta_protocol::timer("QUEUE_UNSEEN", UNSEEN);
    let settle = vendetta_protocol::timer("QUEUE_SETTLE", SETTLE);
    (turns.ran || turns.went.elapsed() >= unseen)
        && (since >= settle || has_rested(conversation, agent, settle))
}

/// Whether an agent that is idle was so for `settle` before anybody looked, and nothing was sent to
/// it that it has not begun. A sandbox's clock may be another.
fn has_rested(conversation: &str, agent: &Value, settle: Duration) -> bool {
    let rested = |updated_ms: i64| {
        let rested = chrono::Utc::now().timestamp_millis() - updated_ms;
        u64::try_from(rested).is_ok_and(|rested| Duration::from_millis(rested) >= settle)
    };
    vendetta_protocol::sandbox_identity(conversation).is_none()
        && (agent["updated_ms"].as_i64()).is_some_and(|at| at > 0 && rested(at))
        && turns::is_on_its_way(conversation).is_ok_and(|is| !is)
}

/// Refuses what no queue takes.
pub(super) fn check(key: &(String, String), text: &str, kept: &Kept) -> Result<()> {
    ensure!(
        kept.owners && kept.files.is_empty() && kept.recordings.is_empty(),
        "Only the owner's own words can be queued, without files or recordings"
    );
    let queue = inbox::queue(key)?;
    let said: usize = queue.iter().map(|message| message.text.len()).sum();
    ensure!(
        queue.len() < MOST && said + text.len() <= BYTES,
        "The queue is full"
    );
    Ok(())
}

/// Whether the harness of `message` is given it under its id, and says what became of it.
pub(super) fn is_given(message: &Message) -> bool {
    match message.in_sandbox() {
        true => sandboxes::is_given(&message.session),
        false => inbox::saves(vendetta_agents::agents::harness::of_conversation(
            &message.harness,
            &message.session,
        )),
    }
}

/// Hands `message` to the way an owner's message takes to the agent `id`. It is out of the queue
/// once that took it, and waits again, with the queue stopped, when that refused it for good. Where
/// nobody can say, its owner decides. A group's stops no queue: it ends as refused, or as one that
/// may have arrived.
pub(super) fn hand_on(control: &mut Control, id: &str, message: &Message) {
    if message.is_groups() && !attached::are_kept(&message.kept.files) {
        let gone = inbox::code(InputBlockReason::FilesGone);
        let _ = message.settle(State::Refused, Some(&gone));
        if let Ok(Some(now)) = inbox::find(&message.request) {
            giving::show(control, &now);
        }
        return;
    }
    if !message.hands_on().unwrap_or(false) {
        return;
    }
    inbox::changed();
    let mut arguments = json!({"id": id, "text": message.text, "require_idle": true});
    let mut sending = Sending::of(None);
    let sent = as_its_sender(control, message, |control| match message.in_sandbox() {
        true => control.call("send_message", arguments.take()),
        false => deliver(control, "send_message", arguments.take(), &mut sending),
    });
    let unknown = sent
        .as_ref()
        .is_err_and(|error| sending.went() == Went::Yes || vendetta_protocol_rt::uncertain(error));
    let Ok(Some(now)) = inbox::find(&message.request) else {
        return;
    };
    let reason = why_not(&sent);
    let done = match &sent {
        Ok(sent) if !sent.rejected => now.leaves_queue().map(drop),
        _ if unknown && now.is_groups() => now.settle(State::MayHaveArrived, None).map(drop),
        _ if unknown => { now.settle(State::MayHaveArrived, None) }.and(now.pause_queue(true)),
        Ok(_) if now.is_groups() && reason.is_none_or(giving::for_good) => {
            let why = reason.map(inbox::code);
            let refused = now.settle(State::Refused, why.as_deref().or(Some("refused")));
            refused.map(drop)
        }
        _ if now.is_groups() => {
            asked(&message.request, Now::Waits(reason));
            { now.wait(reason.unwrap_or(InputBlockReason::Unavailable)) }.map(drop)
        }
        _ => {
            asked(&message.request, Now::Waits(reason));
            let waits = now.wait(reason.unwrap_or(InputBlockReason::Unavailable));
            match reason.is_some_and(|reason| !giving::for_good(reason)) {
                true => waits.map(drop),
                false => waits.and(now.pause_queue(true)),
            }
        }
    };
    if let Err(error) = done {
        eprintln!("Message log: what came of a queued message could not be noted: {error}");
    }
    if now.is_groups() {
        match inbox::find(&message.request) {
            Ok(Some(now)) => giving::show(control, &now),
            Ok(None) if let Some(prompts) = &control.prompts => {
                prompts.lock().unwrap().forget(&message.request);
            }
            _ => {}
        }
    }
    if let Ok(sent) = &sent
        && reason.is_none_or(giving::for_good)
    {
        tell_refused(&message.conversation_key(), sent);
    }
}

/// `queue_prompt`: changes the queue that a message is in.
pub(super) fn queue_prompt(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: QueuePrompt = serde_json::from_value(arguments)?;
    control.require_owner_or_worker(name)?;
    let message = inbox::find(&args.prompt)?.filter(Message::is_queued);
    if let Some(message) = &message {
        match args.action {
            QueueAction::Move => message.move_to(args.to)?,
            QueueAction::Pause => message.pause_queue(true)?,
            QueueAction::Resume => {
                message.pause_queue(false)?;
                giving::soon(&message.conversation_key());
            }
            QueueAction::Again if message.state == State::MayHaveArrived => message.send_again()?,
            QueueAction::Again => {}
            QueueAction::Clear => {
                for queued in inbox::queue(&(message.harness.clone(), message.session.clone()))? {
                    // One on its way is no more in it.
                    if queued.state != State::Given {
                        queued.leaves_queue()?;
                    }
                }
            }
        }
    }
    Ok(serde_json::to_value(Edited {
        prompt: args.prompt,
        edited: message.is_some(),
    })?)
}

#[cfg(test)]
mod tests {
    use super::super::inbox::{
        stopped,
        tests::{Desk, past},
    };
    use super::*;
    use vendetta_layers_testing::{BRIDGED, STRICT};

    fn send(control: &mut Control, id: &str, request: &str) -> Result<Value> {
        let args = json!({"id": id, "text": request, "request": request, "after_turn": true});
        control.call("send_message", args)
    }

    fn queue(control: &Control, request: &str) -> Vec<(String, bool)> {
        assert!(
            control
                .prompts
                .as_ref()
                .is_none_or(|prompts| { (prompts.lock().unwrap().still_waits(request)).is_none() })
        );
        let message = inbox::find(request).unwrap().unwrap();
        let queue = inbox::queue(&(message.harness, message.session)).unwrap();
        let shown = |message: Message| (message.text, message.kept.after_turn.unwrap().paused);
        queue.into_iter().map(shown).collect()
    }

    /// Whatever its harness says of messages, one queued is a row; its owner orders, stops and
    /// clears the queue, and a Stop of the agent takes nothing out of it.
    #[test]
    fn a_queued_message_is_saved_for_every_harness_and_outlives_a_stop() {
        for provider in [BRIDGED, STRICT] {
            let desk = Desk::new(&format!("queue-{provider}"));
            let _entered = desk.instance.enter();
            let mut owner = desk.begin();
            let id = past(&mut owner, "before");
            Arc::make_mut(owner.archives.get_mut(&id).unwrap()).provider = provider.into();
            for request in ["one", "two", "two"] {
                let sent = send(&mut owner, &id, request).unwrap();
                assert_eq!(sent["delivery"], "waiting", "{sent}");
            }
            let shown = |rows: [(&str, bool); 2]| rows.map(|(text, paused)| (text.into(), paused));
            assert_eq!(
                queue(&owner, "one"),
                shown([("one", false), ("two", false)])
            );
            let message = inbox::find("one").unwrap().unwrap();
            assert!(message.kept.starts.is_none(), "it starts no agent");
            let change = |owner: &mut Control, args: Value| {
                assert_eq!(owner.call("queue_prompt", args).unwrap()["edited"], true);
            };
            change(
                &mut owner,
                json!({"prompt": "two", "action": "move", "to": 0}),
            );
            stopped(&owner, &message.conversation_key());
            assert_eq!(queue(&owner, "one"), shown([("two", true), ("one", true)]));
            change(&mut owner, json!({"prompt": "one", "action": "resume"}));
            let edited = json!({"prompt": "one", "text": "better"});
            assert_eq!(owner.call("edit_prompt", edited).unwrap()["edited"], true);
            assert_eq!(
                queue(&owner, "one"),
                shown([("two", false), ("better", false)])
            );
            let removed = owner
                .call("cancel_prompt", json!({"prompt": "two"}))
                .unwrap();
            assert_eq!(removed["cancelled"], true, "{removed}");
            // Its sender, which heard no answer, asks again: it is not queued anew.
            assert_eq!(send(&mut owner, &id, "two").unwrap()["submitted"], true);
            assert_eq!(queue(&owner, "one"), [("better".to_owned(), false)]);
            change(&mut owner, json!({"prompt": "one", "action": "clear"}));
            assert!(inbox::unsettled().unwrap().is_empty());
        }
    }

    #[test]
    fn what_cannot_be_queued_is_refused_and_never_sent() {
        let desk = Desk::new("queue-refused");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let id = past(&mut owner, "before");
        let entry = |owner: &mut Control, session: &str| {
            Arc::make_mut(owner.archives.get_mut(&id).unwrap()).session_id = session.into();
        };
        entry(&mut owner, "");
        let refused = send(&mut owner, &id, "one").unwrap_err();
        assert_eq!(refused.to_string(), STARTING);
        entry(&mut owner, "session");
        inbox::closed(&inbox::Error::Damaged);
        let refused = send(&mut owner, &id, "one").unwrap_err();
        assert_eq!(refused.to_string(), NO_LOG);
    }

    #[test]
    fn the_next_goes_only_after_the_turn_of_the_last() {
        let desk = Desk::new("queue-turns");
        let _entered = desk.instance.enter();
        desk.instance.set_var("VENDETTA_TEST_QUEUE_SETTLE_MS", "0");
        let next = |state: &str| is_over("chat", &json!({"state": state}));
        begins("chat");
        assert!(!next("running"));
        assert!(next("idle"));
        goes("chat", "one");
        assert!(!next("idle"), "its turn was not seen yet");
        assert!(!next("running"));
        assert!(!next("approval"));
        let compacts = json!({"state": "idle", "compacting_ms": 1});
        assert!(!is_over("chat", &compacts), "it compacts after its turn");
        assert!(next("input"));
        goes("chat", "two");
        ended("chat", "one");
        assert!(!next("idle"), "that was the one before");
        ended("chat", "two");
        assert!(next("idle"));
        goes("chat", "three");
        desk.instance.set_var("VENDETTA_TEST_QUEUE_UNSEEN_MS", "0");
        assert!(next("idle"), "too short to be seen");
    }

    #[test]
    fn an_agent_at_rest_is_given_the_next_at_once_and_one_that_just_ended_is_not() {
        let desk = Desk::new("queue-rested");
        let _entered = desk.instance.enter();
        let _owner = desk.begin();
        let of = (BRIDGED.to_owned(), "session".to_owned());
        let key = vendetta_protocol::logged_key(&of.0, &of.1);
        let next = |rested_ms: i64| {
            let updated_ms = chrono::Utc::now().timestamp_millis() - rested_ms;
            is_over(&key, &json!({"state": "idle", "updated_ms": updated_ms}))
        };
        begins(&key);
        assert!(!next(1_000));
        assert!(next(60_000));
        // One that its harness was just given may not show yet.
        let group = inbox::GroupTurn {
            group: "g".into(),
            no: 1,
        };
        inbox::accept(&of, "one", "words", &Kept::of_group(group)).unwrap();
        assert!(next(60_000), "it only waits");
        assert!(inbox::find("one").unwrap().unwrap().hands_on().unwrap());
        assert!(!next(60_000));
    }
}
