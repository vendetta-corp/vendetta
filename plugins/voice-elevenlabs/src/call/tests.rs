use super::*;
use std::sync::mpsc::{Receiver, channel};

pub(crate) const BRAIN: &str = "voice-brain";
pub(crate) const KEY: [u8; 32] = [7; 32];

/// The worker as a test sees it: posts and calls recorded in order.
#[derive(Default)]
pub(crate) struct Fake {
    pub posted: Mutex<Vec<(String, String, Value)>>,
    pub serving: Mutex<HashMap<String, String>>,
    pub public: Mutex<Option<String>>,
}

impl Fake {
    pub(crate) fn new() -> Arc<Self> {
        let fake = Self::default();
        fake.serving.lock().unwrap().extend([
            (HUB.to_owned(), "app".to_owned()),
            (BRAIN.to_owned(), BRAIN.to_owned()),
        ]);
        Arc::new(fake)
    }

    pub(crate) fn taken(&self) -> Vec<(String, String, Value)> {
        std::mem::take(&mut *self.posted.lock().unwrap())
    }
}

impl Worker for Fake {
    fn post(&self, service: &str, method: &str, args: Value) {
        self.posted
            .lock()
            .unwrap()
            .push((service.into(), method.into(), args));
    }

    fn serving(&self, service: &str) -> Option<String> {
        self.serving.lock().unwrap().get(service).cloned()
    }

    fn public_address(&self) -> Option<String> {
        self.public.lock().unwrap().clone()
    }
}

pub(crate) fn new_call(id: &str, conversation: &str, claim_within: Duration) -> New {
    New {
        id: id.into(),
        hub: "app".into(),
        brain: BRAIN.into(),
        brain_plugin: BRAIN.into(),
        conversation: conversation.into(),
        key: KEY,
        max: Duration::from_secs(600),
        claim_within,
    }
}

/// A call ElevenLabs reached, and what it is sent.
fn connected(fake: &Arc<Fake>) -> (Arc<Call>, Receiver<Out>) {
    let calls = Calls::new();
    let id = "a".repeat(32);
    calls
        .add(Arc::new(Call::new(
            new_call(&id, "conv_1", Duration::from_secs(120)),
            fake.clone(),
        )))
        .unwrap();
    let (out, frames) = channel();
    let call = calls.claim("conv_1", &KEY, out).unwrap();
    assert_eq!(
        fake.taken(),
        [(HUB.into(), "live".into(), json!({"call": id}))]
    );
    (call, frames)
}

fn sent(frames: &Receiver<Out>) -> Vec<Value> {
    frames
        .try_iter()
        .map(|out| match out {
            Out::Frame(frame) => frame,
            Out::Close => json!("close"),
        })
        .collect()
}

fn words(turn: u64, text: &str) -> Value {
    json!({"type": "agent_response", "content": text, "event_id": turn, "is_final": false})
}

fn last(turn: u64) -> Value {
    json!({"type": "agent_response", "content": "", "event_id": turn, "is_final": true})
}

fn phase(id: &str, thinking: bool) -> (String, String, Value) {
    (
        HUB.into(),
        "phase".into(),
        json!({"call": id, "thinking": thinking}),
    )
}

fn unanswered(id: &str) -> (String, String, Value) {
    (
        HUB.into(),
        "event".into(),
        json!({"call": id, "event": {"kind": "unanswered"}}),
    )
}

fn turn(id: &str, turn: u64, kind: &str, text: &str) -> (String, String, Value) {
    (
        BRAIN.into(),
        "turn".into(),
        json!({"call": id, "turn": turn, "kind": kind, "text": text, "max_ms": 40_000}),
    )
}

#[test]
fn an_owner_turn_reaches_the_brain_and_its_words_go_upstream() {
    let fake = Fake::new();
    let (call, frames) = connected(&fake);
    let id = call.id.clone();
    call.heard(5, &["how is it going"]);
    assert_eq!(
        fake.taken(),
        [phase(&id, true), turn(&id, 5, "owner", "how is it going")]
    );
    assert_eq!(call.say(5, "Fine.", false), json!({}));
    assert_eq!(fake.taken(), [phase(&id, false)]);
    assert_eq!(call.say(5, " Thanks.", true), json!({}));
    assert!(fake.taken().is_empty());
    assert_eq!(
        sent(&frames),
        [words(5, "Fine."), words(5, " Thanks."), last(5)]
    );
    // Its final went: the turn is over.
    assert_eq!(call.say(5, "more", false), json!({"stale": true}));
    assert!(sent(&frames).is_empty());
}

