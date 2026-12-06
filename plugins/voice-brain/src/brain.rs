//! One voice call's brain: the model process, what each turn tells it, its
//! answer streamed to the provider's `say` (at most one call per 50 ms),
//! the actions its tags take, and the floor it asks for to speak unprompted.
//! What was said lives here, in memory, for the call alone.

use crate::{
    context::{Digest, View},
    floor::{Floor, Item},
    link::{Agent, Command, Link},
    model::{Line, Turns},
    split::{self, Bound, Next},
    tags::{Action, Parser, Piece},
};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex, MutexGuard, Weak},
    time::{Duration, Instant},
};

mod actions;
#[cfg(test)]
mod tests;

/// The hub's service.
pub(crate) const HUB: &str = "voice";
/// The least time between two `say` calls.
const SAY_EVERY: Duration = Duration::from_millis(50);
/// A peer's deadlines, as the contract sets them.
const SAY_DEADLINE: Duration = Duration::from_secs(1);
const SPEAK_DEADLINE: Duration = Duration::from_secs(1);
pub(crate) const HUB_DEADLINE: Duration = Duration::from_secs(2);
/// How soon a failed `speak` is asked again.
const SPEAK_RETRY: Duration = Duration::from_secs(5);
/// How long the focused agent's context may go unread while it runs, and
/// the least time between two reads.
const REREAD: Duration = Duration::from_secs(5);
const READ_EVERY: Duration = Duration::from_millis(400);
/// How far into a running turn its first progress may be spoken.
const FIRST_PROGRESS: Duration = Duration::from_secs(8);
/// What a priming message asks, so its answer is short; it is never spoken.
const QUIET: &str = "(Context only: answer only <skip/>.)";

/// `[plugins.voice-brain]`, checked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    pub harness: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub progress: Duration,
}

/// Starts the model process for a command, its lines given to the callback.
pub(crate) type Start =
    dyn Fn(&Command, Box<dyn Fn(Line) + Send + Sync>) -> Result<Box<dyn Turns>> + Send + Sync;

pub(crate) struct Brain {
    pub(crate) link: Arc<dyn Link>,
    settings: Settings,
    prompt: String,
    start: Box<Start>,
    call: Mutex<Option<Call>>,
    /// Wakes the call's `say` thread.
    wake: Condvar,
    me: Weak<Brain>,
}

/// A call the hub opened.
struct Call {
    id: String,
    provider: String,
    provider_plugin: String,
    model: Box<dyn Turns>,
    /// The focused agent's conversation; `None` for the Master.
    focus: Option<String>,
    agent: Option<Agent>,
    view: View,
    digest: Digest,
    dirty: bool,
    read_at: Option<Instant>,
    reading: bool,
    next_talk: u64,
    routes: HashMap<u64, Route>,
    /// The model turn answering now.
    answering: Option<u64>,
    /// A context message for the model, waiting for its current answer to end.
    prime: Option<String>,
    /// A context message sent and not yet answered: folded into the next turn
    /// too, as a turn meanwhile may cut it before the model reads it.
    primed: Option<(u64, String)>,
    floor: Floor,
    /// The floor was asked for; `true`, for a cut answer's rest.
    floor_asked: Option<bool>,
    speak_failed: Option<Instant>,
    owner_spoke: Option<Instant>,
    running_since: Option<Instant>,
    progress_at: Option<Instant>,
    activity: u64,
    activity_dirty: bool,
    say: Option<Say>,
}

/// One model turn and where its words go.
struct Route {
    /// The provider's turn; `None` for a context message, never spoken.
    turn: Option<u64>,
    parser: Parser,
    /// A newer turn took over: nothing more of it is spoken or done.
    stale: bool,
    skip: bool,
    hangup: bool,
    /// The provider's turn bound closed it: its words go to `rest`.
    cut: bool,
    rest: String,
}

