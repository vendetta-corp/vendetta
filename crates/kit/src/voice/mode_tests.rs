//! Voice mode against the chat engine, with frames as the router sends them.
use super::*;
use serde_json::{Value, json};

const TOPIC: &str = "t-master";

/// The chat, voice mode in it, and the app as a test plays it: it does what
/// each call returns at once, the microphone starting and the tone playing
/// as soon as asked.
struct Line {
    chat: Chat,
    voice: VoiceMode,
    seq: u64,
    next: u64,
    ts: i64,
    listening: bool,
    speaking: Option<String>,
    spoken_text: Option<String>,
    sent: Vec<String>,
    monitoring: bool,
    /// What `Intercept` answers.
    handles: bool,
    /// The words the device heard this turn; none where it recognizes none.
    words: Option<String>,
    log: Vec<String>,
}

impl Line {
    fn new(options: VoiceModeOptions) -> Line {
        Line::started_at(options, "idle")
    }

    /// Voice mode that starts while the agent is in `state`.
    fn started_at(options: VoiceModeOptions, state: &str) -> Line {
        let mut line = Line {
            chat: Chat::new(),
            voice: VoiceMode::new(Some(TOPIC.into()), options),
            seq: 1,
            next: 1000,
            ts: 1_700_000_000_000,
            listening: false,
            speaking: None,
            spoken_text: None,
            sent: Vec::new(),
            monitoring: false,
            handles: false,
            words: None,
            log: Vec::new(),
        };
        line.chat.apply(
            &json!({"type": "snapshot", "epoch": "a", "seq": 1, "groups": [], "messages": [], "queues": [],
            "root_read": "0", "list": {"sections": []}, "topics": [topic(state)]}),
        );
        line.chat.take_changes();
        let actions = line.voice.start(&line.chat, line.ts as f64);
        line.run(actions);
        line
    }

    fn frame(&mut self, mut frame: Value) {
        self.seq += 1;
        frame["seq"] = self.seq.into();
        self.chat.apply(&frame);
        self.chat.take_changes();
        let actions = self.voice.update(&self.chat);
        self.run(actions);
    }

    fn run(&mut self, actions: Vec<VoiceModeAction>) {
        for action in actions {
            self.log.push(format!("{action:?}"));
            let more = match action {
                VoiceModeAction::StartMic { attempt } => {
                    self.listening = true;
                    let recognizes = self.words.is_some();
                    self.voice.mic_started(attempt, true, recognizes)
                }
                VoiceModeAction::CancelMic | VoiceModeAction::CloseMic => {
                    self.listening = false;
                    vec![]
                }
                VoiceModeAction::FinishMic { .. } => {
                    let note = std::mem::take(&mut self.listening);
                    let words = self.words.clone();
                    self.voice.finished(&self.chat, note, words)
                }
                VoiceModeAction::Monitor { on } => {
                    self.monitoring = on;
                    vec![]
                }
                VoiceModeAction::StopSpeaker => {
                    self.speaking = None;
                    vec![]
                }
                VoiceModeAction::Speak { id, text, .. } => {
                    self.speaking = Some(id);
                    self.spoken_text = Some(text);
                    vec![]
                }
                VoiceModeAction::Tone { attempt } => self.voice.tone_done(attempt),
                VoiceModeAction::Transcribe => self.voice.transcribed(Some("stop".into())),
                VoiceModeAction::Intercept { .. } => {
                    let handled = self.handles;
                    self.voice.intercepted(&self.chat, handled)
                }
                VoiceModeAction::SendVoice | VoiceModeAction::SendText { .. } => {
                    let client = format!("c{}", self.sent.len() + 1);
                    self.sent.push(client.clone());
                    self.chat.add_outgoing(
                        &client,
                        &json!({"topic": TOPIC, "kind": "voice", "ts": self.ts}),
                    );
                    self.chat.take_changes();
                    let ts = self.ts as f64;
                    self.voice.posted(&self.chat, Some(client), ts)
                }
                VoiceModeAction::ListenMuted => self.voice.listen_muted(),
                _ => vec![],
            };
            self.run(more);
        }
    }

    /// The owner speaks, then pauses.
    fn say(&mut self, seconds: f64) {
        let actions = self.voice.heard();
        self.run(actions);
        let actions = self.voice.input_ended(seconds);
        self.run(actions);
    }

    /// The last word of the reading was heard.
    fn heard_all(&mut self) {
        self.speaking = None;
        let actions = self.voice.spoke(&self.chat);
        self.run(actions);
    }

    fn stamp(&mut self) -> (String, i64) {
        self.next += 1;
        self.ts += 1000;
        (self.next.to_string(), self.ts)
    }

    fn agent(&mut self, state: &str) {
        self.frame(json!({"type": "topic", "topic": topic(state)}));
    }

    /// The server's copy of the last note, accepted.
    fn echo(&mut self) {
        let (id, ts) = self.stamp();
        let client = self.sent.last().unwrap().clone();
        self.frame(json!({"type": "message", "message": {"id": id, "topic": TOPIC, "from": "owner", "ts": ts,
            "kind": "voice", "format": "plain", "text": "", "client_id": client, "delivery": "accepted"}}));
    }

    fn reply(&mut self, text: &str) -> String {
        let (id, ts) = self.stamp();
        self.frame(json!({"type": "message", "message": {"id": id, "topic": TOPIC, "from": "agent", "ts": ts,
            "kind": "text", "format": "markdown", "text": text}}));
        id
    }

    fn phase(&self) -> VoiceModePhase {
        self.voice.phase()
    }

    fn read(&self) -> Vec<String> {
        self.voice.view().read
    }
}

fn topic(state: &str) -> Value {
    json!({"id": TOPIC, "title": "Master", "state": state, "created_ms": 1, "master": true, "read": "0",
        "ephemeral": false, "group": "g1", "kept": false, "manager": false, "muted": false, "reload_pending": false})
}

#[test]
fn reads_a_reply_after_the_agent_ran_and_listens_again() {
    let mut line = Line::new(VoiceModeOptions::default());
    assert!(line.listening);
    line.say(3.0);
    assert_eq!(line.sent.len(), 1);
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
    line.echo();
    line.agent("running");
    let id = line.reply("Two agents need you.");
    assert_eq!(line.read(), vec![id.clone()]);
    assert_eq!(line.speaking.as_deref(), Some(id.as_str()));
    assert!(!line.listening, "the microphone stops while it reads");
    line.agent("idle");
    line.heard_all();
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    assert!(line.listening);
}

#[test]
fn a_reply_after_the_agent_went_quiet_is_read_before_the_owner_speaks() {
    let mut line = Line::new(VoiceModeOptions::default());
    line.say(3.0);
    line.echo();
    line.agent("running");
    line.agent("idle");
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    let id = line.reply("Done.");
    assert_eq!(line.read(), vec![id]);
    assert!(!line.listening);
}

#[test]
fn a_manager_whose_team_works_has_ended_its_turn() {
    let mut line = Line::new(VoiceModeOptions::default());
    line.say(3.0);
    line.echo();
    line.agent("running");
    line.agent("team_working");
    assert_eq!(line.phase(), VoiceModePhase::Listening);
}

