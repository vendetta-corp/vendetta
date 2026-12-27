//! The web client's bindings for the link, requests, launching, places, and
//! secret cards: wire values and results go as JSON text, times as numbers.
use crate::secret_card;
use wasm_bindgen::prelude::*;

/// A secret card's words as JSON, from its wire JSON; none when it cannot be
/// read. `harnesses` is the snapshot's list, in JSON.
#[wasm_bindgen(js_name = secretCardWords)]
pub fn secret_card_words(card: &str, harnesses: &str) -> Option<String> {
    let card = serde_json::from_str(card).ok()?;
    serde_json::to_string(&secret_card::words(
        &card,
        &crate::harnesses::read(harnesses),
    ))
    .ok()
}

#[wasm_bindgen(js_name = secretTimeLeft)]
pub fn secret_time_left(expires_ms: Option<f64>, now_ms: f64) -> String {
    secret_card::time_left(expires_ms.map(|at| at as i64), now_ms as i64)
}

/// One text rule for secret cards: text without its format characters, set
/// in its own direction.
#[wasm_bindgen(js_name = secretIsolated)]
pub fn secret_isolated(text: &str) -> String {
    secret_card::isolated(text)
}

/// Text in quotes under the same rule, its own double quotes made single.
#[wasm_bindgen(js_name = secretQuoted)]
pub fn secret_quoted(text: &str) -> String {
    secret_card::quoted(text)
}

/// The same text without its format characters, for a block of its own.
#[wasm_bindgen(js_name = secretPlain)]
pub fn secret_plain(text: &str) -> String {
    secret_card::plain(text)
}

use crate::{agent_toasts, launch};

/// The places of `project` (`launch::LaunchProject` JSON) as a picker lists
/// them, as JSON (`launch::PlaceView`).
#[wasm_bindgen(js_name = launchPlaceViews)]
pub fn launch_place_views(project: &str) -> String {
    let project: launch::LaunchProject = serde_json::from_str(project).unwrap_or_default();
    serde_json::to_string(&project.views()).unwrap_or_default()
}

#[wasm_bindgen(js_name = launchPlaceTitle)]
pub fn launch_place_title(place: &str) -> String {
    launch::place_title(place)
}

#[wasm_bindgen(js_name = launchShortPath)]
pub fn launch_short_path(path: &str) -> String {
    launch::short_path(path)
}

/// `[offersPlaces, picksPlace]` for `project` (`launch::LaunchProject` JSON).
#[wasm_bindgen(js_name = launchPlaceChoice)]
pub fn launch_place_choice(project: &str) -> Vec<u8> {
    let project: launch::LaunchProject = serde_json::from_str(project).unwrap_or_default();
    vec![project.offers_places() as u8, project.picks_place() as u8]
}

/// A new agent's form as JSON (`new_agent::new_agent`); `ask`, `options` and
/// `harnesses` are JSON.
#[wasm_bindgen(js_name = newAgentForm)]
pub fn new_agent_form(ask: &str, options: &str, harnesses: &str) -> String {
    serde_json::to_string(&crate::new_agent::new_agent(
        &serde_json::from_str(ask).unwrap_or_default(),
        crate::logins::parse(options).as_ref(),
        &crate::harnesses::read(harnesses),
    ))
    .unwrap_or_default()
}

/// The rows of `projects` in that form, as JSON.
#[wasm_bindgen(js_name = newAgentRows)]
pub fn new_agent_rows(projects: &str, ask: &str, options: &str, harnesses: &str) -> String {
    serde_json::to_string(&crate::new_agent::rows(
        &serde_json::from_str::<Vec<_>>(projects).unwrap_or_default(),
        &serde_json::from_str(ask).unwrap_or_default(),
        crate::logins::parse(options).as_ref(),
        &crate::harnesses::read(harnesses),
    ))
    .unwrap_or_default()
}

/// `new_agent::words` as JSON.
#[wasm_bindgen(js_name = newAgentWords)]
pub fn new_agent_words() -> String {
    serde_json::to_string(&crate::new_agent::words()).unwrap_or_default()
}