#[test]
fn a_newer_turn_takes_over_and_older_or_repeated_ones_are_dropped() {
    let fake = Fake::new();
    let (call, frames) = connected(&fake);
    let id = call.id.clone();
    call.heard(1, &["tell me about"]);
    call.say(1, "Well,", false);
    fake.taken();
    // Barge-in: the owner spoke again.
    call.heard(2, &["no, stop"]);
    assert_eq!(
        fake.taken(),
        [phase(&id, true), turn(&id, 2, "owner", "no, stop")]
    );
    assert_eq!(call.say(1, " and then", false), json!({"stale": true}));
    // ElevenLabs asks again for the same turn while it waits: answered once.
    call.heard(2, &["no, stop"]);
    call.heard(1, &["tell me about"]);
    assert!(fake.taken().is_empty());
    call.say(2, "Okay.", true);
    assert_eq!(
        sent(&frames),
        [words(1, "Well,"), words(2, "Okay."), last(2)]
    );
}

#[test]
fn a_quiet_owner_turn_ends_unspoken_without_the_brain() {
    let fake = Fake::new();
    let (call, frames) = connected(&fake);
    let id = call.id.clone();
    call.heard(1, &["what now"]);
    fake.taken();
    call.heard(2, &["..."]);
    // The unanswered turn gave way: no longer thinking, and no brain turn.
    assert_eq!(fake.taken(), [phase(&id, false), unanswered(&id)]);
    assert_eq!(sent(&frames), [last(2)]);
    call.heard(3, &[" … "]);
    assert_eq!(fake.taken(), [unanswered(&id)]);
    assert_eq!(sent(&frames), [last(3)]);
}

#[test]
fn every_turn_ends_within_its_bound_and_the_rest_is_cut() {
    let fake = Fake::new();
    let (call, frames) = connected(&fake);
    let id = call.id.clone();
    call.heard(1, &["read it all"]);
    call.say(1, "Here it is.", false);
    fake.taken();
    sent(&frames);
    call.tick(Instant::now() + Duration::from_secs(39));
    assert!(sent(&frames).is_empty());
    call.tick(Instant::now() + turn_limit());
    assert_eq!(sent(&frames), [last(1)]);
    assert_eq!(call.say(1, "Next part.", false), json!({"cut": true}));
    assert!(sent(&frames).is_empty());
    // An unanswered owner turn at its bound stops thinking too.
    call.heard(2, &["and?"]);
    fake.taken();
    call.tick(Instant::now() + turn_limit());
    assert_eq!(fake.taken(), [phase(&id, false), unanswered(&id)]);
    assert_eq!(sent(&frames), [last(2)]);
    // A new turn clears the cut.
    call.heard(3, &["go on"]);
    assert_eq!(call.say(1, "x", false), json!({"stale": true}));
}