#[test]
fn an_edited_reply_is_read_once() {
    let mut line = Line::new(VoiceModeOptions::default());
    line.say(3.0);
    line.echo();
    let id = line.reply("Deploy waits.");
    line.frame(
        json!({"type": "edit", "message": {"id": id, "topic": TOPIC, "from": "agent", "ts": line.ts,
        "kind": "text", "format": "markdown", "text": "Deploy waits on approval.", "rev": 2}}),
    );
    line.heard_all();
    assert_eq!(line.read(), vec![id]);
}

#[test]
fn a_refused_note_is_said_and_the_line_listens_again() {
    let mut line = Line::new(VoiceModeOptions::default());
    line.say(3.0);
    line.echo();
    let id = line.next.to_string();
    line.frame(json!({"type": "outcome", "topic": TOPIC, "id": id, "outcome": "rejected", "reason": "Transcribing failed."}));
    assert_eq!(line.spoken_text.as_deref(), Some(REFUSED_NOTICE));
    line.heard_all();
    assert!(line.listening);
}

#[test]
fn approval_and_questions_take_the_screen() {
    let mut line = Line::new(VoiceModeOptions::default());
    line.say(3.0);
    line.echo();
    line.agent("approval");
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    assert_eq!(line.spoken_text.as_deref(), Some(APPROVAL_NOTICE));
    line.agent("running");
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
}

#[test]
fn a_short_word_handled_here_is_never_sent() {
    let mut line = Line::new(VoiceModeOptions {
        intercept: true,
        ..Default::default()
    });
    line.words = Some("mute".into());
    line.handles = true;
    line.say(1.0);
    assert!(line.sent.is_empty());
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    // Longer than a word: it goes.
    line.say(8.0);
    assert_eq!(line.sent.len(), 1);
}

#[test]
fn where_the_device_hears_no_words_vendetta_transcribes_and_it_goes_as_text() {
    let mut line = Line::new(VoiceModeOptions {
        intercept: true,
        transcribe: true,
        ..Default::default()
    });
    line.say(1.0);
    assert!(line.log.iter().any(|a| a == "Transcribe"));
    assert!(line.log.iter().any(|a| a.starts_with("SendText")));
}

#[test]
fn muted_the_line_reads_nothing_and_reads_what_waited_on_unmute() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        ..Default::default()
    });
    let actions = line.voice.set_muted(&line.chat, true);
    line.run(actions);
    assert!(!line.listening);
    let id = line.reply("Build is green.");
    assert_eq!(line.voice.view().waiting, 1);
    assert!(line.read().is_empty());
    let actions = line.voice.set_muted(&line.chat, false);
    line.run(actions);
    assert_eq!(line.read(), vec![id]);
}

#[test]
fn muted_the_device_still_hears_unmute() {
    let mut line = Line::new(VoiceModeOptions {
        listen_muted: true,
        ..Default::default()
    });
    line.words = Some("unmute".into());
    let actions = line.voice.set_muted(&line.chat, true);
    line.run(actions);
    assert!(line.listening);
    let actions = line.voice.input_ended(1.0);
    line.run(actions);
    assert!(
        line.log
            .iter()
            .any(|a| a.contains("HeardWhileMuted") && a.contains("unmute"))
    );
    assert!(line.listening, "it listens on while muted");
    assert!(line.sent.is_empty());
}

#[test]
fn an_open_line_reads_what_nobody_asked_for_after_a_tone() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        earcon: true,
        barge_in: true,
        ..Default::default()
    });
    let id = line.reply("Deploy finished.");
    assert_eq!(line.read(), vec![id]);
    assert!(line.log.iter().any(|a| a.starts_with("Tone")));
    assert!(line.monitoring);
    // The owner speaks over it: it stops and their turn goes on.
    let actions = line.voice.barged_in();
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    assert!(line.speaking.is_none());
}

#[test]
fn an_agent_that_needs_the_owner_cuts_in_and_the_reply_is_read_again() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        ..Default::default()
    });
    let id = line.reply("A long reply.");
    let actions = line
        .voice
        .announce(&line.chat, "need".into(), "Deploy needs you.".into());
    line.run(actions);
    assert_eq!(line.speaking.as_deref(), Some("need"));
    line.heard_all();
    assert_eq!(line.read(), vec![id.clone(), "need".into(), id]);
}

#[test]
fn a_reply_the_owner_talks_over_stays_on_screen() {
    let mut line = Line::new(VoiceModeOptions::default());
    line.say(3.0);
    line.echo();
    line.agent("running");
    line.agent("idle");
    let actions = line.voice.heard();
    line.run(actions);
    line.reply("Done.");
    assert!(line.read().is_empty());
    assert_eq!(line.voice.view().waiting, 0);
}

#[test]
fn a_microphone_that_will_not_start_pauses_and_says_so() {
    let mut voice = VoiceMode::new(Some(TOPIC.into()), VoiceModeOptions::default());
    let chat = Chat::new();
    let actions = voice.start(&chat, 0.0);
    let VoiceModeAction::StartMic { attempt } = actions
        .iter()
        .find(|a| matches!(a, VoiceModeAction::StartMic { .. }))
        .unwrap()
        .clone()
    else {
        unreachable!()
    };
    let actions = voice.mic_started(attempt, false, false);
    assert!(actions.contains(&VoiceModeAction::MicFailed));
    assert_eq!(voice.phase(), VoiceModePhase::Paused);
}

/// Muted while what was said is on its way: it still goes, and the line stays muted
/// until unmute, the reply waiting.
fn muted_while_on_its_way(line: &mut Line, result: impl FnOnce(&mut Line) -> Vec<VoiceModeAction>) {
    let actions = line.voice.set_muted(&line.chat, true);
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Muted);
    let actions = result(line);
    line.run(actions);
    assert_eq!(line.sent.len(), 1, "what was said goes");
    assert_eq!(line.phase(), VoiceModePhase::Muted);
    assert!(!line.listening, "nothing listens while muted");
    line.echo();
    line.agent("running");
    let id = line.reply("Done.");
    assert_eq!(line.phase(), VoiceModePhase::Muted);
    assert!(line.read().is_empty());
    let actions = line.voice.set_muted(&line.chat, false);
    line.run(actions);
    assert_eq!(line.read(), vec![id]);
}

#[test]
fn muted_while_the_microphone_finishes_what_was_said_goes_and_the_line_stays_muted() {
    let mut line = Line::new(VoiceModeOptions::default());
    let actions = line.voice.heard();
    line.run(actions);
    // The finish is the app's, still running.
    let actions = line.voice.input_ended(8.0);
    assert!(
        actions
            .iter()
            .any(|a| matches!(a, VoiceModeAction::FinishMic { .. }))
    );
    muted_while_on_its_way(&mut line, |line| {
        line.voice.finished(&line.chat, true, None)
    });
}

