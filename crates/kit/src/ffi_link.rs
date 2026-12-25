//! The iOS kit's bindings for the link, requests, launching, places, and
//! secret cards: wire values come in as their JSON, results go out as records.
use crate::secret_card::{self, SecretCardWords};

/// A secret card's words, from its wire JSON; none when it cannot be read.
/// `harnesses` is the snapshot's list, in JSON.
#[uniffi::export]
pub fn secret_card_words(card: &str, harnesses: &str) -> Option<SecretCardWords> {
    let card = serde_json::from_str(card).ok()?;
    Some(secret_card::words(
        &card,
        &crate::harnesses::read(harnesses),
    ))
}

#[uniffi::export]
pub fn secret_time_left(expires_ms: i64, now_ms: i64) -> String {
    secret_card::time_left(expires_ms, now_ms)
}

/// One text rule for secret cards: text without its format characters, set
/// in its own direction.
#[uniffi::export]
pub fn secret_isolated(text: &str) -> String {
    secret_card::isolated(text)
}

/// Text in quotes under the same rule, its own double quotes made single.
#[uniffi::export]
pub fn secret_quoted(text: &str) -> String {
    secret_card::quoted(text)
}

/// The same text without its format characters, for a block of its own.
#[uniffi::export]
pub fn secret_plain(text: &str) -> String {
    secret_card::plain(text)
}

use crate::agent_toasts::{self, AgentToast, ToastSubject};
use crate::launch::{self, DeletedChat, DeletionWords, KitLaunchPick, PlaceView};

/// A project as the new chat and its pickers show it: its folder as people
/// read it, each of its places, and whether starting there asks where,
/// asked once as the project changes.
#[derive(uniffi::Record)]
pub struct KitSessionView {
    pub short_path: String,
    pub places: Vec<PlaceView>,
    /// A tap on it in the new-agent dialog picks a place first (`offers_places`).
    pub offers_places: bool,
    /// A new agent there picks a place (`picks_place`).
    pub picks_place: bool,
}

/// `project` is a `launch::LaunchProject` as JSON.
#[uniffi::export]
pub fn launch_session_view(project: &str) -> KitSessionView {
    let project: launch::LaunchProject = serde_json::from_str(project).unwrap_or_default();
    KitSessionView {
        short_path: launch::short_path(&project.cwd),
        places: project
            .places
            .iter()
            .map(|place| launch::place_view(place, &project.name, project.chats))
            .collect(),
        offers_places: project.offers_places(),
        picks_place: project.picks_place(),
    }
}

#[uniffi::export]
pub fn launch_place_title(place: &str) -> String {
    launch::place_title(place)
}

#[uniffi::export]
pub fn launch_short_path(path: &str) -> String {
    launch::short_path(path)
}

use crate::new_agent::{KitNewAgent, KitNewAgentWords, KitProjectRow};

/// A new agent's form (`new_agent::new_agent`) for `ask`, a `NewAgentAsk` as
/// JSON; `options` is `agents options` and `harnesses` the snapshot's list,
/// as JSON.
#[uniffi::export]
pub fn new_agent_form(ask: &str, options: &str, harnesses: &str) -> KitNewAgent {
    crate::new_agent::new_agent(
        &serde_json::from_str(ask).unwrap_or_default(),
        crate::logins::parse(options).as_ref(),
        &crate::harnesses::read(harnesses),
    )
}

/// The rows of `projects`, a JSON list of `LaunchProject`, in that form.
#[uniffi::export]
pub fn new_agent_rows(
    projects: &str,
    ask: &str,
    options: &str,
    harnesses: &str,
) -> Vec<KitProjectRow> {
    crate::new_agent::rows(
        &serde_json::from_str::<Vec<_>>(projects).unwrap_or_default(),
        &serde_json::from_str(ask).unwrap_or_default(),
        crate::logins::parse(options).as_ref(),
        &crate::harnesses::read(harnesses),
    )
}

#[uniffi::export]
pub fn new_agent_words() -> KitNewAgentWords {
    crate::new_agent::words()
}

