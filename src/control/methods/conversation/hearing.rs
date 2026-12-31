//! A saved message whose recordings are still to be transcribed: its row has everything but their
//! words. Its sender keeps the recordings and brings the words (`hear_prompt`); the message waits
//! until then, and later ones behind it, but for a while only once nothing comes any more.

use super::*;
use std::sync::Mutex;
use vendetta_agents::agents::message_log::inbox::{self, Message};
use vendetta_protocol::rpc::conversation::{HearPrompt, Heard, Hearing, Recording, hearing_holds};

/// An album's, or a marked message's.
const MOST: usize = 64;

/// When a message was last told to be on its way to its words.
#[derive(Clone, Copy)]
struct Last {
    at: Instant,
    /// They can't be had since: that it is tried again holds nothing up any longer.
    away: bool,
}

vendetta_instance::instance_local! {
    static LAST: Mutex<HashMap<String, Last>> = Mutex::new(HashMap::new());
}

/// Whether `recordings` have places in `text`, and names.
pub(super) fn fit(text: &str, recordings: &[Recording]) -> bool {
    recordings.len() <= MOST
        && recordings
            .iter()
            .all(|recording| (1..=256).contains(&recording.id.len()))
        && Recording::fill(text, recordings, &vec![String::new(); recordings.len()]).is_some()
}

/// Whether nothing is written before the first of `recordings`.
pub(super) fn said_first(text: &str, recordings: &[Recording]) -> bool {
    let first = recordings.first().and_then(|first| text.get(..first.at));
    first.is_some_and(|before| before.trim().is_empty())
}

/// Why the message `prompt`, asked to go now, can't: it lacks its words, or waits behind one that
/// does. Ending its agent's turn would bring it no further.
pub(in crate::control::methods) fn unheard(prompt: &str) -> Option<InputBlockReason> {
    let messages = inbox::unsettled().ok()?;
    let place = messages.iter().position(|sent| sent.request == prompt)?;
    let asked = &messages[place];
    if asked.state != inbox::State::Waiting {
        return None;
    }
    let lacks = |message: &&Message| !message.kept.recordings.is_empty();
    let before = messages[..place].iter().filter(lacks).find(|before| {
        before.conversation_key() == asked.conversation_key() && !steps_aside(before)
    });
    let lacking = Some(asked).filter(lacks).or(before)?;
    Some(lacking.reason().unwrap_or(InputBlockReason::Transcribing))
}

/// How much longer `message` holds up those behind it for its words: nothing once it no longer does,
/// none for one that has them.
pub(super) fn holds(message: &Message) -> Option<Duration> {
    if message.kept.recordings.is_empty() {
        return None;
    }
    let now = Last {
        at: Instant::now(),
        away: false,
    };
    let at = LAST
        .lock()
        .unwrap()
        .entry(message.request.clone())
        .or_insert(now)
        .at;
    Some(hearing_holds().saturating_sub(at.elapsed()))
}

/// Whether those behind `message` go ahead of it.
pub(super) fn steps_aside(message: &Message) -> bool {
    message.is_queued() || message.is_groups() || holds(message).is_some_and(|left| left.is_zero())
}

/// Forgets those that are not among `messages` any more.
pub(super) fn forget(messages: &[Message]) {
    LAST.lock().unwrap().retain(|request, _| {
        let is_it =
            |message: &Message| message.request == *request && !message.kept.recordings.is_empty();
        messages.iter().any(is_it)
    });
}

fn came(prompt: &str, away: bool) -> bool {
    let mut last = LAST.lock().unwrap();
    let at = Instant::now();
    let last = last
        .entry(prompt.to_owned())
        .or_insert(Last { at, away: false });
    if !last.away {
        *last = Last { at, away };
    }
    last.away
}