#[test]
fn muted_while_vendetta_transcribes_what_was_said_goes_and_the_line_stays_muted() {
    let mut line = Line::new(VoiceModeOptions {
        intercept: true,
        transcribe: true,
        ..Default::default()
    });
    let actions = line.voice.heard();
    line.run(actions);
    line.voice.input_ended(1.0);
    let actions = line.voice.finished(&line.chat, true, None);
    assert_eq!(actions, vec![VoiceModeAction::Transcribe]);
    muted_while_on_its_way(&mut line, |line| {
        line.voice.transcribed(Some("check the build".into()))
    });
}

#[test]
fn muted_while_a_word_is_intercepted_what_was_said_goes_and_the_line_stays_muted() {
    let mut line = Line::new(VoiceModeOptions {
        intercept: true,
        ..Default::default()
    });
    line.words = Some("hello".into());
    let actions = line.voice.heard();
    line.run(actions);
    line.voice.input_ended(1.0);
    let actions = line.voice.finished(&line.chat, true, Some("hello".into()));
    assert!(matches!(
        actions.as_slice(),
        [VoiceModeAction::Intercept { .. }]
    ));
    muted_while_on_its_way(&mut line, |line| line.voice.intercepted(&line.chat, false));
}

/// The turn speech began in.
fn spoken_turn(actions: &[VoiceModeAction]) -> Option<u32> {
    actions.iter().find_map(|a| match a {
        VoiceModeAction::SpeechBegan { turn } => Some(*turn),
        _ => None,
    })
}

#[test]
fn words_are_told_apart_by_the_turn_they_were_said_in() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        intercept: true,
        transcribe: true,
        barge_in: true,
        ..Default::default()
    });
    let first = spoken_turn(&line.voice.heard()).expect("speech began");
    line.voice.input_ended(1.0);
    let actions = line.voice.finished(&line.chat, true, None);
    assert_eq!(actions, vec![VoiceModeAction::Transcribe]);
    // While Vendetta makes that out, something is read and the owner speaks over it.
    let actions = line
        .voice
        .say(&line.chat, "note".into(), "Deploy needs you.".into());
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Speaking);
    let second = spoken_turn(&line.voice.barged_in()).expect("speech began over the reading");
    assert_ne!(first, second);
    // Noticed again in the same turn, it is that turn's.
    assert_eq!(spoken_turn(&line.voice.heard()), Some(second));
    assert_eq!(
        line.voice.transcribed(Some("allow".into())),
        vec![VoiceModeAction::Intercept {
            text: "allow".into(),
            turn: first
        }]
    );
    line.voice.intercepted(&line.chat, true);
    line.voice.input_ended(1.0);
    let actions = line.voice.finished(&line.chat, true, Some("deny".into()));
    assert_eq!(
        actions,
        vec![VoiceModeAction::Intercept {
            text: "deny".into(),
            turn: second
        }]
    );
}

/// Command mode's line where the device hears no words, with the owner's first turn on its way to
/// being transcribed and a second one ended over the notice read meanwhile.
fn second_turn_ended() -> Line {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        intercept: true,
        transcribe: true,
        barge_in: true,
        overhear: true,
        ..Default::default()
    });
    speaking_again(&mut line);
    let actions = line.voice.input_ended(2.0);
    assert_eq!(actions, vec![], "the turn before has no words yet");
    line
}

/// The first turn is being transcribed and the owner speaks again, over a notice.
fn speaking_again(line: &mut Line) {
    line.voice.heard();
    line.voice.input_ended(1.0);
    line.listening = false;
    let actions = line.voice.finished(&line.chat, true, None);
    assert_eq!(actions, vec![VoiceModeAction::Transcribe]);
    let actions = line
        .voice
        .say(&line.chat, "note".into(), "Deploy needs you.".into());
    line.run(actions);
    line.listening = true;
    let actions = line.voice.barged_in();
    line.run(actions);
    line.log.clear();
}

/// What the line was asked to do of `kinds`, in order.
fn asked(line: &Line, kinds: &[&str]) -> Vec<String> {
    line.log
        .iter()
        .filter(|a| kinds.iter().any(|k| a.starts_with(k)))
        .map(|a| {
            a.split([' ', '{'])
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        })
        .collect()
}

const SENDS: [&str; 6] = [
    "Intercept",
    "SendText",
    "SendVoice",
    "FinishMic",
    "Transcribe",
    "CancelMic",
];

#[test]
fn a_turn_that_ended_while_the_one_before_was_transcribed_goes_right_after_it() {
    let mut line = second_turn_ended();
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    // The first as its words, then the second, nothing dropped between them.
    assert_eq!(
        asked(&line, &SENDS),
        [
            "Intercept",
            "SendText",
            "FinishMic",
            "Transcribe",
            "Intercept",
            "SendText"
        ]
    );
    assert_eq!(line.sent.len(), 2);
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
    // Once: neither a frame nor a call sends it again.
    line.echo();
    line.agent("running");
    let actions = line.voice.transcribed(Some("again".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
}

#[test]
fn a_due_turn_goes_after_one_that_could_not_be_transcribed_or_sent() {
    let mut line = second_turn_ended();
    let actions = line.voice.transcribed(None);
    assert_eq!(actions, vec![VoiceModeAction::SendVoice]);
    // The first could not go: the second still does.
    let actions = line.voice.posted(&line.chat, None, 0.0);
    assert!(
        matches!(actions.last(), Some(VoiceModeAction::FinishMic { .. })),
        "{actions:?}"
    );
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
}

#[test]
fn a_due_turn_goes_after_a_word_handled_here_and_before_its_answer() {
    let mut line = second_turn_ended();
    let actions = line.voice.transcribed(Some("what waits".into()));
    assert!(matches!(
        actions.as_slice(),
        [VoiceModeAction::Intercept { .. }]
    ));
    // Handling it reads an answer back.
    let actions = line
        .voice
        .say(&line.chat, "answer".into(), "Two approvals wait.".into());
    assert_eq!(actions, vec![], "the owner's next turn is not dropped");
    let actions = line.voice.intercepted(&line.chat, true);
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
    assert_eq!(line.speaking.as_deref(), Some("answer"));
}

#[test]
fn a_due_turn_overheard_while_the_agent_works_goes_too() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        intercept: true,
        transcribe: true,
        overhear: true,
        ..Default::default()
    });
    line.agent("running");
    line.voice.heard();
    line.voice.input_ended(1.0);
    line.listening = false;
    line.voice.finished(&line.chat, true, None);
    // The notice read meanwhile ends, and the line overhears the working agent.
    let actions = line
        .voice
        .say(&line.chat, "note".into(), "Deploy needs you.".into());
    line.run(actions);
    line.heard_all();
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
    line.voice.heard();
    assert_eq!(line.voice.input_ended(1.0), vec![]);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
}

#[test]
fn the_turn_before_goes_without_taking_the_one_being_said() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        intercept: true,
        transcribe: true,
        barge_in: true,
        overhear: true,
        ..Default::default()
    });
    speaking_again(&mut line);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    assert_eq!(
        asked(&line, &["StartMic", "CancelMic", "FinishMic"]),
        [""; 0],
        "what the owner is saying is still recorded"
    );
    let actions = line.voice.input_ended(8.0);
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
}