/// The projects a search finds, by index, from each one's name and folder.
#[uniffi::export]
pub fn launch_search(names: Vec<String>, cwds: Vec<String>, query: &str) -> Vec<u32> {
    let projects: Vec<(String, String)> = names.into_iter().zip(cwds).collect();
    launch::search(&projects, query)
}

#[uniffi::export]
pub fn launch_model_problem(typed: &str) -> Option<String> {
    launch::model_problem(typed)
}

#[uniffi::export]
pub fn launch_typed_model(typed: &str) -> Option<String> {
    launch::typed_model(typed)
}

#[uniffi::export]
pub fn launch_default_label(fallback: Option<String>) -> String {
    launch::default_label(fallback.as_deref())
}

#[uniffi::export]
pub fn launch_choice_summary(
    model: Option<String>,
    effort: Option<String>,
    queued: bool,
) -> String {
    launch::choice_summary(model.as_deref(), effort.as_deref(), queued)
}

#[uniffi::export]
pub fn launch_team_summary(pick: KitLaunchPick, fallback: KitLaunchPick) -> String {
    launch::team_summary(&pick, &fallback)
}

#[uniffi::export]
pub fn launch_deletion_words(titles: Vec<String>) -> DeletionWords {
    launch::deletion_words(&titles)
}

#[uniffi::export]
pub fn launch_deletion_outcome(
    deleted: Vec<DeletedChat>,
    total: u32,
    error: Option<String>,
) -> AgentToast {
    launch::deletion_outcome(&deleted, total, error.as_deref())
}

/// The toast after an `agents` action; `outcome` is `done`, `failed`,
/// `uncertain`, or `unread`.
#[uniffi::export]
pub fn agent_action_toast(
    action: &str,
    outcome: &str,
    message: &str,
    subject: ToastSubject,
) -> Option<AgentToast> {
    let outcome = crate::exports::wire_name(outcome)?;
    agent_toasts::agent_toast(action, outcome, message, &subject)
}

#[uniffi::export]
pub fn agent_refusal_words(message: &str) -> String {
    agent_toasts::refusal_words(message)
}

#[uniffi::export]
pub fn agent_idle_words(ms: i64) -> String {
    agent_toasts::idle_words(ms)
}

use crate::carry::CarryTopic;
use crate::carry_switch::CarrySwitch;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

/// Where the old endpoint's chats are on the new one (`carry_switch::CarryMoves`).
#[derive(uniffi::Record)]
pub struct KitCarryMoves {
    /// Each old chat's counterpart; none: the list shows instead. A chat not named stays.
    pub opens: HashMap<String, Option<String>>,
    pub waiting: Vec<String>,
    pub drafts: HashMap<String, String>,
}

/// An endpoint switch, from the old endpoint's chats to the new one's.
#[derive(uniffi::Object)]
pub struct KitCarrySwitch(Mutex<CarrySwitch>);

fn carry_topics(topics: Vec<crate::carry::ffi::KitCarryTopic>) -> Vec<CarryTopic> {
    topics
        .into_iter()
        .map(|topic| CarryTopic {
            id: topic.id,
            fleet_key: topic.fleet_key,
        })
        .collect()
}

fn carry_moves(moves: crate::carry_switch::CarryMoves) -> KitCarryMoves {
    KitCarryMoves {
        opens: moves.opens.into_iter().collect(),
        waiting: moves.waiting,
        drafts: moves.drafts.into_iter().collect(),
    }
}