/// The projects a search finds, by index; `projects` is JSON `[[name, cwd], …]`.
#[wasm_bindgen(js_name = launchSearch)]
pub fn launch_search(projects: &str, query: &str) -> Vec<u32> {
    let projects: Vec<(String, String)> = serde_json::from_str(projects).unwrap_or_default();
    launch::search(&projects, query)
}

#[wasm_bindgen(js_name = launchModelProblem)]
pub fn launch_model_problem(typed: &str) -> Option<String> {
    launch::model_problem(typed)
}

#[wasm_bindgen(js_name = launchDefaultLabel)]
pub fn launch_default_label(fallback: Option<String>) -> String {
    launch::default_label(fallback.as_deref())
}

#[wasm_bindgen(js_name = launchChoiceSummary)]
pub fn launch_choice_summary(
    model: Option<String>,
    effort: Option<String>,
    queued: bool,
) -> String {
    launch::choice_summary(model.as_deref(), effort.as_deref(), queued)
}

/// The deletion's question and message, as JSON; `titles` is a JSON list.
#[wasm_bindgen(js_name = launchDeletionWords)]
pub fn launch_deletion_words(titles: &str) -> String {
    let titles: Vec<String> = serde_json::from_str(titles).unwrap_or_default();
    serde_json::to_string(&launch::deletion_words(&titles)).unwrap_or_default()
}

/// The toast once deletions are done, as JSON `{text, tone, stays}`; `deleted` is a
/// JSON list of `{title, continues?}`, `waiting` of `{title, computer?, kept?}`, `stayed` of `{title, why, uncertain?}`.
#[wasm_bindgen(js_name = launchDeletionOutcome)]
pub fn launch_deletion_outcome(deleted: &str, waiting: &str, stayed: &str) -> String {
    let deleted: Vec<launch::DeletedChat> = serde_json::from_str(deleted).unwrap_or_default();
    let waiting: Vec<launch::WaitingChat> = serde_json::from_str(waiting).unwrap_or_default();
    let stayed: Vec<launch::StayedChat> = serde_json::from_str(stayed).unwrap_or_default();
    serde_json::to_string(&launch::deletion_outcome(&deleted, &waiting, &stayed))
        .unwrap_or_default()
}

/// The toast after an `agents` action, as JSON `{text, tone, stays}`; `subject` is JSON.
#[wasm_bindgen(js_name = agentActionToast)]
pub fn agent_action_toast(
    action: &str,
    outcome: &str,
    message: &str,
    subject: &str,
) -> Option<String> {
    let outcome = crate::exports::wire_name(outcome)?;
    let subject: agent_toasts::ToastSubject = serde_json::from_str(subject).unwrap_or_default();
    serde_json::to_string(&agent_toasts::agent_toast(
        action, outcome, message, &subject,
    )?)
    .ok()
}

#[wasm_bindgen(js_name = agentIdleWords)]
pub fn agent_idle_words(ms: f64) -> String {
    agent_toasts::idle_words(ms as i64)
}

/// An endpoint switch, from the old endpoint's chats to the new one's
/// (`carry_switch`), with topics and drafts as JSON.
#[wasm_bindgen]
pub struct CarrySwitch(crate::carry_switch::CarrySwitch);

#[wasm_bindgen]
impl CarrySwitch {
    #[wasm_bindgen(constructor)]
    pub fn new() -> CarrySwitch {
        CarrySwitch(Default::default())
    }

    #[wasm_bindgen(js_name = isWaiting)]
    pub fn is_waiting(&self) -> bool {
        self.0.is_waiting()
    }

    /// `topics`: `[{id, fleet_key}]`.
    pub fn switched(&mut self, topics: &str) {
        self.0
            .switched(&serde_json::from_str::<Vec<_>>(topics).unwrap_or_default());
    }

    /// The moves as JSON `{opens, waiting, drafts}`, or none.
    pub fn landed(&mut self, topics: &str, drafts: &str) -> Option<String> {
        let topics: Vec<_> = serde_json::from_str(topics).unwrap_or_default();
        let drafts = serde_json::from_str(drafts).unwrap_or_default();
        serde_json::to_string(&self.0.landed(&topics, &drafts)?).ok()
    }