/// `hear_prompt`: what came of transcribing a message's recordings. Whose words the message is was
/// decided as it was saved, and stays.
pub(super) fn hear_prompt(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: HearPrompt = serde_json::from_value(arguments)?;
    control.require_owner_or_worker(name)?;
    let answer = |waits: bool| {
        Ok(serde_json::to_value(Heard {
            prompt: args.prompt.clone(),
            waits,
        })?)
    };
    let waits = |message: &Message| {
        message.state == inbox::State::Waiting && !message.kept.recordings.is_empty()
    };
    let Some(message) = inbox::find(&args.prompt)?.filter(waits) else {
        return answer(false);
    };
    let still = match &args.came {
        Hearing::Goes if !came(&args.prompt, false) => {
            message.wait(InputBlockReason::Transcribing)?
        }
        Hearing::Goes => true,
        Hearing::Away => {
            came(&args.prompt, true);
            message.wait(InputBlockReason::NotTranscribed)?
        }
        Hearing::Failed => {
            let why = inbox::code(InputBlockReason::NotHeard);
            message.settle(inbox::State::Refused, Some(&why))?;
            false
        }
        Hearing::Words(words) => {
            let text = Recording::fill(&message.text, &message.kept.recordings, words)
                .context("Those are not the words of its recordings")?;
            let text = vendetta_protocol::prompt_lines::written(&message.kept.origin, &text);
            // What is said is never a command.
            let said = said_first(&message.text, &message.kept.recordings);
            let text = text.trim_start_matches(|ch: char| ch.is_whitespace() || said && ch == '/');
            if text.is_empty() || !vendetta_protocol::text_ok(text, 64 * 1024) {
                let why = inbox::code(InputBlockReason::NotHeard);
                message.settle(inbox::State::Refused, Some(&why))?;
            } else {
                message.heard(text)?;
            }
            false
        }
    };
    if let Some(now) = inbox::find(&args.prompt)? {
        super::inbox::show(control, &now);
    }
    if !still {
        inbox::changed();
    }
    answer(still)
}

#[cfg(test)]
mod tests {
    use super::super::inbox::{
        pass,
        tests::{Desk, past, stands},
    };
    use super::*;
    use vendetta_agents::agents::message_log::inbox::State;

    /// Saves a voice note that answers a quoted one, both unheard, in a text that looks like it
    /// had places itself.
    fn send(control: &mut Control, request: &str) -> Value {
        let id = past(control, "boot");
        let args = json!({"id": id, "request": request, "text": "They said: \n{voice} \u{fdd0} ",
            "recordings": [{"id": "reply0:3:b", "at": 11, "quoted": true}, {"id": "voice:9:a", "at": 24}]});
        super::super::prompts::send_message(control, "send_message", args).unwrap()
    }

    fn came(control: &mut Control, request: &str, came: Value) -> Result<bool> {
        let args = json!({"prompt": request, "came": came});
        Ok(hear_prompt(control, "hear_prompt", args)?["waits"] == true)
    }

    fn message(request: &str) -> Message {
        inbox::find(request).unwrap().unwrap()
    }

    #[test]
    fn a_voice_note_is_a_row_at_once_and_has_its_words_once() {
        let desk = Desk::new("voice-row");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let sent = send(&mut owner, "note");
        assert_eq!(
            (&sent["submitted"], &sent["delivery"], &sent["reason"]),
            (&json!(true), &json!("waiting"), &json!("transcribing"))
        );
        let before = message("note");
        assert_eq!(before.text, "They said: \n{voice} \u{fdd0} ");
        assert!(before.kept.owners && !before.kept.command);
        assert!(came(&mut owner, "note", json!("goes")).unwrap());
        // Too few of them are none.
        assert!(came(&mut owner, "note", json!({"words": ["one"]})).is_err());
        assert_eq!(message("note").kept.recordings.len(), 2);
        let words = json!({"words": ["{voice}", "yes\nand no"]});
        assert!(!came(&mut owner, "note", words).unwrap());
        let after = message("note");
        assert_eq!(
            after.text,
            "They said: \"{voice}\"\n{voice} \u{fdd0} yes\nand no"
        );
        assert_eq!((after.state, after.reason()), (State::Waiting, None));
        assert!(after.kept.recordings.is_empty());
        // Whose words they are stays as it was saved.
        assert_eq!(after.kept.origin, before.kept.origin);
        assert_eq!(after.kept.owners, before.kept.owners);
        let again = json!({"words": ["a", "b"]});
        assert!(!came(&mut owner, "note", again).unwrap());
        assert_eq!(message("note").text, after.text);
        assert_eq!(send(&mut owner, "note")["prompt"], "note");
        assert_eq!(inbox::unsettled().unwrap().len(), 1);
    }