#[uniffi::export]
impl KitCarrySwitch {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(CarrySwitch::default())))
    }

    pub fn is_waiting(&self) -> bool {
        self.0.lock().unwrap().is_waiting()
    }

    pub fn switched(&self, topics: Vec<crate::carry::ffi::KitCarryTopic>) {
        self.0.lock().unwrap().switched(&carry_topics(topics));
    }

    pub fn landed(
        &self,
        topics: Vec<crate::carry::ffi::KitCarryTopic>,
        drafts: HashMap<String, String>,
    ) -> Option<KitCarryMoves> {
        let drafts: BTreeMap<String, String> = drafts.into_iter().collect();
        self.0
            .lock()
            .unwrap()
            .landed(&carry_topics(topics), &drafts)
            .map(carry_moves)
    }

    pub fn named(
        &self,
        topics: Vec<crate::carry::ffi::KitCarryTopic>,
        drafts: HashMap<String, String>,
    ) -> Option<KitCarryMoves> {
        let drafts: BTreeMap<String, String> = drafts.into_iter().collect();
        self.0
            .lock()
            .unwrap()
            .named(&carry_topics(topics), &drafts)
            .map(carry_moves)
    }

    pub fn give_up(&self) -> Vec<String> {
        self.0.lock().unwrap().give_up()
    }
}

/// How long a chat waits for the new endpoint to name it after a switch.
#[uniffi::export]
pub fn carry_wait_ms() -> i64 {
    crate::carry_switch::WAIT_MS
}

use crate::requests::{self, Fetches};

/// How a request is retried (`requests`): `read` goes again after a busy
/// refusal, `resent` once more on the next connection.
#[derive(uniffi::Record)]
pub struct KitRequestKind {
    pub read: bool,
    pub resent: bool,
}

#[uniffi::export]
pub fn request_kind(kind: &str, action: &str) -> KitRequestKind {
    KitRequestKind {
        read: requests::is_read(kind, action),
        resent: requests::resent_on_reconnect(kind, action),
    }
}

/// The pause in ms before a busy read goes again after `tries` busy refusals; none once they ran out.
#[uniffi::export]
pub fn request_busy_pause(tries: u32) -> Option<i64> {
    requests::busy_pause(tries as usize)
}

/// Requests' fixed words and times.
#[derive(uniffi::Record)]
pub struct KitRequestWords {
    pub offline: String,
    pub timed_out: String,
    pub dropped: String,
    pub again_once: String,
    pub again_twice: String,
    pub fetch_timeout_ms: i64,
}

#[uniffi::export]
pub fn request_words() -> KitRequestWords {
    KitRequestWords {
        offline: requests::OFFLINE.into(),
        timed_out: requests::TIMED_OUT.into(),
        dropped: requests::DROPPED.into(),
        again_once: requests::AGAIN_ONCE.into(),
        again_twice: requests::AGAIN_TWICE.into(),
        fetch_timeout_ms: requests::FETCH_TIMEOUT_MS,
    }
}

/// Attachments whose fetch a view gave up on (`requests::Fetches`).
#[derive(uniffi::Object)]
pub struct KitFetches(Mutex<Fetches>);

#[uniffi::export]
impl KitFetches {
    #[uniffi::constructor]
    pub fn new(first_ms: i64) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Fetches::new(first_ms))))
    }

    /// The pause in ms before `id` is offered again; none when not now.
    pub fn gave_up(&self, id: &str) -> Option<i64> {
        self.0.lock().unwrap().gave_up(id)
    }

    /// Its pause ended: whether to offer it again.
    pub fn pause_ended(&self, id: &str) -> bool {
        self.0.lock().unwrap().pause_ended(id)
    }

    /// `id` came: nothing more to offer.
    pub fn fetched(&self, id: &str) {
        self.0.lock().unwrap().fetched(id);
    }

    /// A welcome: each to offer again, their pauses started over.
    pub fn welcome(&self) -> Vec<String> {
        self.0.lock().unwrap().welcome()
    }
}

use crate::link::{self, Heard, HeardFrame, Link, Pairing, Refusal};

/// One device's link without its socket (`link::Link`).
#[derive(uniffi::Object)]
pub struct KitLink(Mutex<Link>);