#[test]
fn the_turn_before_goes_without_cutting_off_what_is_read() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        intercept: true,
        transcribe: true,
        barge_in: true,
        ..Default::default()
    });
    line.voice.heard();
    line.voice.input_ended(1.0);
    line.voice.finished(&line.chat, true, None);
    let actions = line
        .voice
        .say(&line.chat, "note".into(), "Deploy needs you.".into());
    line.run(actions);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
    assert_eq!(line.phase(), VoiceModePhase::Speaking);
    assert!(line.monitoring, "the owner may still speak over it");
    line.agent("running");
    line.heard_all();
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
}

#[test]
fn an_agent_that_goes_quiet_takes_no_words_from_the_owner() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        overhear: true,
        ..Default::default()
    });
    line.say(3.0);
    line.echo();
    line.agent("running");
    let actions = line.voice.heard();
    line.run(actions);
    line.log.clear();
    line.agent("idle");
    assert_eq!(asked(&line, &["StartMic", "CancelMic"]), [""; 0]);
    let actions = line.voice.input_ended(8.0);
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
    // Overheard with nothing to send, the line then listens: the agent is done.
    line.echo();
    line.agent("running");
    let actions = line.voice.heard();
    line.run(actions);
    line.agent("idle");
    line.listening = false;
    let actions = line.voice.input_ended(1.0);
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
    assert_eq!(line.phase(), VoiceModePhase::Listening);
}

/// A mute or the end drops the turn being recorded, due or not.
#[test]
fn a_due_turn_dropped_with_its_recording_never_goes() {
    let mut line = second_turn_ended();
    let actions = line.voice.set_muted(&line.chat, true);
    line.run(actions);
    let actions = line.voice.set_muted(&line.chat, false);
    line.run(actions);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 1, "muted: only the first goes");
    assert!(asked(&line, &["FinishMic"]).is_empty());

    let mut line = second_turn_ended();
    let actions = line.voice.end();
    line.run(actions);
    let actions = line.voice.transcribed(Some("check the build".into()));
    assert_eq!(
        actions,
        vec![VoiceModeAction::SendText {
            text: "check the build".into()
        }]
    );
    line.run(actions);
    assert_eq!(line.sent.len(), 1, "ended: only the first goes");
}

#[test]
fn unmute_said_while_the_turn_before_is_transcribed_is_heard() {
    let mut line = Line::new(VoiceModeOptions {
        intercept: true,
        transcribe: true,
        listen_muted: true,
        ..Default::default()
    });
    line.voice.heard();
    line.voice.input_ended(1.0);
    line.voice.finished(&line.chat, true, None);
    line.words = Some("unmute".into());
    let actions = line.voice.set_muted(&line.chat, true);
    line.run(actions);
    assert_eq!(line.voice.input_ended(1.0), vec![]);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
    assert!(
        line.log
            .iter()
            .any(|a| a.contains("HeardWhileMuted") && a.contains("unmute"))
    );
}

/// Whether the device's words start over, what is still being heard kept.
fn words_begin(actions: &[VoiceModeAction]) -> bool {
    actions.contains(&VoiceModeAction::WordsBegin { keep: true })
}

#[test]
fn a_turns_words_begin_as_its_speech_is_noticed() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        intercept: true,
        barge_in: true,
        ..Default::default()
    });
    // What the device made out with no speech noticed goes; noticed again, the turn's own words stay.
    assert!(words_begin(&line.voice.heard()));
    assert!(!words_begin(&line.voice.heard()));
    let actions = line
        .voice
        .say(&line.chat, "note".into(), "Deploy needs you.".into());
    line.run(actions);
    line.voice.input_ended(1.0);
    let actions = line.voice.finished(&line.chat, true, Some("deny".into()));
    line.run(actions);
    let actions = line.voice.intercepted(&line.chat, true);
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Speaking);
    assert!(words_begin(&line.voice.barged_in()));
    assert!(!words_begin(&line.voice.heard()));
}

fn mic_attempt(actions: &[VoiceModeAction]) -> u32 {
    actions
        .iter()
        .find_map(|a| match a {
            VoiceModeAction::StartMic { attempt } => Some(*attempt),
            _ => None,
        })
        .expect("a start")
}

#[test]
fn a_microphone_that_starts_after_voice_mode_ended_is_closed() {
    let line = Line::new(VoiceModeOptions::default());
    let mut voice = VoiceMode::new(Some(TOPIC.into()), VoiceModeOptions::default());
    let attempt = mic_attempt(&voice.start(&line.chat, 0.0));
    voice.end();
    let actions = voice.mic_started(attempt, true, true);
    assert_eq!(actions, vec![VoiceModeAction::CloseMic]);
}

#[test]
fn a_microphone_start_cancelled_while_it_started_is_cancelled_again() {
    let line = Line::new(VoiceModeOptions::default());
    let mut voice = VoiceMode::new(Some(TOPIC.into()), VoiceModeOptions::default());
    let attempt = mic_attempt(&voice.start(&line.chat, 0.0));
    voice.set_muted(&line.chat, true);
    let actions = voice.mic_started(attempt, true, true);
    assert!(actions.contains(&VoiceModeAction::CancelMic));
    assert_eq!(voice.phase(), VoiceModePhase::Muted);
}

#[test]
fn a_stale_start_cancelled_during_a_reading_listens_for_the_owner_again() {
    let options = VoiceModeOptions {
        continuous: true,
        barge_in: true,
        ..Default::default()
    };
    let mut line = Line::new(options.clone());
    let mut voice = VoiceMode::new(Some(TOPIC.into()), options);
    let attempt = mic_attempt(&voice.start(&line.chat, 0.0));
    line.reply("Deploy finished.");
    let reading = voice.update(&line.chat);
    assert!(
        reading.contains(&VoiceModeAction::Monitor { on: true }),
        "{reading:?}"
    );
    assert_eq!(voice.phase(), VoiceModePhase::Speaking);
    let actions = voice.mic_started(attempt, true, false);
    let cancel = actions
        .iter()
        .position(|a| *a == VoiceModeAction::CancelMic);
    let monitor = actions
        .iter()
        .position(|a| *a == VoiceModeAction::Monitor { on: true });
    assert!(cancel.is_some() && monitor > cancel, "{actions:?}");
}

#[test]
fn a_stale_start_leaves_a_newer_pending_one_to_settle_the_microphone() {
    let options = VoiceModeOptions {
        listen_muted: true,
        ..Default::default()
    };
    let line = Line::new(options.clone());
    let mut voice = VoiceMode::new(Some(TOPIC.into()), options);
    let first = mic_attempt(&voice.start(&line.chat, 0.0));
    let second = mic_attempt(&voice.set_muted(&line.chat, true));
    assert_ne!(first, second);
    assert!(voice.mic_started(first, true, true).is_empty());
    assert!(voice.mic_started(second, true, true).is_empty());
}

