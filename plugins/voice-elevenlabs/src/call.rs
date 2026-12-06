//! Each call's upstream turns: ElevenLabs' `user_transcript` turns go to
//! the brain, the brain's `say` goes back upstream under the turn's
//! `event_id`, a newer turn takes over (barge-in), every turn ends within
//! its bound, and the brain's wish to speak becomes a nudge the client sends.
//! Nothing said is kept or logged.
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, mpsc::Sender},
    time::{Duration, Instant},
};

/// Calls at once: one per owner, and the one it replaces while it stops.
pub(crate) const MAX_CALLS: usize = 2;
/// ElevenLabs waits `cascade_timeout_seconds` (15) for a turn's final, asks
/// again about every 23 s, and ends the call after about three asks: every
/// turn's final goes by this long.
fn turn_limit() -> Duration {
    std::env::var("VENDETTA_TEST_VOICE_TURN_MS")
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(Duration::from_secs(40), Duration::from_millis)
}
/// How long a nudge waits for its turn before it is asked again: the
/// client drops one it held this long.
const NUDGE_WAIT: Duration = Duration::from_secs(30);
/// Asks of one nudge the client sent before it is dropped; one it holds,
/// for a long answer playing, is asked again until its turn comes.
const NUDGES: u32 = 3;
/// The nonces of one nudge kept: any of them is its turn.
const NONCES: usize = 4;
/// A close of ElevenLabs' side this near the call's longest is its limit.
const LIMIT_NEAR: Duration = Duration::from_secs(10);

/// The hub's service.
pub(crate) const HUB: &str = "voice";

/// The worker, as a call reaches the hub and the brain.
pub(crate) trait Worker: Send + Sync {
    /// Calls a service without waiting, after those posted before it.
    fn post(&self, service: &str, method: &str, args: Value);
    /// The plugin serving `service` now.
    fn serving(&self, service: &str) -> Option<String>;
    /// The public `wss://` address the exposing plugin serves for this one.
    fn public_address(&self) -> Option<String>;
}

/// A frame for ElevenLabs' upstream connection.
#[derive(Debug, PartialEq)]
pub(crate) enum Out {
    Frame(Value),
    Close,
}

/// A turn waiting for its final.
struct Open {
    turn: u64,
    started: Instant,
    /// The owner's, and no word of its answer yet.
    thinking: bool,
    /// Some of its words went upstream.
    spoke: bool,
}

/// A turn closed without a word: the client stops waiting for its answer.
fn unanswered() -> Value {
    json!({"event": {"kind": "unanswered"}})
}

/// The nudge out for the brain's floor.
struct Nudge {
    /// Its asks' nonces, the newest last.
    nonces: Vec<String>,
    asked: Instant,
    /// When the client said it sent it.
    nudged: Option<Instant>,
    asks: u32,
    /// The rest of a cut answer: the client sends it once the piece before it played.
    continues: bool,
}

fn nudge_event(nonce: &str, continues: bool) -> Value {
    let mut event = json!({"kind": "nudge", "nonce": nonce});
    if continues {
        event["continue"] = json!(true);
    }
    json!({"event": event})
}

pub(crate) struct Call {
    pub id: String,
    pub hub: String,
    pub brain: String,
    pub brain_plugin: String,
    pub conversation: String,
    pub key: [u8; 32],
    minted: Instant,
    claim_within: Duration,
    max: Duration,
    worker: Arc<dyn Worker>,
    state: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    claimed: bool,
    connected: Option<Instant>,
    ended: bool,
    out: Option<Sender<Out>>,
    /// The newest turn's `event_id`: older turns are stale.
    turn: u64,
    open: Option<Open>,
    /// The turn the bound closed, whose `say`s are `cut`.
    cut: Option<u64>,
    nudge: Option<Nudge>,
    /// The nudge nonces the history held at the last turn.
    seen: HashSet<String>,
}