    pub fn named(&mut self, topics: &str, drafts: &str) -> Option<String> {
        let topics: Vec<_> = serde_json::from_str(topics).unwrap_or_default();
        let drafts = serde_json::from_str(drafts).unwrap_or_default();
        serde_json::to_string(&self.0.named(&topics, &drafts)?).ok()
    }

    #[wasm_bindgen(js_name = giveUp)]
    pub fn give_up(&mut self) -> Vec<String> {
        self.0.give_up()
    }
}

impl Default for CarrySwitch {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen(js_name = carryWaitMs)]
pub fn carry_wait_ms() -> f64 {
    crate::carry_switch::WAIT_MS as f64
}

/// How a request is retried (`requests`): `[read, resent]`.
#[wasm_bindgen(js_name = requestKind)]
pub fn request_kind(kind: &str, action: &str) -> Vec<u8> {
    vec![
        crate::requests::is_read(kind, action) as u8,
        crate::requests::resent_on_reconnect(kind, action) as u8,
    ]
}

/// The pause in ms before a busy read goes again after `tries` busy refusals; none once they ran out.
#[wasm_bindgen(js_name = requestBusyPause)]
pub fn request_busy_pause(tries: u32) -> Option<f64> {
    crate::requests::busy_pause(tries as usize).map(|ms| ms as f64)
}

/// Requests' fixed words and times, as JSON.
#[wasm_bindgen(js_name = requestWords)]
pub fn request_words() -> String {
    use crate::requests::*;
    serde_json::json!({"offline": OFFLINE, "timedOut": TIMED_OUT, "dropped": DROPPED,
                       "againOnce": AGAIN_ONCE, "againTwice": AGAIN_TWICE, "fetchTimeoutMs": FETCH_TIMEOUT_MS})
        .to_string()
}

/// Attachments whose fetch a view gave up on (`requests::Fetches`).
#[wasm_bindgen]
pub struct KitFetches(crate::requests::Fetches);

#[wasm_bindgen]
impl KitFetches {
    #[wasm_bindgen(constructor)]
    pub fn new(first_ms: f64) -> KitFetches {
        KitFetches(crate::requests::Fetches::new(first_ms as i64))
    }

    /// The pause in ms before `id` is offered again; none when not now.
    #[wasm_bindgen(js_name = gaveUp)]
    pub fn gave_up(&mut self, id: &str) -> Option<f64> {
        self.0.gave_up(id).map(|ms| ms as f64)
    }

    #[wasm_bindgen(js_name = pauseEnded)]
    pub fn pause_ended(&mut self, id: &str) -> bool {
        self.0.pause_ended(id)
    }

    pub fn fetched(&mut self, id: &str) {
        self.0.fetched(id);
    }

    pub fn welcome(&mut self) -> Vec<String> {
        self.0.welcome()
    }
}

/// One device's link without its socket (`link::Link`).
#[wasm_bindgen]
pub struct KitLink(crate::link::Link);

#[wasm_bindgen]
impl KitLink {
    /// A device that holds `token`.
    #[wasm_bindgen(js_name = withToken)]
    pub fn with_token(token: &str) -> KitLink {
        KitLink(crate::link::Link::with_token(token))
    }

    /// A device pairing with `code` under `device`'s name.
    pub fn pairing(code: &str, device: &str) -> KitLink {
        KitLink(crate::link::Link::pairing(code, device))
    }

    pub fn token(&self) -> Option<String> {
        self.0.token().map(str::to_owned)
    }

    pub fn resync(&mut self) {
        self.0.resync();
    }

    /// A connection starts: not welcomed until it says so.
    pub fn connecting(&mut self) {
        self.0.connecting();
    }

    pub fn fresh(&self) -> bool {
        self.0.fresh()
    }

    /// Whether the device shows live edits; every later hello says when off.
    #[wasm_bindgen(js_name = setLiveDiffs)]
    pub fn set_live_diffs(&mut self, on: bool) {
        self.0.set_live_diffs(on);
    }