#[test]
fn command_mode_reads_a_reply_without_the_agent_lines_that_show_as_rows() {
    let mut line = Line::new(VoiceModeOptions {
        continuous: true,
        narrows: true,
        ..Default::default()
    });
    let a = "a".repeat(32);
    line.reply(&format!(
        "Two agents are working; Deploy waits on you.\n\n[Deploy](vendetta://conversation/{a})"
    ));
    let spoken = line.spoken_text.clone().unwrap_or_default();
    assert!(spoken.contains("Deploy waits on you."), "{spoken}");
    assert!(
        !spoken.contains("Deploy. "),
        "the row's line is not read: {spoken}"
    );
    assert!(
        !spoken.ends_with("Deploy."),
        "the row's line is not read: {spoken}"
    );
}

/// Command mode's line where the device hears no words.
fn command_line() -> VoiceModeOptions {
    VoiceModeOptions {
        continuous: true,
        intercept: true,
        transcribe: true,
        barge_in: true,
        overhear: true,
        ..Default::default()
    }
}

fn say(line: &mut Line, id: &str) {
    let actions = line.voice.say(&line.chat, id.into(), format!("{id}."));
    line.run(actions);
}

#[test]
fn what_was_said_is_on_its_way_whatever_the_line_does_meanwhile() {
    let mut line = Line::new(command_line());
    assert!(!line.voice.view().on_way);
    line.voice.heard();
    line.voice.input_ended(1.0);
    line.listening = false;
    line.voice.finished(&line.chat, true, None);
    say(&mut line, "note");
    assert_eq!(line.phase(), VoiceModePhase::Speaking);
    assert!(
        line.voice.view().on_way,
        "a \"cancel\" may still be made out"
    );
    let actions = line.voice.transcribed(Some("cancel".into()));
    line.run(actions);
    assert!(!line.voice.view().on_way);
    let due = second_turn_ended();
    assert!(due.voice.view().on_way);
}

#[test]
fn speech_that_goes_on_after_its_pause_is_not_cut_off_by_the_turn_before_going() {
    let mut line = second_turn_ended();
    // The owner goes on while the turn waits.
    assert_eq!(line.voice.heard(), vec![]);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
    assert!(asked(&line, &["FinishMic", "CancelMic"]).is_empty());
    let actions = line.voice.input_ended(8.0);
    line.run(actions);
    assert_eq!(line.sent.len(), 2, "the whole of it, once");
    assert_eq!(asked(&line, &["FinishMic"]).len(), 1);
}

#[test]
fn send_now_before_speech_is_noticed_goes_after_the_turn_before() {
    let mut line = Line::new(command_line());
    line.voice.heard();
    line.voice.input_ended(1.0);
    line.listening = false;
    line.voice.finished(&line.chat, true, None);
    say(&mut line, "note");
    line.heard_all();
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    assert_eq!(line.voice.send_now(1.0), vec![]);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
}

#[test]
fn a_long_turn_goes_after_the_one_before_without_waiting_for_its_words() {
    let mut line = Line::new(command_line());
    speaking_again(&mut line);
    line.voice.input_ended(20.0);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(
        asked(&line, &SENDS),
        ["Intercept", "SendText", "FinishMic", "SendVoice"]
    );
}

#[test]
fn the_agent_needing_the_owner_drops_the_turn_being_recorded() {
    let mut line = second_turn_ended();
    line.agent("approval");
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
    assert!(asked(&line, &["FinishMic"]).is_empty());
    // Answered: the notice stops before the microphone opens.
    line.log.clear();
    line.agent("running");
    assert_eq!(
        asked(&line, &["StopSpeaker", "StartMic"]),
        ["StopSpeaker", "StartMic"]
    );
}

#[test]
fn a_late_start_of_the_microphone_leaves_a_due_turn() {
    let mut line = Line::new(command_line());
    line.voice.heard();
    line.voice.input_ended(1.0);
    line.listening = false;
    line.voice.finished(&line.chat, true, None);
    say(&mut line, "note");
    line.speaking = None;
    let actions = line.voice.spoke(&line.chat);
    let late = mic_attempt(&actions);
    line.voice.heard();
    line.voice.input_ended(1.0);
    line.listening = true;
    line.voice.mic_started(late, true, false);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
}

#[test]
fn an_answer_or_a_repeat_never_cuts_the_owner_off() {
    // Mid-sentence, listening.
    let mut line = Line::new(command_line());
    speaking_again(&mut line);
    say(&mut line, "answer");
    let actions = line.voice.repeat(&line.chat);
    line.run(actions);
    assert_eq!(asked(&line, &["CancelMic", "Speak"]), [""; 0]);
    let actions = line.voice.transcribed(None);
    line.run(actions);
    let actions = line.voice.input_ended(8.0);
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
    assert_eq!(line.speaking.as_deref(), Some("answer"));

    // Overheard while the agent works.
    let mut line = Line::new(command_line());
    say(&mut line, "first");
    line.agent("running");
    line.heard_all();
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
    line.voice.heard();
    line.log.clear();
    let actions = line.voice.repeat(&line.chat);
    line.run(actions);
    say(&mut line, "answer");
    assert_eq!(asked(&line, &["CancelMic", "Speak"]), [""; 0]);
    let actions = line.voice.input_ended(8.0);
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
}

#[test]
fn repeat_said_before_another_turn_is_read_after_it() {
    let mut line = Line::new(command_line());
    let id = line.reply("Deploy finished.");
    line.heard_all();
    line.voice.heard();
    line.voice.input_ended(1.0);
    line.listening = false;
    line.voice.finished(&line.chat, true, None);
    say(&mut line, "note");
    let actions = line.voice.barged_in();
    line.run(actions);
    line.listening = true;
    line.voice.input_ended(8.0);
    line.voice.transcribed(Some("repeat".into()));
    let actions = line.voice.repeat(&line.chat);
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    let actions = line.voice.intercepted(&line.chat, true);
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
    // What was read last, the note, again.
    assert_eq!(line.read(), vec![id, "note".to_owned(), "note".to_owned()]);
}

#[test]
fn an_answer_cancelled_before_it_was_read_is_never_read() {
    let mut line = second_turn_ended();
    line.voice.transcribed(Some("allow".into()));
    say(&mut line, "readback");
    line.voice.intercepted(&line.chat, true);
    // "cancel": the read-back goes, and it says so.
    let actions = line.voice.finished(&line.chat, true, Some("cancel".into()));
    assert!(matches!(
        actions.as_slice(),
        [VoiceModeAction::Intercept { .. }]
    ));
    let actions = line.voice.stop_reading(&line.chat);
    assert_eq!(
        actions,
        vec![VoiceModeAction::Read {
            id: "readback".into(),
            heard: false,
        }]
    );
    say(&mut line, "cancelled");
    let actions = line.voice.intercepted(&line.chat, true);
    line.run(actions);
    line.heard_all();
    let read = line.read();
    assert!(read.contains(&"cancelled".to_owned()) && !read.contains(&"readback".to_owned()));
}

fn refuse(line: &mut Line, client: &str) {
    line.next += 1;
    let id = line.next.to_string();
    line.frame(
        json!({"type": "message", "message": {"id": id, "topic": TOPIC, "from": "owner",
        "ts": line.ts, "kind": "voice", "format": "plain", "text": "", "client_id": client}}),
    );
    line.frame(json!({"type": "outcome", "topic": TOPIC, "id": id, "outcome": "rejected"}));
}