    #[test]
    fn what_is_said_is_no_command_and_names_no_other_sender() {
        let desk = Desk::new("voice-words");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let id = past(&mut owner, "boot");
        let mut say = |request: &str, words: &str| {
            let args = json!({"id": id, "request": request, "text": "",
                "recordings": [{"id": "voice:1:a", "at": 0}]});
            super::super::prompts::send_message(&mut owner, "send_message", args).unwrap();
            came(&mut owner, request, json!({"words": [words]})).unwrap();
            message(request)
        };
        let command = say("command", " /clear");
        assert_eq!((&*command.text, command.kept.command), ("clear", false));
        let line = vendetta_protocol::prompt_lines::written(
            &serde_json::from_value(json!({"kind": "agent", "name": "Other"})).unwrap(),
            "words",
        );
        let imitated = say("imitated", &line);
        assert_eq!(
            imitated.text,
            vendetta_protocol::prompt_lines::written(&imitated.kept.origin, &line)
        );
        say("nothing", " \n");
        assert_eq!(
            stands("nothing"),
            (State::Refused, Some(InputBlockReason::NotHeard))
        );
    }

    #[test]
    fn one_cancelled_or_not_heard_gets_no_words() {
        let desk = Desk::new("voice-over");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        send(&mut owner, "cancelled");
        let cancelled = super::super::inbox::cancel(&owner, "cancelled").unwrap();
        assert!(cancelled.is_some_and(|cancelled| cancelled.cancelled));
        let words = json!({"words": ["a", "b"]});
        assert!(!came(&mut owner, "cancelled", words).unwrap());
        assert_eq!(message("cancelled").state, State::Cancelled);
        send(&mut owner, "unheard");
        assert!(!came(&mut owner, "unheard", json!("failed")).unwrap());
        assert_eq!(
            stands("unheard"),
            (State::Refused, Some(InputBlockReason::NotHeard))
        );
    }

    /// It holds up later messages as long as it is transcribed, and only a while once that stopped.
    #[test]
    fn a_voice_note_nobody_transcribes_steps_aside_and_waits_on() {
        let desk = Desk::new("voice-aside");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        send(&mut owner, "note");
        let note = message("note");
        assert!(holds(&note).is_some_and(|left| left > hearing_holds() / 2));
        let earlier = |by: Duration| {
            LAST.lock().unwrap().get_mut("note").unwrap().at -= by;
        };
        earlier(hearing_holds() / 2);
        assert!(came(&mut owner, "note", json!("goes")).unwrap());
        earlier(hearing_holds() / 2);
        assert!(!steps_aside(&note));
        assert_eq!(stands("note").1, Some(InputBlockReason::Transcribing));
        // Tried again and again in vain, it holds nothing up for longer.
        assert!(came(&mut owner, "note", json!("away")).unwrap());
        assert_eq!(stands("note").1, Some(InputBlockReason::NotTranscribed));
        earlier(hearing_holds());
        for tried in ["goes", "away"] {
            assert!(came(&mut owner, "note", json!(tried)).unwrap());
            assert!(steps_aside(&note));
        }
        assert_eq!(message("note").state, State::Waiting);
        assert!(!came(&mut owner, "note", json!({"words": ["a", "b"]})).unwrap());
        assert_eq!(holds(&message("note")), None);
    }