    /// The request that turns live edits on or off for the open connection.
    #[wasm_bindgen(js_name = liveDiffsFrame)]
    pub fn live_diffs_frame(on: bool) -> String {
        crate::link::Link::live_diffs_frame(on)
    }

    /// A connection opened: its first frame, as JSON; `known` as a JSON array.
    pub fn opened(&mut self, epoch: &str, seq: f64, known: &str, stream: bool) -> String {
        let known: Vec<String> = serde_json::from_str(known).unwrap_or_default();
        self.0.opened(epoch, seq as u64, &known, stream)
    }

    /// What a frame (its JSON text) says of the link, as JSON `link::Heard`.
    pub fn heard(&mut self, frame: &str) -> String {
        let frame = serde_json::from_str(frame)
            .map(|v| crate::link::heard_frame(&v))
            .unwrap_or_default();
        serde_json::to_string(&self.0.heard(&frame)).unwrap_or_default()
    }

    pub fn welcomed(&self) -> bool {
        self.0.welcomed()
    }

    #[wasm_bindgen(js_name = retryDelay)]
    pub fn retry_delay(&mut self, jitter: f64, has_workers: bool) -> f64 {
        self.0.retry_delay(jitter, has_workers)
    }

    pub fn nudged(&mut self) {
        self.0.nudged();
    }

    #[wasm_bindgen(js_name = trialHello)]
    pub fn trial_hello(&self) -> Option<String> {
        self.0.trial_hello()
    }
}

/// The link's timings in ms, as JSON.
#[wasm_bindgen(js_name = linkTimes)]
pub fn link_times() -> String {
    use crate::link::*;
    serde_json::json!({
        "checkAfterMs": CHECK_AFTER_MS, "pingWaitMs": PING_WAIT_MS, "reconnectWaitMs": RECONNECT_WAIT_MS,
        "connectTimeoutMs": CONNECT_TIMEOUT_MS, "pingIntervalMs": PING_INTERVAL_MS,
    })
    .to_string()
}

#[wasm_bindgen(js_name = linkNeedsCheck)]
pub fn link_needs_check(last_frame_ms: f64, now_ms: f64, after_ms: f64) -> bool {
    crate::link::needs_check(last_frame_ms as i64, now_ms as i64, after_ms as i64)
}

#[wasm_bindgen(js_name = linkSilent)]
pub fn link_silent(last_frame_ms: f64, now_ms: f64, interval_ms: f64) -> bool {
    crate::link::silent(last_frame_ms as i64, now_ms as i64, interval_ms as i64)
}

/// 1 the coordinator answered, 0 it refused, none to keep listening.
#[wasm_bindgen(js_name = linkTrialAnswer)]
pub fn link_trial_answer(kind: &str) -> Option<u8> {
    crate::link::trial_answer(kind).map(u8::from)
}

/// `saved_token`, `pair` or `say`.
#[wasm_bindgen(js_name = linkRefusal)]
pub fn link_refusal(code: &str, saved: Option<String>, tried: &str) -> String {
    serde_json::to_value(crate::link::refusal(code, saved.as_deref(), tried))
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn pairing_json(found: Option<crate::link::Pairing>) -> Option<String> {
    found.and_then(|p| serde_json::to_string(&p).ok())
}

/// `{url, code}` as JSON, or none.
#[wasm_bindgen(js_name = linkPairing)]
pub fn link_pairing(server: &str, code: &str, loopback_plain: bool) -> Option<String> {
    pairing_json(crate::link::pairing(server, code, loopback_plain))
}

#[wasm_bindgen(js_name = linkPairingLink)]
pub fn link_pairing_link(text: &str, loopback_plain: bool) -> Option<String> {
    pairing_json(crate::link::pairing_link(text, loopback_plain))
}

#[wasm_bindgen(js_name = linkEnteredPairing)]
pub fn link_entered_pairing(
    code: &str,
    server: &str,
    last: Option<String>,
    loopback_plain: bool,
) -> Option<String> {
    pairing_json(crate::link::entered_pairing(
        code,
        server,
        last.as_deref(),
        loopback_plain,
    ))
}