#[test]
fn a_refusal_of_either_of_two_quick_notes_is_told() {
    let mut line = second_turn_ended();
    let actions = line.voice.transcribed(None);
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
    refuse(&mut line, "c1");
    assert_eq!(line.speaking.as_deref(), Some("voice-refused-c1"));
    line.heard_all();
    refuse(&mut line, "c2");
    line.heard_all();
    let told = line.read();
    let refusals: Vec<_> = told.iter().filter(|id| id.contains("refused")).collect();
    assert_eq!(refusals, ["voice-refused-c1", "voice-refused-c2"]);
}

#[test]
fn an_open_line_keeps_what_waits_when_a_note_is_refused_or_the_screen_is_taken() {
    let mut line = Line::new(command_line());
    line.say(8.0);
    let first = line.reply("One.");
    let second = line.reply("Two.");
    assert_eq!(line.voice.view().waiting, 1);
    refuse(&mut line, "c1");
    line.agent("approval");
    line.agent("running");
    while line.speaking.is_some() {
        line.heard_all();
    }
    let read = line.read();
    for id in [first.as_str(), "voice-refused-c1", second.as_str()] {
        assert!(read.iter().any(|r| r == id), "{id} in {read:?}");
    }
}

#[test]
fn a_microphone_that_goes_starts_the_turn_over_on_the_next() {
    let mut line = Line::new(command_line());
    speaking_again(&mut line);
    // Headphones come off mid-sentence: what was recorded is gone, so nothing silent is sent for it.
    let actions = line.voice.mic_lost(&line.chat);
    line.run(actions);
    assert!(line.listening);
    assert!(!line.voice.view().heard);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
    // A turn the owner had finished goes all the same.
    let mut line = second_turn_ended();
    let actions = line.voice.mic_lost(&line.chat);
    line.run(actions);
    // Nothing hears them now, so the line does not say it does.
    assert_eq!(line.phase(), VoiceModePhase::Sending);
    assert!(asked(&line, &["StartMic", "CancelMic"]).is_empty());
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
    // The next one cannot start: the line says so instead of looking as if it listens.
    let mut line = Line::new(VoiceModeOptions::default());
    let actions = line.voice.mic_lost(&line.chat);
    let actions = line.voice.mic_started(mic_attempt(&actions), false, false);
    assert!(actions.contains(&VoiceModeAction::MicFailed));
    assert_eq!(line.phase(), VoiceModePhase::Paused);
    // While the agent works too.
    let mut line = Line::new(command_line());
    line.say(8.0);
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
    let actions = line.voice.mic_lost(&line.chat);
    mic_attempt(&actions);
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
}

#[test]
fn what_waited_for_the_owner_is_read_as_their_microphone_goes() {
    let mut line = Line::new(command_line());
    line.say(8.0);
    line.agent("running");
    line.voice.heard();
    let id = line.reply("Done.");
    line.agent("idle");
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
    assert_eq!(line.speaking, None);
    let actions = line.voice.mic_lost(&line.chat);
    line.run(actions);
    assert_eq!(line.speaking, Some(id));
}

#[test]
fn a_line_without_a_microphone_still_reads() {
    for options in [command_line(), VoiceModeOptions::default()] {
        let mut line = Line::new(options);
        line.say(8.0);
        line.echo();
        line.agent("running");
        line.agent("idle");
        let actions = line.voice.mic_lost(&line.chat);
        line.voice.mic_started(mic_attempt(&actions), false, false);
        assert_eq!(line.phase(), VoiceModePhase::Paused);
        let id = line.reply("Done.");
        assert_eq!(line.speaking, Some(id));
    }
}

#[test]
fn an_answer_said_while_muted_or_cut_by_the_screen_is_read_after() {
    // "allow" is made out after the owner muted.
    let mut line = Line::new(command_line());
    let actions = line.voice.set_muted(&line.chat, true);
    line.run(actions);
    say(&mut line, "readback");
    assert_eq!(line.speaking, None);
    let actions = line.voice.set_muted(&line.chat, false);
    line.run(actions);
    assert_eq!(line.speaking.as_deref(), Some("readback"));
    // The agent needs the owner in the middle of it, and another answer comes meanwhile.
    line.log.clear();
    line.agent("approval");
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    assert_eq!(line.voice.view().reading_text, None);
    say(&mut line, "other");
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    assert!(asked(&line, &["Read"]).is_empty(), "it was not heard out");
    line.agent("running");
    assert_eq!(line.speaking.as_deref(), Some("other"));
    line.heard_all();
    assert_eq!(line.speaking.as_deref(), Some("readback"));
}

#[test]
fn replies_around_a_question_are_read_once_it_is_answered() {
    let mut line = Line::new(command_line());
    line.say(8.0);
    line.echo();
    let question = |id: &str, ts: i64, format: &str, text: &str| {
        json!({"id": id, "topic": TOPIC, "from": "agent", "ts": ts, "kind": "text",
            "format": format, "text": text})
    };
    let ts = line.ts;
    for message in [
        question("5001", ts + 1, "markdown", "Before."),
        question("5002", ts + 2, "question", "Which one?"),
        question("5003", ts + 3, "markdown", "After."),
    ] {
        line.frame(json!({"type": "message", "topic": TOPIC, "message": message}));
    }
    if line.phase() != VoiceModePhase::NeedsScreen {
        panic!("{:?} {:?}", line.phase(), line.log);
    }
    line.agent("running");
    while line.speaking.is_some() {
        line.heard_all();
    }
    let read = line.read();
    assert!(
        read.ends_with(&["5001".to_owned(), "5003".to_owned()]),
        "{read:?}"
    );
}

#[test]
fn a_refusal_that_comes_while_the_owner_speaks_is_told_after() {
    let mut line = Line::new(VoiceModeOptions::default());
    line.say(8.0);
    line.agent("running");
    line.agent("idle");
    line.voice.heard();
    refuse(&mut line, "c1");
    assert_eq!(line.speaking, None);
    let actions = line.voice.input_ended(8.0);
    line.run(actions);
    line.agent("running");
    assert_eq!(line.speaking.as_deref(), Some("voice-refused-c1"));
    assert_eq!(line.sent.len(), 2);

    // "stop" over a reading leaves it too.
    let mut line = Line::new(command_line());
    line.say(8.0);
    line.reply("One.");
    refuse(&mut line, "c1");
    let actions = line.voice.stop_reading(&line.chat);
    line.run(actions);
    assert_eq!(line.speaking.as_deref(), Some("voice-refused-c1"));
}