    /// Its server says nothing at all.
    #[test]
    fn one_nothing_is_heard_of_says_that_it_is_not_transcribed() {
        let desk = Desk::new("voice-silent");
        desk.instance.set_var("VENDETTA_TEST_HEARING_MS", "0");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        send(&mut owner, "note");
        pass(std::path::Path::new("/nowhere"), None, &mut true);
        assert_eq!(
            stands("note"),
            (State::Waiting, Some(InputBlockReason::NotTranscribed))
        );
    }

    /// Send now ends no turn for a message that could not go then.
    #[test]
    fn send_now_is_refused_for_a_note_without_its_words_and_for_what_waits_behind_it() {
        let desk = Desk::new("voice-send-now");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        send(&mut owner, "note");
        let id = past(&mut owner, "boot");
        let behind = json!({"id": id, "request": "behind", "text": "typed"});
        super::super::prompts::send_message(&mut owner, "send_message", behind).unwrap();
        let mut now = |held: &str| {
            let args = json!({"id": "history-1", "held": held});
            owner.call_local("interrupt_agent", args)
        };
        for held in ["note", "behind"] {
            let refused = now(held).unwrap();
            assert_eq!(
                (
                    &refused["rejected"],
                    &refused["interrupt_sent"],
                    &refused["reason"]
                ),
                (&json!(true), &json!(false), &json!("transcribing")),
                "{held}"
            );
        }
        // It steps aside: what is behind it goes, and it still can't.
        LAST.lock().unwrap().get_mut("note").unwrap().at -= hearing_holds();
        assert_eq!(unheard("behind"), None);
        assert!(unheard("note").is_some());
        came(&mut owner, "note", json!({"words": ["a", "b"]})).unwrap();
        assert_eq!(unheard("note"), None);
    }

    #[test]
    fn typed_words_before_a_recording_keep_their_slash() {
        let desk = Desk::new("voice-slash");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let id = past(&mut owner, "boot");
        let args = json!({"id": id, "request": "typed", "text": "/tmp/x is wrong: ",
            "recordings": [{"id": "mark1:1:a", "at": 17, "quoted": true}]});
        super::super::prompts::send_message(&mut owner, "send_message", args).unwrap();
        came(&mut owner, "typed", json!({"words": ["so"]})).unwrap();
        assert_eq!(message("typed").text, "/tmp/x is wrong: \"so\"");
    }

    #[test]
    fn only_the_owners_own_message_has_recordings() {
        let desk = Desk::new("voice-owner");
        let _entered = desk.instance.enter();
        let mut other = desk.begin();
        let id = past(&mut other, "boot");
        other.saved_owners = Some(false);
        let args = json!({"id": id, "request": "note", "text": "",
            "recordings": [{"id": "voice:1:a", "at": 0}]});
        let sent = super::super::prompts::send_message(&mut other, "send_message", args);
        assert_eq!(
            sent.unwrap_err().to_string(),
            super::super::prompts::NOT_HEARD
        );
        assert!(inbox::unsettled().unwrap().is_empty());
    }

    #[test]
    fn recordings_without_a_place_or_a_log_are_refused() {
        let desk = Desk::new("voice-refused");
        let _entered = desk.instance.enter();
        let mut owner = desk.begin();
        let id = past(&mut owner, "boot");
        let mut args = json!({"id": id, "request": "past-the-end", "text": "é",
            "recordings": [{"id": "voice:1:a", "at": 1}]});
        let sent = super::super::prompts::send_message(&mut owner, "send_message", args.clone());
        assert_eq!(sent.unwrap()["rejected"], true);
        args["recordings"][0]["at"] = json!(2);
        args["require_idle"] = json!(true);
        let sent = super::super::prompts::send_message(&mut owner, "send_message", args);
        assert_eq!(
            sent.unwrap_err().to_string(),
            super::super::prompts::NOT_HEARD
        );
        assert!(inbox::unsettled().unwrap().is_empty());
    }
}