#[test]
fn the_brain_gets_the_floor_by_a_nudge_asked_again_then_dropped() {
    let fake = Fake::new();
    let (call, frames) = connected(&fake);
    let id = call.id.clone();
    let start = Instant::now();
    call.speak(start, false);
    let asked = fake.taken();
    assert_eq!(asked.len(), 1);
    assert_eq!((asked[0].0.as_str(), asked[0].1.as_str()), (HUB, "event"));
    let nonce = asked[0].2["event"]["nonce"].as_str().unwrap().to_owned();
    assert_eq!(asked[0].2["event"]["kind"], "nudge");
    assert!(asked[0].2["event"].get("continue").is_none());
    assert_eq!(nonce_of(&format!("⟦vt {nonce}⟧")), Some(nonce.clone()));
    // Idempotent while one is out.
    call.speak(start, false);
    assert!(fake.taken().is_empty());
    // A turn for another nonce is silence.
    call.heard(1, &[&format!("⟦vt {}⟧", "0".repeat(32))]);
    assert_eq!(fake.taken(), [unanswered(&id)]);
    assert_eq!(sent(&frames), [last(1)]);
    call.heard(2, &[&format!("⟦vt {nonce}⟧")]);
    assert_eq!(fake.taken(), [turn(&id, 2, "floor", "")]);
    call.say(2, "It finished.", true);
    assert_eq!(sent(&frames), [words(2, "It finished."), last(2)]);
    assert!(fake.taken().is_empty(), "a floor turn is not thinking");

    // The client sends it and no turn comes: asked again with a new nonce,
    // twice, then dropped.
    call.speak(start, false);
    let first = fake.taken()[0].2["event"]["nonce"].clone();
    // The client sent it late: the wait counts from then.
    call.client(
        &json!({"kind": "nudged", "nonce": first}),
        start + Duration::from_secs(20),
    );
    call.tick(start + Duration::from_secs(31));
    assert!(fake.taken().is_empty());
    call.tick(start + Duration::from_secs(50));
    let second = fake.taken()[0].2["event"]["nonce"].clone();
    assert_ne!(second, first);
    call.client(
        &json!({"kind": "nudged", "nonce": second}),
        start + Duration::from_secs(51),
    );
    call.tick(start + Duration::from_secs(81));
    let third = fake.taken()[0].2["event"]["nonce"].clone();
    assert_ne!(third, second);
    call.client(
        &json!({"kind": "nudged", "nonce": third}),
        start + Duration::from_secs(82),
    );
    call.tick(start + Duration::from_secs(112));
    assert!(fake.taken().is_empty());
    call.heard(3, &[&format!("⟦vt {}⟧", third.as_str().unwrap())]);
    assert_eq!(
        fake.taken(),
        [unanswered(&id)],
        "a dropped nudge's turn is silence"
    );
    // A new speak asks afresh.
    call.speak(start + Duration::from_secs(120), false);
    assert_eq!(fake.taken().len(), 1);
}

#[test]
fn a_turn_closed_without_a_word_tells_the_client_no_answer_comes() {
    let fake = Fake::new();
    let (call, _frames) = connected(&fake);
    let id = call.id.clone();
    call.heard(1, &["go ahead"]);
    fake.taken();
    call.say(1, "", true);
    assert_eq!(fake.taken(), [phase(&id, false), unanswered(&id)]);
    // Words, then the bound: answered.
    call.heard(2, &["and then?"]);
    fake.taken();
    call.say(2, "Then it ran.", false);
    fake.taken();
    call.tick(Instant::now() + turn_limit());
    assert!(fake.taken().is_empty());
}

#[test]
fn a_continuation_nudge_says_so_each_time_it_is_asked() {
    let fake = Fake::new();
    let (call, _frames) = connected(&fake);
    let start = Instant::now();
    call.speak(start, true);
    let asked = fake.taken();
    assert_eq!(asked[0].2["event"]["continue"], true);
    call.tick(start + Duration::from_secs(30));
    let again = fake.taken();
    assert_eq!(again[0].2["event"]["continue"], true);
    assert_ne!(again[0].2["event"]["nonce"], asked[0].2["event"]["nonce"]);
}

#[test]
fn a_nudge_not_yet_sent_becomes_a_continuation_by_its_nonce_again() {
    let fake = Fake::new();
    let (call, _frames) = connected(&fake);
    let start = Instant::now();
    call.speak(start, false);
    let nonce = fake.taken()[0].2["event"]["nonce"].clone();
    call.speak(start, true);
    assert_eq!(
        fake.taken()[0].2["event"],
        json!({"kind": "nudge", "nonce": nonce, "continue": true})
    );
    call.speak(start, true);
    assert!(fake.taken().is_empty());
    // One the client already sent stays as it is.
    let (call, _frames) = connected(&fake);
    call.speak(start, false);
    let nonce = fake.taken()[0].2["event"]["nonce"].clone();
    call.client(&json!({"kind": "nudged", "nonce": nonce}), start);
    call.speak(start, true);
    assert!(fake.taken().is_empty());
}

#[test]
fn a_nudge_the_client_holds_is_asked_again_until_its_turn_comes_by_any_of_its_nonces() {
    let fake = Fake::new();
    let (call, _frames) = connected(&fake);
    let id = call.id.clone();
    let start = Instant::now();
    call.speak(start, false);
    let mut nonces = vec![fake.taken()[0].2["event"]["nonce"].clone()];
    // A long answer plays: the client holds it, and it is asked past three times.
    for ask in 1..=5 {
        call.tick(start + Duration::from_secs(30 * ask));
        nonces.push(fake.taken()[0].2["event"]["nonce"].clone());
    }
    // The client sends the oldest it still holds: that is the floor turn.
    call.heard(1, &[&format!("⟦vt {}⟧", nonces[3].as_str().unwrap())]);
    assert_eq!(fake.taken(), [turn(&id, 1, "floor", "")]);
    // The newer one after it is silence.
    call.heard(2, &[&format!("⟦vt {}⟧", nonces[5].as_str().unwrap())]);
    assert_eq!(fake.taken(), [unanswered(&id)]);
}