#[test]
fn a_phone_call_mutes_the_line_and_a_finished_turn_still_goes() {
    let mut line = second_turn_ended();
    let actions = line.voice.interrupted(&line.chat, true);
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Muted);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
    assert_eq!(line.phase(), VoiceModePhase::Muted);
    assert!(asked(&line, &["StartMic", "CancelMic"]).is_empty());
    let actions = line.voice.interrupted(&line.chat, false);
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    assert!(line.listening);

    // Back before the turn before has its words: the finished one still waits, then goes.
    let mut line = second_turn_ended();
    for on in [true, false] {
        let actions = line.voice.interrupted(&line.chat, on);
        line.run(actions);
    }
    assert_eq!(line.phase(), VoiceModePhase::Sending);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 2);
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
    // The owner's own mute drops it, as ever.
    let mut line = second_turn_ended();
    let actions = line.voice.set_muted(&line.chat, true);
    line.run(actions);
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(line.sent.len(), 1);
}

#[test]
fn a_phone_call_leaves_the_owners_own_mute_and_hears_unmute_after_it() {
    let mut line = Line::new(VoiceModeOptions {
        listen_muted: true,
        ..command_line()
    });
    let actions = line.voice.set_muted(&line.chat, true);
    line.run(actions);
    let actions = line.voice.interrupted(&line.chat, true);
    line.run(actions);
    line.log.clear();
    let actions = line.voice.interrupted(&line.chat, false);
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Muted);
    assert_eq!(asked(&line, &["StartMic"]), ["StartMic"]);
    // Taken back during the call, with no microphone yet: the call's end opens it.
    let mut line = Line::new(command_line());
    let actions = line.voice.interrupted(&line.chat, true);
    line.run(actions);
    let actions = line.voice.set_muted(&line.chat, false);
    line.voice.mic_started(mic_attempt(&actions), false, false);
    assert_eq!(line.phase(), VoiceModePhase::Paused);
    let actions = line.voice.interrupted(&line.chat, false);
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Listening);
}

#[test]
fn a_question_that_comes_before_the_agent_shows_as_waiting_is_heard_out() {
    let mut line = Line::new(command_line());
    line.say(8.0);
    line.echo();
    line.agent("running");
    let ts = line.ts;
    line.frame(
        json!({"type": "message", "message": {"id": "5001", "topic": TOPIC, "from": "agent",
        "ts": ts + 1, "kind": "text", "format": "question", "text": "Which one?",
        "buttons": [[{"text": "A", "data": "a"}]], "question": {"review": false, "prompt": "Which one?", "multi": false, "freeform": false, "options": [], "actions": [], "extras": [], "submits_on_pick": true, "resolved": false}}}),
    );
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    line.agent("running");
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    assert!(line.speaking.is_some());
    line.agent("question");
    line.agent("running");
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
}

/// A question of the agent's, answered or not.
fn question(line: &Line, id: &str, resolved: bool) -> Value {
    json!({"type": "message", "message": {"id": id, "topic": TOPIC, "from": "agent",
        "ts": line.ts + 1, "kind": "text", "format": "question", "text": "Which one?",
        "buttons": [[{"text": "A", "data": "a"}]], "question": {"review": false, "prompt": "Which one?", "multi": false, "freeform": false, "options": [], "actions": [], "extras": [], "submits_on_pick": true, "resolved": resolved}}})
}

/// A line whose note the agent works on.
fn working(options: VoiceModeOptions) -> Line {
    let mut line = Line::new(options);
    line.say(8.0);
    line.echo();
    line.agent("running");
    line
}

#[test]
fn the_screen_is_the_owners_only_while_something_there_waits() {
    // Denied, the agent stops without working on; its reply is read.
    let mut line = working(VoiceModeOptions::default());
    line.agent("approval");
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    line.agent("idle");
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    let id = line.reply("Denied then.");
    assert_eq!(line.speaking, Some(id));
    // A question answered as the agent went quiet, too.
    let mut line = working(VoiceModeOptions::default());
    line.frame(question(&line, "5001", false));
    line.agent("idle");
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen, "still open");
    line.frame(question(&line, "5001", true));
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    // The agent stopped or exited, and its card never closed.
    for (seen, now) in [("question", "idle"), ("running", "exited")] {
        let mut line = working(VoiceModeOptions::default());
        line.frame(question(&line, "5001", false));
        line.agent(seen);
        assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
        line.agent(now);
        assert_eq!(line.phase(), VoiceModePhase::Listening, "{now}");
    }
}

#[test]
fn a_card_that_closed_with_the_question_still_in_the_terminal_keeps_the_screen() {
    let mut line = working(VoiceModeOptions::default());
    line.frame(question(&line, "5001", false));
    line.agent("question");
    line.frame(question(&line, "5001", true));
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    line.agent("running");
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
    let id = line.reply("A it is.");
    assert_eq!(line.speaking, Some(id));
    // What it asks next is an approval: said too.
    let mut line = working(VoiceModeOptions::default());
    line.frame(question(&line, "5001", false));
    line.agent("question");
    line.agent("approval");
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    assert_eq!(line.spoken_text.as_deref(), Some(APPROVAL_NOTICE));
}

#[test]
fn a_question_has_the_screen_as_long_as_the_agent_shows_it() {
    let muted = |line: &mut Line, on: bool| {
        let actions = line.voice.set_muted(&line.chat, on);
        line.run(actions);
    };
    let notices = |line: &Line| -> Vec<String> { line.read() };
    for options in [VoiceModeOptions::default(), command_line()] {
        // An approval beside it, or work, and it is there again.
        for between in ["approval", "running"] {
            let mut line = working(options.clone());
            line.frame(question(&line, "5001", false));
            line.agent("question");
            line.agent(between);
            line.agent("question");
            assert_eq!(line.phase(), VoiceModePhase::NeedsScreen, "{between}");
            assert_eq!(line.spoken_text.as_deref(), Some(QUESTION_NOTICE));
            assert!(!line.listening);
        }
        // One only the terminal shows, also after a mute.
        let mut line = working(options.clone());
        line.agent("question");
        assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
        assert_eq!(notices(&line), ["voice-question"]);
        muted(&mut line, true);
        assert_eq!(line.voice.view().waiting, 1);
        muted(&mut line, false);
        assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
        // Its card, coming after, says it no second time; the next question does.
        line.frame(question(&line, "5001", false));
        assert_eq!(notices(&line), ["voice-question", "voice-question"]);
        line.frame(question(&line, "5002", false));
        assert_eq!(notices(&line).last().unwrap(), "5002");
        line.agent("running");
        assert_eq!(line.phase(), VoiceModePhase::Waiting);
    }
}

#[test]
fn voice_mode_that_starts_while_the_agent_waits_sends_the_owner_to_the_screen() {
    for options in [VoiceModeOptions::default(), command_line()] {
        for (state, text) in [("question", QUESTION_NOTICE), ("approval", APPROVAL_NOTICE)] {
            let mut line = Line::started_at(options.clone(), state);
            assert_eq!(line.phase(), VoiceModePhase::NeedsScreen, "{state}");
            assert_eq!(line.spoken_text.as_deref(), Some(text));
            assert!(!line.listening);
            line.agent(state);
            assert_eq!(line.read().len(), 1);
            line.agent("idle");
            assert_eq!(line.phase(), VoiceModePhase::Listening, "{state}");
            assert!(line.listening);
        }
    }
}