/// What a new call is.
pub(crate) struct New {
    pub id: String,
    pub hub: String,
    pub brain: String,
    pub brain_plugin: String,
    pub conversation: String,
    pub key: [u8; 32],
    pub max: Duration,
    pub claim_within: Duration,
}

fn final_frame(turn: u64) -> Value {
    json!({"type": "agent_response", "content": "", "event_id": turn, "is_final": true})
}

impl Call {
    pub(crate) fn new(new: New, worker: Arc<dyn Worker>) -> Self {
        Self {
            id: new.id,
            hub: new.hub,
            brain: new.brain,
            brain_plugin: new.brain_plugin,
            conversation: new.conversation,
            key: new.key,
            minted: Instant::now(),
            claim_within: new.claim_within,
            max: new.max,
            worker,
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn claimable(&self) -> bool {
        let state = self.lock();
        !state.claimed && !state.ended && self.minted.elapsed() <= self.claim_within
    }

    pub(crate) fn ended(&self) -> bool {
        self.lock().ended
    }

    /// Writes upstream; false when there is no connection.
    fn write(state: &Inner, frame: Value) -> bool {
        state
            .out
            .as_ref()
            .is_some_and(|out| out.send(Out::Frame(frame)).is_ok())
    }

    fn post_hub(&self, method: &str, mut args: Value) {
        args["call"] = json!(self.id);
        self.worker.post(HUB, method, args);
    }

    /// Ends the call here. `tell` is the reason the hub hears, if it should.
    pub(crate) fn end(&self, tell: Option<&str>) {
        let mut state = self.lock();
        if state.ended {
            return;
        }
        state.ended = true;
        if let Some(out) = state.out.take() {
            let _ = out.send(Out::Close);
        }
        let lasted = state.connected.map(|at| at.elapsed().as_secs());
        drop(state);
        if let Some(reason) = tell {
            self.post_hub("ended", json!({"reason": reason}));
        }
        eprintln!(
            "Voice call {} ended after {} s",
            &self.id[..8],
            lasted.unwrap_or_default()
        );
    }

    /// ElevenLabs' side closed: at the call's longest, or otherwise.
    pub(crate) fn closed_upstream(&self) {
        let limit = self
            .lock()
            .connected
            .is_some_and(|at| at.elapsed() + LIMIT_NEAR >= self.max);
        self.end(Some(if limit { "limit" } else { "upstream" }));
    }

    /// A finished user turn from ElevenLabs, with the history's user entries,
    /// oldest first: the newest is the owner's words. An `event_id` no newer
    /// than the newest turn's is stale or a repeat, already being answered:
    /// dropped. A newer one is a barge-in: the turn before goes unanswered.
    /// "..." (the owner stayed quiet) ends unspoken. A nudge's `⟦vt NONCE⟧`
    /// new to the history is the turn, wherever it stands (after an unanswered
    /// owner turn it goes before it): the brain's floor turn, or silence for a
    /// nonce not out.
    pub(crate) fn heard(&self, event_id: u64, users: &[impl AsRef<str>]) {
        let text = users.last().map_or("", AsRef::as_ref);
        let mut state = self.lock();
        let nonces: Vec<String> = users
            .iter()
            .filter_map(|user| nonce_of(user.as_ref()))
            .collect();
        let fresh = nonces
            .iter()
            .rfind(|nonce| !state.seen.contains(*nonce))
            .cloned();
        state.seen.extend(nonces);
        if state.ended || event_id <= state.turn {
            return;
        }
        state.turn = event_id;
        state.cut = None;
        let was_thinking = state.open.take().is_some_and(|open| open.thinking);
        let kind = match fresh.or_else(|| nonce_of(text)) {
            Some(nonce)
                if state
                    .nudge
                    .as_ref()
                    .is_some_and(|nudge| nudge.nonces.contains(&nonce)) =>
            {
                state.nudge = None;
                Some("floor")
            }
            Some(_) => None,
            None if silent(text) => None,
            None => Some("owner"),
        };
        let Some(kind) = kind else {
            Self::write(&state, final_frame(event_id));
            drop(state);
            if was_thinking {
                self.post_hub("phase", json!({"thinking": false}));
            }
            self.post_hub("event", unanswered());
            return;
        };
        let thinking = kind == "owner";
        state.open = Some(Open {
            turn: event_id,
            started: Instant::now(),
            thinking,
            spoke: false,
        });
        drop(state);
        if thinking != was_thinking {
            self.post_hub("phase", json!({"thinking": thinking}));
        }
        let text = if thinking { text } else { "" };
        let max_ms = turn_limit().as_millis() as u64;
        self.worker.post(
            &self.brain,
            "turn",
            json!({"call": self.id, "turn": event_id, "kind": kind, "text": text,
                   "max_ms": max_ms}),
        );
    }

    /// The brain's words for `turn`.
    pub(crate) fn say(&self, turn: u64, text: &str, last: bool) -> Value {
        let mut state = self.lock();
        if state.cut == Some(turn) {
            return json!({"cut": true});
        }
        if state.ended {
            return json!({"stale": true});
        }
        let answered = !text.is_empty() || last;
        let (thinking, wordless) = match state.open.as_mut() {
            Some(open) if open.turn == turn => {
                let was = open.thinking && answered;
                if answered {
                    open.thinking = false;
                }
                open.spoke |= !text.is_empty();
                (was, last && !open.spoke)
            }
            _ => return json!({"stale": true}),
        };
        if !text.is_empty() {
            Self::write(
                &state,
                json!({"type": "agent_response", "content": text, "event_id": turn,
                       "is_final": false}),
            );
        }
        if last {
            Self::write(&state, final_frame(turn));
            state.open = None;
        }
        drop(state);
        if thinking {
            self.post_hub("phase", json!({"thinking": false}));
        }
        if wordless {
            self.post_hub("event", unanswered());
        }
        json!({})
    }

    /// The brain wants the floor: a nudge, unless one is out. One out and
    /// not yet sent becomes a continuation: its nonce goes again, marked.
    pub(crate) fn speak(&self, now: Instant, continues: bool) {
        let mut state = self.lock();
        if state.ended {
            return;
        }
        if let Some(nudge) = state.nudge.as_mut() {
            if !continues || nudge.continues || nudge.nudged.is_some() {
                return;
            }
            nudge.continues = true;
            let nonce = nudge.nonces.last().expect("one nonce").clone();
            drop(state);
            self.post_hub("event", nudge_event(&nonce, true));
            return;
        }
        let nonce = random_hex();
        state.nudge = Some(Nudge {
            nonces: vec![nonce.clone()],
            asked: now,
            nudged: None,
            asks: 1,
            continues,
        });
        drop(state);
        self.post_hub("event", nudge_event(&nonce, continues));
    }

    /// An event from the client's transport module.
    pub(crate) fn client(&self, event: &Value, now: Instant) {
        if event["kind"] != "nudged" {
            return;
        }
        let mut state = self.lock();
        if let Some(nudge) = state.nudge.as_mut().filter(|nudge| {
            nudge
                .nonces
                .iter()
                .any(|sent| event["nonce"] == sent.as_str())
        }) {
            nudge.nudged = Some(now);
        }
    }

    /// Closes a turn past its bound, and asks again for a nudge no turn
    /// came for, or drops it.
    pub(crate) fn tick(&self, now: Instant) {
        let mut state = self.lock();
        if state.ended {
            return;
        }
        let mut phase = None;
        let mut wordless = false;
        if let Some(open) = state
            .open
            .as_ref()
            .filter(|open| now.duration_since(open.started) >= turn_limit())
        {
            let (turn, thinking) = (open.turn, open.thinking);
            wordless = !open.spoke;
            Self::write(&state, final_frame(turn));
            state.open = None;
            state.cut = Some(turn);
            if thinking {
                phase = Some(false);
            }
        }
        let mut asked = None;
        if let Some(nudge) = state.nudge.as_mut()
            && now.duration_since(nudge.nudged.unwrap_or(nudge.asked)) >= NUDGE_WAIT
        {
            if nudge.nudged.is_none() || nudge.asks < NUDGES {
                if nudge.nudged.is_some() {
                    nudge.asks += 1;
                }
                let nonce = random_hex();
                if nudge.nonces.len() == NONCES {
                    nudge.nonces.remove(0);
                }
                nudge.nonces.push(nonce.clone());
                nudge.asked = now;
                nudge.nudged = None;
                asked = Some((nonce, nudge.continues));
            } else {
                state.nudge = None;
            }
        }
        drop(state);
        if let Some(thinking) = phase {
            self.post_hub("phase", json!({"thinking": thinking}));
        }
        if wordless {
            self.post_hub("event", unanswered());
        }
        if let Some((nonce, continues)) = asked {
            self.post_hub("event", nudge_event(&nonce, continues));
        }
    }
}

/// Every call, by id.
pub(crate) struct Calls {
    calls: Mutex<HashMap<String, Arc<Call>>>,
}

impl Calls {
    pub(crate) fn new() -> Self {
        Self {
            calls: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<Call>>> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn add(&self, call: Arc<Call>) -> Result<()> {
        let mut calls = self.lock();
        calls.retain(|_, call| !call.ended());
        if calls.len() >= MAX_CALLS {
            bail!("busy");
        }
        if calls.contains_key(&call.id) {
            bail!("invalid");
        }
        calls.insert(call.id.clone(), call);
        Ok(())
    }

    pub(crate) fn get(&self, id: &str) -> Result<Arc<Call>> {
        self.lock()
            .get(id)
            .filter(|call| !call.ended())
            .cloned()
            .context("unknown_call")
    }

    pub(crate) fn remove(&self, id: &str) -> Option<Arc<Call>> {
        self.lock().remove(id)
    }

    /// The keys of calls ElevenLabs may still connect for.
    pub(crate) fn keys(&self) -> Vec<[u8; 32]> {
        let mut keys: Vec<[u8; 32]> = self
            .lock()
            .values()
            .filter(|call| call.claimable())
            .map(|call| call.key)
            .collect();
        keys.dedup();
        keys
    }

    /// Takes ElevenLabs' connection for `conversation`: only a call minted
    /// here within its claim time, signed with its key, and connected once.
    pub(crate) fn claim(
        &self,
        conversation: &str,
        key: &[u8; 32],
        out: Sender<Out>,
    ) -> Option<Arc<Call>> {
        let call = self
            .lock()
            .values()
            .find(|call| call.conversation == conversation && call.key == *key)
            .cloned()?;
        let mut state = call.lock();
        if state.claimed || state.ended || call.minted.elapsed() > call.claim_within {
            return None;
        }
        state.claimed = true;
        state.connected = Some(Instant::now());
        state.out = Some(out);
        drop(state);
        eprintln!(
            "Voice call {} reached in {} ms",
            &call.id[..8],
            call.minted.elapsed().as_millis()
        );
        call.post_hub("live", json!({}));
        Some(call)
    }

    pub(crate) fn tick(&self, now: Instant) {
        let calls: Vec<Arc<Call>> = self.lock().values().cloned().collect();
        for call in calls {
            call.tick(now);
        }
        self.lock().retain(|_, call| !call.ended());
    }

    pub(crate) fn all(&self) -> Vec<Arc<Call>> {
        self.lock().values().cloned().collect()
    }
}

/// The nonce of a nudge turn, `⟦vt NONCE⟧`.
pub(crate) fn nonce_of(text: &str) -> Option<String> {
    let start = text.find("⟦vt ")? + "⟦vt ".len();
    let nonce = &text[start..start + text[start..].find('⟧')?];
    (nonce.len() == 32 && nonce.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| nonce.to_ascii_lowercase())
}

/// ElevenLabs' turn for an owner who said nothing: "..." or the like.
fn silent(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_whitespace() || matches!(c, '.' | '…'))
}

/// 32 random lowercase hex characters.
pub(crate) fn random_hex() -> String {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .expect("system randomness");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod tests;