#[uniffi::export]
impl KitLink {
    /// A device that holds `token`.
    #[uniffi::constructor]
    pub fn with_token(token: &str) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Link::with_token(token))))
    }

    /// A device pairing with `code` under `device`'s name.
    #[uniffi::constructor]
    pub fn pairing(code: &str, device: &str) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Link::pairing(code, device))))
    }

    pub fn token(&self) -> Option<String> {
        self.0.lock().unwrap().token().map(str::to_owned)
    }

    pub fn resync(&self) {
        self.0.lock().unwrap().resync();
    }

    /// A connection starts: not welcomed until it says so.
    pub fn connecting(&self) {
        self.0.lock().unwrap().connecting();
    }

    /// Whether the next hello asks for the full state.
    pub fn fresh(&self) -> bool {
        self.0.lock().unwrap().fresh()
    }

    /// Whether the device shows live edits; every later hello says when off.
    pub fn set_live_diffs(&self, on: bool) {
        self.0.lock().unwrap().set_live_diffs(on);
    }

    /// A connection opened: its first frame, as JSON.
    pub fn opened(&self, epoch: &str, seq: u64, known: Vec<String>, stream: bool) -> String {
        self.0.lock().unwrap().opened(epoch, seq, &known, stream)
    }

    pub fn heard(&self, frame: HeardFrame) -> Heard {
        self.0.lock().unwrap().heard(&frame)
    }

    pub fn welcomed(&self) -> bool {
        self.0.lock().unwrap().welcomed()
    }

    pub fn retry_delay(&self, jitter: f64, has_workers: bool) -> f64 {
        self.0.lock().unwrap().retry_delay(jitter, has_workers)
    }

    pub fn nudged(&self) {
        self.0.lock().unwrap().nudged();
    }

    pub fn trial_hello(&self) -> Option<String> {
        self.0.lock().unwrap().trial_hello()
    }
}

/// The link's timings, in ms.
#[derive(uniffi::Record)]
pub struct KitLinkTimes {
    pub check_after_ms: i64,
    pub ping_wait_ms: i64,
    pub reconnect_wait_ms: i64,
    pub connect_timeout_ms: i64,
    pub ping_interval_ms: i64,
}

#[uniffi::export]
pub fn link_times() -> KitLinkTimes {
    KitLinkTimes {
        check_after_ms: link::CHECK_AFTER_MS,
        ping_wait_ms: link::PING_WAIT_MS,
        reconnect_wait_ms: link::RECONNECT_WAIT_MS,
        connect_timeout_ms: link::CONNECT_TIMEOUT_MS,
        ping_interval_ms: link::PING_INTERVAL_MS,
    }
}

#[uniffi::export]
pub fn link_needs_check(last_frame_ms: i64, now_ms: i64, after_ms: i64) -> bool {
    link::needs_check(last_frame_ms, now_ms, after_ms)
}

#[uniffi::export]
pub fn link_silent(last_frame_ms: i64, now_ms: i64, interval_ms: i64) -> bool {
    link::silent(last_frame_ms, now_ms, interval_ms)
}

#[uniffi::export]
pub fn link_trial_answer(kind: &str) -> Option<bool> {
    link::trial_answer(kind)
}

#[uniffi::export]
pub fn link_refusal(code: &str, saved: Option<String>, tried: &str) -> Refusal {
    link::refusal(code, saved.as_deref(), tried)
}

#[uniffi::export]
pub fn link_server_url(text: &str, loopback_plain: bool) -> Option<String> {
    link::server_url(text, loopback_plain)
}

#[uniffi::export]
pub fn link_normalize_code(code: &str) -> String {
    link::normalize_code(code)
}

#[uniffi::export]
pub fn link_pairing(server: &str, code: &str, loopback_plain: bool) -> Option<Pairing> {
    link::pairing(server, code, loopback_plain)
}

#[uniffi::export]
pub fn link_pairing_link(text: &str, loopback_plain: bool) -> Option<Pairing> {
    link::pairing_link(text, loopback_plain)
}

#[uniffi::export]
pub fn link_entered_pairing(
    code: &str,
    server: &str,
    last: Option<String>,
    loopback_plain: bool,
) -> Option<Pairing> {
    link::entered_pairing(code, server, last.as_deref(), loopback_plain)
}

/// The request that turns live edits on or off for the open connection.
#[uniffi::export]
pub fn link_live_diffs_frame(on: bool) -> String {
    crate::link::Link::live_diffs_frame(on)
}