#[test]
fn a_question_that_comes_during_an_approval_is_told_once_after_it() {
    for options in [VoiceModeOptions::default(), command_line()] {
        let mut line = working(options);
        line.agent("approval");
        line.frame(question(&line, "5001", false));
        line.agent("approval");
        assert_eq!(line.read(), ["voice-approval"]);
        line.agent("question");
        line.agent("question");
        assert_eq!(line.read(), ["voice-approval", "5001"]);
        assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    }
}

#[test]
fn an_answer_in_the_chat_whose_card_closes_after_the_agent_stopped_is_waited_for() {
    let mut line = working(VoiceModeOptions::default());
    line.frame(question(&line, "5001", false));
    line.agent("question");
    line.agent("idle");
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    line.frame(question(&line, "5001", true));
    line.agent("running");
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
}

#[test]
fn work_after_a_question_nobody_answered_is_waited_for_by_nobody() {
    let mut line = working(VoiceModeOptions::default());
    line.frame(question(&line, "5001", false));
    line.agent("question");
    line.agent("idle");
    line.agent("running");
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    // Nor after the owner's next note: that has its own reply.
    let mut line = working(VoiceModeOptions::default());
    line.frame(question(&line, "5001", false));
    line.agent("idle");
    line.frame(question(&line, "5001", true));
    line.say(3.0);
    line.echo();
    line.reply("Done.");
    line.heard_all();
    line.agent("running");
    assert_eq!(line.phase(), VoiceModePhase::Listening);
}

#[test]
fn noise_as_the_agent_works_on_with_an_answer_leaves_the_line_waiting() {
    let mut line = working(VoiceModeOptions::default());
    line.frame(question(&line, "5001", false));
    line.agent("idle");
    line.frame(question(&line, "5001", true));
    let actions = line.voice.heard();
    line.run(actions);
    line.agent("running");
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    // The turn held nothing.
    line.listening = false;
    let actions = line.voice.input_ended(0.2);
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::Waiting);
    assert_eq!(line.sent.len(), 1);
}

#[test]
fn an_answer_in_the_chat_has_the_line_wait_once_the_agent_works_on() {
    for options in [VoiceModeOptions::default(), command_line()] {
        let mut line = working(options);
        line.frame(question(&line, "5001", false));
        line.agent("idle");
        line.frame(question(&line, "5001", true));
        assert_eq!(line.phase(), VoiceModePhase::Listening);
        line.agent("running");
        assert_eq!(line.phase(), VoiceModePhase::Waiting);
        let id = line.reply("A it is.");
        assert_eq!(line.speaking, Some(id));
        // Only once: what the agent does later has its own rules.
        line.agent("idle");
        line.heard_all();
        assert_eq!(line.phase(), VoiceModePhase::Listening);
        line.agent("running");
        assert_eq!(line.phase(), VoiceModePhase::Listening);
    }
}

#[test]
fn a_question_before_the_owner_said_anything_takes_the_screen_of_an_open_line() {
    let mut line = Line::new(command_line());
    line.frame(question(&line, "5001", false));
    line.agent("question");
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
    assert_eq!(line.spoken_text.as_deref(), Some(QUESTION_NOTICE));
    line.agent("running");
    let id = line.reply("A it is.");
    assert_eq!(line.speaking, Some(id));
}

#[test]
fn a_turn_that_finishes_after_voice_mode_ended_opens_no_microphone() {
    let mut line = working(command_line());
    let actions = line.voice.heard();
    line.run(actions);
    // The microphone still closes the turn as a reading begins and the owner ends voice mode.
    let _ = line.voice.input_ended(8.0);
    let _ = line
        .voice
        .say(&line.chat, "readback".into(), "Said.".into());
    assert_eq!(line.phase(), VoiceModePhase::Speaking);
    let _ = line.voice.end();
    let actions = line.voice.finished(&line.chat, true, None);
    assert_eq!(actions, vec![VoiceModeAction::SendVoice]);
}

#[test]
fn a_question_answered_before_it_came_takes_no_screen_and_is_not_read() {
    for options in [VoiceModeOptions::default(), command_line()] {
        let mut line = working(options);
        line.agent("idle");
        line.frame(question(&line, "5001", true));
        assert_eq!(line.phase(), VoiceModePhase::Listening);
        assert!(line.read().is_empty());
    }
}

#[test]
fn a_question_still_open_has_the_screen_again_after_a_call_or_a_mute() {
    for call in [true, false] {
        let mut line = working(command_line());
        line.frame(question(&line, "5001", false));
        line.agent("question");
        for on in [true, false] {
            let actions = if call {
                line.voice.interrupted(&line.chat, on)
            } else {
                line.voice.set_muted(&line.chat, on)
            };
            line.run(actions);
        }
        assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
        assert_eq!(line.spoken_text.as_deref(), Some(QUESTION_NOTICE));
        // Answered while muted: nothing is left for the screen.
        let actions = line.voice.set_muted(&line.chat, true);
        line.run(actions);
        assert_eq!(line.voice.view().waiting, 1);
        line.frame(question(&line, "5001", true));
        line.agent("idle");
        assert_eq!(line.voice.view().waiting, 0);
        let actions = line.voice.set_muted(&line.chat, false);
        line.run(actions);
        assert_eq!(line.phase(), VoiceModePhase::Listening);
    }
}

#[test]
fn a_question_asked_while_muted_takes_the_screen_on_unmute() {
    let mut line = working(command_line());
    let actions = line.voice.set_muted(&line.chat, true);
    line.run(actions);
    line.frame(question(&line, "5001", false));
    line.agent("question");
    assert_eq!(line.phase(), VoiceModePhase::Muted);
    assert_eq!(line.voice.view().waiting, 1);
    let actions = line.voice.set_muted(&line.chat, false);
    line.run(actions);
    assert_eq!(line.phase(), VoiceModePhase::NeedsScreen);
}

#[test]
fn a_reading_the_device_stopped_is_read_again() {
    let mut line = working(VoiceModeOptions::default());
    let id = line.reply("Done.");
    line.log.clear();
    let actions = line.voice.voice_lost(&line.chat);
    line.run(actions);
    assert_eq!(line.speaking, Some(id));
    assert_eq!(
        asked(&line, &["StopSpeaker", "Speak"]),
        ["StopSpeaker", "Speak"]
    );
    line.agent("idle");
    line.heard_all();
    assert_eq!(line.phase(), VoiceModePhase::Listening);
    assert_eq!(line.voice.voice_lost(&line.chat), vec![]);
}

#[test]
fn a_kept_turn_gives_the_microphone_back_to_a_reading() {
    let mut line = second_turn_ended();
    let actions = line.voice.mic_lost(&line.chat);
    line.run(actions);
    say(&mut line, "readback");
    assert_eq!(line.phase(), VoiceModePhase::Speaking);
    line.log.clear();
    let actions = line.voice.transcribed(Some("check the build".into()));
    line.run(actions);
    assert_eq!(
        asked(&line, &["FinishMic", "Monitor"])[..2],
        ["FinishMic", "Monitor"]
    );
    assert!(line.monitoring);
}