#[test]
fn a_nudge_filed_before_an_unanswered_owner_turn_is_still_the_floor_turn() {
    let fake = Fake::new();
    let (call, frames) = connected(&fake);
    let id = call.id.clone();
    // The owner's turn ends with no words: ElevenLabs files no answer for it.
    call.heard(1, &["Go ahead."]);
    assert_eq!(
        fake.taken(),
        [phase(&id, true), turn(&id, 1, "owner", "Go ahead.")]
    );
    call.say(1, "", true);
    assert_eq!(sent(&frames), [last(1)]);
    fake.taken();
    let start = Instant::now();
    call.speak(start, false);
    let nonce = fake.taken()[0].2["event"]["nonce"]
        .as_str()
        .unwrap()
        .to_owned();
    // Its nudge goes before the owner's words, which stay newest.
    let nudge = format!("⟦vt {nonce}⟧");
    call.heard(2, &[nudge.as_str(), "Go ahead."]);
    assert_eq!(fake.taken(), [turn(&id, 2, "floor", "")]);
    // A nudge long dropped is silence, never the owner's words again.
    call.heard(
        3,
        &[
            nudge.as_str(),
            &format!("⟦vt {}⟧", "1".repeat(32)),
            "Go ahead.",
        ],
    );
    assert_eq!(fake.taken(), [unanswered(&call.id)]);
    assert_eq!(sent(&frames).last(), Some(&last(3)));
    // The owner speaks on: their words, past the nudges already heard.
    call.heard(4, &[nudge.as_str(), "Go ahead.", "Thanks."]);
    assert_eq!(
        fake.taken(),
        [phase(&id, true), turn(&id, 4, "owner", "Thanks.")]
    );
}

#[test]
fn only_a_call_minted_here_signed_with_its_key_connects_once() {
    let fake = Fake::new();
    let calls = Calls::new();
    let id = "b".repeat(32);
    calls
        .add(Arc::new(Call::new(
            new_call(&id, "conv_2", Duration::from_secs(120)),
            fake.clone(),
        )))
        .unwrap();
    assert!(
        calls
            .add(Arc::new(Call::new(
                new_call(&id, "conv_x", Duration::ZERO),
                fake.clone()
            )))
            .is_err()
    );
    assert_eq!(calls.keys(), [KEY]);
    let (out, _frames) = channel();
    assert!(calls.claim("conv_2", &[8; 32], out.clone()).is_none());
    assert!(calls.claim("conv_9", &KEY, out.clone()).is_none());
    assert!(calls.claim("conv_2", &KEY, out.clone()).is_some());
    assert!(calls.claim("conv_2", &KEY, out.clone()).is_none(), "once");
    assert!(calls.keys().is_empty());
    // Past its claim time, no call connects.
    let late = "c".repeat(32);
    calls
        .add(Arc::new(Call::new(
            new_call(&late, "conv_3", Duration::ZERO),
            fake.clone(),
        )))
        .unwrap();
    std::thread::sleep(Duration::from_millis(2));
    assert!(calls.claim("conv_3", &KEY, out).is_none());
    // Two at once at most.
    assert_eq!(
        calls
            .add(Arc::new(Call::new(
                new_call(&"d".repeat(32), "conv_4", Duration::ZERO),
                fake.clone()
            )))
            .unwrap_err()
            .to_string(),
        "busy"
    );
}

#[test]
fn a_closed_upstream_tells_the_hub_and_a_stop_does_not() {
    let fake = Fake::new();
    let (call, frames) = connected(&fake);
    let id = call.id.clone();
    call.closed_upstream();
    assert_eq!(
        fake.taken(),
        [(
            HUB.into(),
            "ended".into(),
            json!({"call": id, "reason": "upstream"})
        )]
    );
    assert_eq!(sent(&frames), [json!("close")]);
    call.heard(1, &["hello"]);
    assert!(fake.taken().is_empty(), "an ended call hears nothing");

    let (call, frames) = connected(&fake);
    call.end(None);
    assert!(fake.taken().is_empty());
    assert_eq!(sent(&frames), [json!("close")]);
    assert_eq!(call.say(0, "x", true), json!({"stale": true}));
}