/// The provider turn being spoken.
#[derive(Default)]
struct Say {
    turn: u64,
    text: String,
    last: bool,
    in_flight: bool,
    stale: bool,
    cut: bool,
    finished: bool,
    sent_at: Option<Instant>,
    /// Characters sent, to time a hang-up after them.
    spoken: usize,
    /// The provider's bound on the turn, if it has one.
    bound: Option<Bound>,
    /// The words sent end a sentence, or none were.
    whole: bool,
}

impl Say {
    fn new(turn: u64, bound: Option<Bound>) -> Self {
        Self {
            turn,
            bound,
            whole: true,
            ..Self::default()
        }
    }

    fn closed(&self) -> bool {
        self.stale || self.cut || self.finished
    }
}

/// An error code for the hub, with no words of the call in it.
fn code(code: &str) -> anyhow::Error {
    anyhow!("{code}")
}

impl Brain {
    pub(crate) fn new(
        link: Arc<dyn Link>,
        settings: Settings,
        prompt: String,
        start: Box<Start>,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            link,
            settings,
            prompt,
            start,
            call: Mutex::new(None),
            wake: Condvar::new(),
            me: me.clone(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Option<Call>> {
        self.call
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn this(&self) -> Arc<Brain> {
        self.me.upgrade().expect("the brain outlives its calls")
    }

    /// One service call: `method`'s args from `caller` (a plugin's name).
    pub(crate) fn handle(&self, method: &str, args: &Value, caller: Option<&str>) -> Result<Value> {
        let call = args["call"]
            .as_str()
            .filter(|call| call.len() == 32 && call.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| code("invalid_call"))?;
        match method {
            "open" => {
                self.check_hub(caller)?;
                let provider = args["provider"]
                    .as_str()
                    .filter(|name| vendetta_protocol::valid_service_name(name))
                    .ok_or_else(|| code("invalid_provider"))?;
                let focus = key_of(&args["conversation_key"])?;
                self.open(call, provider, focus)
            }
            "turn" => {
                let turn = args["turn"].as_u64().ok_or_else(|| code("invalid_turn"))?;
                let text = args["text"].as_str().unwrap_or_default();
                let bound = match &args["max_ms"] {
                    Value::Null => None,
                    max => Some(
                        max.as_u64()
                            .filter(|max| (1..=600_000).contains(max))
                            .map(|max| Bound::new(Instant::now(), Duration::from_millis(max)))
                            .ok_or_else(|| code("invalid_max_ms"))?,
                    ),
                };
                let floor = match args["kind"].as_str() {
                    Some("owner") => false,
                    Some("floor") => true,
                    _ => bail!("invalid_kind"),
                };
                self.turn(call, turn, floor, text, bound, caller)
            }
            "focus" => {
                self.check_hub(caller)?;
                let focus = key_of(&args["conversation_key"])?;
                self.focus_from_hub(call, focus)
            }
            "close" => {
                self.check_hub(caller)?;
                self.close(call);
                Ok(json!({}))
            }
            _ => bail!("unknown_method"),
        }
    }

    /// Only the plugin serving the hub opens, focuses, and closes calls.
    fn check_hub(&self, caller: Option<&str>) -> Result<()> {
        let hub = self.link.server_of(HUB)?;
        match (caller, hub) {
            (Some(caller), Some(hub)) if caller == hub => Ok(()),
            _ => bail!("refused"),
        }
    }

    fn open(&self, call: &str, provider: &str, focus: Option<String>) -> Result<Value> {
        // One call per owner: a new one ends the last.
        drop(self.lock().take());
        self.wake.notify_all();
        let provider_plugin = self
            .link
            .server_of(provider)?
            .ok_or_else(|| code("no_provider"))?;
        let (agent, view) = self.read_focus(focus.as_deref());
        let command = self
            .link
            .talk_command(
                &self.settings.harness,
                json!({"system": self.prompt, "model": self.settings.model,
                    "effort": self.settings.effort}),
            )
            .map_err(|error| {
                eprintln!("Voice brain: no talk command: {error:#}");
                code("no_model")
            })?;
        let me = self.me.clone();
        let id = call.to_owned();
        let model = (self.start)(
            &command,
            Box::new(move |line| {
                if let Some(brain) = me.upgrade() {
                    brain.model_line(&id, line);
                }
            }),
        )
        .map_err(|_| code("no_model"))?;
        let (_, activity) = self.link.activity(u64::MAX).unwrap_or_default();
        let mut opened = Call {
            id: call.into(),
            provider: provider.into(),
            provider_plugin,
            model,
            focus,
            agent,
            digest: Digest::of(&view),
            view,
            dirty: false,
            read_at: Some(Instant::now()),
            reading: false,
            next_talk: 0,
            routes: HashMap::new(),
            answering: None,
            prime: None,
            primed: None,
            floor: Floor::default(),
            floor_asked: None,
            speak_failed: None,
            owner_spoke: None,
            running_since: None,
            progress_at: None,
            activity,
            activity_dirty: false,
            say: None,
        };
        // The first context goes at once: the model reads it while the call
        // connects, so the owner's first turn finds it cached.
        let block = format!("{}\n{QUIET}", opened.view.block());
        opened.send_prime(block);
        *self.lock() = Some(opened);
        let brain = self.this();
        let id = call.to_owned();
        std::thread::Builder::new()
            .name("voice-brain-say".into())
            .spawn(move || brain.say_loop(&id))?;
        Ok(json!({}))
    }

    fn close(&self, call: &str) {
        let mut guard = self.lock();
        if guard.as_ref().is_some_and(|open| open.id == call) {
            guard.take();
        }
        drop(guard);
        self.wake.notify_all();
    }

    /// The focused agent and its context; an empty one when it can't be read.
    fn read_focus(&self, focus: Option<&str>) -> (Option<Agent>, View) {
        let agents = self.link.agents().unwrap_or_default();
        let agent = agents.into_iter().find(|agent| match focus {
            Some(key) => agent.conversation_key == key,
            None => agent.master,
        });
        let view = agent
            .as_ref()
            .and_then(|agent| self.link.read(agent).ok())
            .unwrap_or_else(|| View {
                conversation_key: focus.unwrap_or_default().into(),
                name: if focus.is_none() {
                    "Master"
                } else {
                    "the agent"
                }
                .into(),
                master: focus.is_none(),
                state: "exited".into(),
                ..View::default()
            });
        (agent, view)
    }

    fn turn(
        &self,
        call: &str,
        turn: u64,
        floor: bool,
        text: &str,
        bound: Option<Bound>,
        caller: Option<&str>,
    ) -> Result<Value> {
        let mut guard = self.lock();
        let open = guard
            .as_mut()
            .filter(|open| open.id == call)
            .ok_or_else(|| code("unknown_call"))?;
        if caller != Some(open.provider_plugin.as_str()) {
            bail!("refused");
        }
        if open.say.as_ref().is_some_and(|say| turn <= say.turn) {
            bail!("old_turn");
        }
        let now = Instant::now();
        if let Some(answering) = open.answering.and_then(|id| open.routes.get_mut(&id)) {
            answering.stale = true;
        }
        open.say = Some(Say::new(turn, bound));
        let line = if floor {
            open.floor_asked = None;
            match open.floor.take(open.owner_spoke, now) {
                None => {
                    // Nothing worth the floor any more: it ends unspoken.
                    open.say.as_mut().expect("set").last = true;
                    None
                }
                Some(Item::Continue(rest)) => {
                    let say = open.say.as_mut().expect("set");
                    say.text = rest;
                    say.last = true;
                    None
                }
                Some(item) => Some(format!("[floor] {}", item.reason())),
            }
        } else {
            open.owner_spoke = Some(now);
            Some(format!("[owner] {}", text.trim()))
        };
        if let Some(line) = line {
            let mut message = String::new();
            // A context not yet answered may be cut by this turn: it goes again.
            let primed = open.primed.take().map(|(_, text)| text);
            if let Some(prime) = open.prime.take().or(primed) {
                message += prime.trim_end_matches(QUIET).trim_end();
                message += "\n";
            }
            message += &open.digest.update(&open.view);
            message += &line;
            let id = open.start_turn(Some(turn), &message);
            open.answering = Some(id);
        }
        drop(guard);
        self.wake.notify_all();
        Ok(json!({}))
    }

    /// A line of the call's model process.
    fn model_line(&self, call: &str, line: Line) {
        let mut guard = self.lock();
        let Some(open) = guard.as_mut().filter(|open| open.id == call) else {
            return;
        };
        match line {
            Line::Text(id, text) => {
                let pieces = match open.routes.get_mut(&id) {
                    Some(route) if !route.stale && route.turn.is_some() => route.parser.push(&text),
                    _ => return,
                };
                let actions = open.pieces(id, pieces);
                drop(guard);
                self.wake.notify_all();
                self.act(call, actions);
            }
            Line::End(id) => {
                let Some(mut route) = open.routes.remove(&id) else {
                    return;
                };
                if open.answering == Some(id) {
                    open.answering = None;
                }
                if open
                    .primed
                    .as_ref()
                    .is_some_and(|(primed, _)| *primed == id)
                {
                    open.primed = None;
                }
                let mut actions = Vec::new();
                if !route.stale && route.turn.is_some() {
                    let pieces = route.parser.finish();
                    open.routes.insert(id, route);
                    actions = open.pieces(id, pieces);
                    route = open.routes.remove(&id).expect("just put back");
                    open.end_turn(&route);
                }
                if open.answering.is_none()
                    && let Some(prime) = open.prime.take()
                {
                    open.send_prime(prime);
                }
                let hangup = (!route.stale && route.hangup)
                    .then_some(route.turn)
                    .flatten();
                drop(guard);
                self.wake.notify_all();
                self.act(call, actions);
                if let Some(turn) = hangup {
                    self.hang_up(call, turn);
                }
            }
            Line::Gone => {
                guard.take();
                drop(guard);
                self.wake.notify_all();
                eprintln!("Voice brain: the model process ended");
                let _ = self.link.service(
                    HUB,
                    "ended",
                    json!({"call": call, "reason": "failed"}),
                    HUB_DEADLINE,
                );
            }
        }
    }

    /// Streams the call's spoken words to the provider until the call ends.
    fn say_loop(&self, call: &str) {
        loop {
            let (provider, turn, text, last) = {
                let mut guard = self.lock();
                loop {
                    let Some(open) = guard.as_mut().filter(|open| open.id == call) else {
                        return;
                    };
                    let provider = open.provider.clone();
                    let mut wait = Duration::from_millis(250);
                    if let Some(say) = open
                        .say
                        .as_mut()
                        .filter(|say| !say.in_flight && !say.closed())
                    {
                        let now = Instant::now();
                        let next = if say.last {
                            Next::Send(say.text.len())
                        } else {
                            split::next(say.bound, &say.text, say.whole, now)
                        };
                        let since = say
                            .sent_at
                            .map(|at| SAY_EVERY.saturating_sub(at.elapsed()))
                            .unwrap_or_default();
                        match next {
                            Next::Hold(until) => wait = until.saturating_duration_since(now),
                            Next::Send(0) if !say.last => {}
                            Next::Send(_) | Next::End(_) if !since.is_zero() => wait = since,
                            Next::Send(end) => {
                                say.in_flight = true;
                                say.sent_at = Some(now);
                                let text: String = say.text.drain(..end).collect();
                                say.spoken += text.chars().count();
                                if !text.is_empty() {
                                    say.whole = split::ends_sentence(&text);
                                }
                                break (provider, say.turn, text, say.last);
                            }
                            Next::End(end) => {
                                let rest = say.text.split_off(end);
                                let text = std::mem::take(&mut say.text);
                                say.last = true;
                                say.in_flight = true;
                                say.sent_at = Some(now);
                                say.spoken += text.chars().count();
                                let turn = say.turn;
                                open.end_at_bound(turn, rest);
                                break (provider, turn, text, true);
                            }
                        }
                    }
                    guard = self
                        .wake
                        .wait_timeout(guard, wait.max(Duration::from_millis(1)))
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            };
            let answer = self.link.service(
                &provider,
                "say",
                json!({"call": call, "turn": turn, "text": text, "final": last}),
                SAY_DEADLINE,
            );
            let mut guard = self.lock();
            let Some(open) = guard.as_mut().filter(|open| open.id == call) else {
                return;
            };
            open.said(turn, text, last, answer);
            drop(guard);
            self.wake.notify_all();
        }
    }

    /// What the call's ticker does: reads the focused agent when it changed,
    /// queues what is worth saying, and asks for the floor.
    pub(crate) fn tick(&self) {
        let (call, focus, read, activity) = {
            let mut guard = self.lock();
            let Some(open) = guard.as_mut() else {
                return;
            };
            let since = open.read_at.map_or(Duration::MAX, |at| at.elapsed());
            let read = !open.reading
                && since >= READ_EVERY
                && (open.dirty || (open.view.state == "running" && since >= REREAD));
            if read {
                open.reading = true;
                open.dirty = false;
            }
            let activity = std::mem::take(&mut open.activity_dirty).then_some(open.activity);
            (open.id.clone(), open.focus.clone(), read, activity)
        };
        if let Some(after) = activity
            && let Ok((events, seq)) = self.link.activity(after)
        {
            let mut guard = self.lock();
            if let Some(open) = guard.as_mut().filter(|open| open.id == call) {
                open.activity = seq;
                open.news(&events);
            }
        }
        if read {
            let (agent, view) = self.read_focus(focus.as_deref());
            let mut guard = self.lock();
            if let Some(open) = guard.as_mut().filter(|open| open.id == call) {
                open.reading = false;
                open.read_at = Some(Instant::now());
                if open.focus == focus {
                    open.agent = agent;
                    open.view = view;
                    open.progress(self.settings.progress);
                }
            }
        }
        self.ask_floor();
    }

    /// Asks the provider for the floor when something waits for it; for a
    /// cut answer's rest, as soon as the piece before it has played, again
    /// if the floor was asked for something else first.
    fn ask_floor(&self) {
        let (call, provider, continues) = {
            let mut guard = self.lock();
            let Some(open) = guard.as_mut() else {
                return;
            };
            let now = Instant::now();
            let continues = open.floor.continues();
            if open.floor_asked.is_some_and(|asked| asked || !continues)
                || open
                    .speak_failed
                    .is_some_and(|at| now.duration_since(at) < SPEAK_RETRY)
                || !open.floor.wants(open.owner_spoke, now)
            {
                return;
            }
            open.floor_asked = Some(continues);
            (open.id.clone(), open.provider.clone(), continues)
        };
        let asked = self.link.service(
            &provider,
            "speak",
            json!({"call": call, "continue": continues}),
            SPEAK_DEADLINE,
        );
        if asked.is_err() {
            let mut guard = self.lock();
            if let Some(open) = guard.as_mut().filter(|open| open.id == call) {
                open.floor_asked = None;
                open.speak_failed = Some(Instant::now());
            }
        }
    }

    /// The worker said agents, a transcript, or the activity feed changed.
    pub(crate) fn changed(&self, process_key: Option<&str>, activity: bool) {
        let mut guard = self.lock();
        let Some(open) = guard.as_mut() else {
            return;
        };
        if activity {
            open.activity_dirty = true;
        } else if process_key.is_none_or(|key| {
            open.agent
                .as_ref()
                .is_none_or(|agent| agent.process_key == key)
        }) {
            open.dirty = true;
        }
    }

    /// The owner picked another chat.
    fn focus_from_hub(&self, call: &str, focus: Option<String>) -> Result<Value> {
        {
            let guard = self.lock();
            let open = guard
                .as_ref()
                .filter(|open| open.id == call)
                .ok_or_else(|| code("unknown_call"))?;
            if open.focus == focus {
                return Ok(json!({}));
            }
        }
        let brain = self.this();
        let call = call.to_owned();
        std::thread::spawn(move || brain.refocus(&call, focus));
        Ok(json!({}))
    }

    /// Moves the call to `focus`, and tells the model its full context.
    fn refocus(&self, call: &str, focus: Option<String>) {
        let (agent, view) = self.read_focus(focus.as_deref());
        let mut guard = self.lock();
        let Some(open) = guard.as_mut().filter(|open| open.id == call) else {
            return;
        };
        open.focus = focus;
        open.agent = agent;
        open.digest = Digest::of(&view);
        let message = format!("[focus] {}\n{}{QUIET}", view.who(), view.block());
        open.view = view;
        open.read_at = Some(Instant::now());
        open.floor.refocus();
        open.floor.push(Item::Focus);
        open.running_since = None;
        open.progress_at = None;
        open.primed = None;
        if open.answering.is_none() {
            open.send_prime(message);
        } else {
            open.prime = Some(message);
        }
    }

    /// Ends the call once the words before `<hangup/>` are spoken: after its
    /// last `say`, about as long as speaking them takes.
    fn hang_up(&self, call: &str, turn: u64) {
        let brain = self.this();
        let call = call.to_owned();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let spoken = loop {
                let guard = brain.lock();
                let Some(open) = guard.as_ref().filter(|open| open.id == call) else {
                    return;
                };
                match &open.say {
                    Some(say) if say.turn == turn && !say.finished && Instant::now() < deadline => {
                    }
                    Some(say) if say.turn == turn => break say.spoken,
                    // A newer turn took over: the owner spoke on.
                    _ => return,
                }
                drop(guard);
                std::thread::sleep(Duration::from_millis(50));
            };
            std::thread::sleep(speaking_time(spoken));
            let _ = brain.link.service(
                HUB,
                "ended",
                json!({"call": call, "reason": "hangup"}),
                HUB_DEADLINE,
            );
        });
    }
}

/// About how long speaking `characters` takes, and a little more.
fn speaking_time(characters: usize) -> Duration {
    Duration::from_millis((characters as u64 * 1000 / 14 + 1000).min(30_000))
}

/// A `conversation_key` argument: a key, or `null` for the Master.
fn key_of(value: &Value) -> Result<Option<String>> {
    match value {
        Value::Null => Ok(None),
        Value::String(key) if !key.is_empty() && key.len() <= 512 => Ok(Some(key.clone())),
        _ => bail!("invalid_conversation_key"),
    }
}

impl Call {
    /// Writes a model turn and routes its answer.
    fn start_turn(&mut self, turn: Option<u64>, message: &str) -> u64 {
        self.next_talk += 1;
        let id = self.next_talk;
        self.routes.insert(
            id,
            Route {
                turn,
                parser: Parser::default(),
                stale: false,
                skip: false,
                hangup: false,
                cut: false,
                rest: String::new(),
            },
        );
        self.model.turn(id, message);
        id
    }

    /// A context message, whose answer is never spoken.
    fn send_prime(&mut self, message: String) {
        let id = self.start_turn(None, &message);
        self.primed = Some((id, message));
    }

    /// Routes a model turn's pieces: words to the provider, actions out.
    fn pieces(&mut self, id: u64, pieces: Vec<Piece>) -> Vec<Action> {
        let Some(route) = self.routes.get_mut(&id) else {
            return Vec::new();
        };
        // Only the turn being spoken speaks; an older one's words are dropped.
        let spoken = route.turn.is_some() && self.say.as_ref().map(|say| say.turn) == route.turn;
        let mut actions = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Text(text) => {
                    if route.skip || route.hangup {
                        continue;
                    }
                    if route.cut {
                        route.rest += &text;
                    } else if let Some(say) =
                        self.say.as_mut().filter(|say| spoken && !say.closed())
                    {
                        say.text += &text;
                    }
                }
                Piece::Act(Action::Skip) => route.skip = true,
                Piece::Act(Action::Hangup) => route.hangup = true,
                Piece::Act(action) => actions.push(action),
            }
        }
        actions
    }

    /// A spoken turn's model answer ended.
    fn end_turn(&mut self, route: &Route) {
        if let Some(say) = self.say.as_mut().filter(|say| Some(say.turn) == route.turn) {
            if route.skip {
                say.text.clear();
            }
            say.last = true;
        }
        if route.cut && !route.rest.trim().is_empty() {
            self.floor
                .push(Item::Continue(route.rest.trim().to_owned()));
        }
    }

    /// The turn ended before the provider's bound: the rest of its answer,
    /// and what the model writes after, wait for a `continue` floor.
    fn end_at_bound(&mut self, turn: u64, rest: String) {
        match self
            .routes
            .values_mut()
            .find(|route| route.turn == Some(turn) && !route.stale)
        {
            Some(route) => {
                route.cut = true;
                route.rest = rest + &route.rest;
            }
            None if !rest.trim().is_empty() => {
                self.floor.push(Item::Continue(rest.trim().to_owned()))
            }
            None => {}
        }
    }

    /// The provider's answer to a `say`.
    fn said(&mut self, turn: u64, text: String, last: bool, answer: Result<Value>) {
        let Some(say) = self.say.as_mut().filter(|say| say.turn == turn) else {
            return;
        };
        say.in_flight = false;
        match answer {
            Ok(answer) if answer["stale"] == true => say.stale = true,
            Ok(answer) if answer["cut"] == true => {
                say.cut = true;
                let rest = text + &std::mem::take(&mut say.text);
                match self
                    .routes
                    .values_mut()
                    .find(|route| route.turn == Some(turn) && !route.stale)
                {
                    Some(route) => {
                        route.cut = true;
                        route.rest = rest + &route.rest;
                    }
                    // Its model answer already ended: the rest waits for the floor.
                    None if !rest.trim().is_empty() => {
                        self.floor.push(Item::Continue(rest.trim().to_owned()));
                    }
                    None => {}
                }
            }
            Ok(_) => say.finished = last,
            // The hub ends a call whose provider is gone; until then words
            // are dropped, never sent twice.
            Err(_) => say.finished = last,
        }
    }

    /// Activity feed entries: the focused agent finished, or asks.
    fn news(&mut self, events: &[Value]) {
        for event in events {
            if event["conversation_key"].as_str() != Some(self.view.conversation_key.as_str())
                || self.view.conversation_key.is_empty()
            {
                continue;
            }
            match event["kind"].as_str() {
                Some("question" | "approval") => self.floor.push(Item::Question),
                Some("finished" | "error" | "limited" | "exited") => {
                    self.floor.push(Item::Finished);
                    self.running_since = None;
                    self.progress_at = None;
                }
                _ => {}
            }
            self.dirty = true;
        }
    }

    /// Queues progress worth saying: while the agent runs, past its first
    /// seconds, at most once per `every`, and only with something new.
    fn progress(&mut self, every: Duration) {
        if self.view.state != "running" {
            self.running_since = None;
            return;
        }
        let now = Instant::now();
        let since = *self.running_since.get_or_insert(now);
        if now.duration_since(since) < FIRST_PROGRESS
            || self
                .progress_at
                .is_some_and(|at| now.duration_since(at) < every)
            || !self.digest.progress_grew(&self.view)
        {
            return;
        }
        self.progress_at = Some(now);
        self.floor.push(Item::Progress);
    }
}
