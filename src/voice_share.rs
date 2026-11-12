//! Voice for people through the admin: a person's worker transcribes and
//! narrates with the admin's speech service (`muxscope-speech`), over the
//! instance link, so the admin's credentials never leave the admin. On the
//! admin's side, the peer methods serve only people who take voice from it,
//! within limits per person, and forward to the speech plugin on their
//! behalf; on a person's side, the worker routes its plugins' calls of the
//! speech service to the admin's for what its own lacks. Neither side keeps
//! or logs audio or text, and nothing is retried.

use anyhow::{Context, Result, anyhow, ensure};
use muxscope_protocol::{
    Caller, CallerKind, Event,
    services::{SPEECH, SPEECH_MAX_SECONDS, SPEECH_PIECE_CHARS, SPEECH_TOTAL_TIME},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

/// The most audio a person sends in one recording: its base64 fits a link frame.
pub const MAX_PERSON_AUDIO: usize = 16 * 1024 * 1024;
/// Transcriptions one person runs at once, and all people together.
const PERSON_TRANSCRIPTIONS: usize = 1;
const PEOPLE_TRANSCRIPTIONS: usize = 4;
/// Readings one person holds open, and how long one may sit unused.
const PERSON_READINGS: usize = 2;
const READING_IDLE: Duration = Duration::from_secs(120);
/// The most text one reading may read, its rewrite's lengthening included.
const READING_CHARS: usize = 40_000;
/// A link call that waits for the admin's answer longer than any recording takes.
const TRANSCRIBE_REPLY: Duration = SPEECH_TOTAL_TIME.saturating_add(Duration::from_secs(30));
const PIECE_REPLY: Duration = Duration::from_secs(320);
const OFFER_REPLY: Duration = Duration::from_secs(5);
/// How long a transcription or reading waits for the link to the admin.
const LINK_WAIT: Duration = Duration::from_secs(10);
/// An answer from the admin is asked again after this; a failed one at once.
const OFFER_FRESH: Duration = Duration::from_secs(5);
/// What a person's worker puts before a reading the admin opened.
const ADMIN_READING: &str = "admin:";

/// The speech plugin's answer that it does not serve this, or no plugin
/// serves speech at all.
fn unconfigured(error: &anyhow::Error) -> bool {
    let text = error.to_string();
    text.starts_with("speech_unconfigured") || text.starts_with("service_unknown")
}

/// A call of this worker's speech plugin for `person`.
fn speech(person: &str, method: &str, args: Value, stop: &AtomicBool) -> Result<Value> {
    crate::services::call_as_worker(SPEECH, method, args, Some(person), None, stop)
}

/// Only a preset crosses to people: a command is the admin's own program.
fn preset(rewrite: &Value) -> Value {
    let preset =
        rewrite["command"].as_array().is_none_or(Vec::is_empty) && rewrite["provider"].is_string();
    if !preset {
        return Value::Null;
    }
    let mut kept = serde_json::Map::new();
    for key in ["provider", "model", "effort", "timeout_seconds"] {
        if !rewrite[key].is_null() {
            kept.insert(key.into(), rewrite[key].clone());
        }
    }
    Value::Object(kept)
}

/// What the admin offers `person`: `{transcription, narration, rewrite}`.
fn offered(person: &str) -> Value {
    let offer = speech(person, "offer", json!({}), &AtomicBool::new(false)).unwrap_or_default();
    let narration = offer["narration"] == true;
    json!({
        "transcription": offer["transcription"].is_string(),
        "narration": narration,
        "rewrite": if narration { preset(&offer["rewrite"]) } else { Value::Null },
    })
}

/// Whether the admin serves `person` voice: someone in its registry who takes
/// it, as the socket their link came on names them.
fn serves(person: &crate::peers::identity::Person) -> Result<()> {
    ensure!(
        !person.admin,
        "voice_unavailable: the admin uses their own voice services"
    );
    let registry = crate::instances::registry::Store::peek(&muxscope_protocol::state_directory())?;
    let taken = registry.instances.iter().any(|instance| {
        instance.name == person.name
            && instance.state == crate::instances::registry::State::Ready
            && instance.voice == crate::instances::registry::Mode::Proxy
    });
    ensure!(
        taken,
        "voice_unavailable: the admin has not shared voice with {}",
        person.name
    );
    Ok(())
}

/// Calls in flight, by person, within a limit for each and one for all.
#[derive(Default)]
struct Counts(Mutex<HashMap<String, usize>>);

struct Counted<'a> {
    counts: &'a Counts,
    person: String,
}

impl Counts {
    fn take(&self, person: &str, each: usize, all: usize) -> Option<Counted<'_>> {
        let mut counts = self.0.lock().unwrap();
        let total: usize = counts.values().sum();
        let theirs = counts.entry(person.to_owned()).or_default();
        if *theirs >= each || total >= all {
            if *theirs == 0 {
                counts.remove(person);
            }
            return None;
        }
        *theirs += 1;
        Some(Counted {
            counts: self,
            person: person.to_owned(),
        })
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        let mut counts = self.counts.0.lock().unwrap();
        if let Some(count) = counts.get_mut(&self.person) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&self.person);
            }
        }
    }
}

static TRANSCRIPTIONS: std::sync::LazyLock<Counts> = std::sync::LazyLock::new(Counts::default);

/// One person's open reading on the admin: the speech plugin's reading it
/// stands for, and what the person read with it.
struct Open {
    person: String,
    reading: String,
    used: Instant,
    chars: usize,
    /// A piece is being read: each carries on from the one before.
    reading_piece: bool,
}

fn readings() -> &'static Mutex<HashMap<u64, Open>> {
    static READINGS: OnceLock<Mutex<HashMap<u64, Open>>> = OnceLock::new();
    READINGS.get_or_init(Mutex::default)
}

static NEXT_READING: AtomicU64 = AtomicU64::new(1);

/// Readings unused past [`READING_IDLE`], taken out to be closed.
fn expire(open: &mut HashMap<u64, Open>) -> Vec<Open> {
    let idle: Vec<u64> = open
        .iter()
        .filter(|(_, reading)| reading.used.elapsed() >= READING_IDLE)
        .map(|(id, _)| *id)
        .collect();
    idle.into_iter().filter_map(|id| open.remove(&id)).collect()
}

/// Closes readings at the speech plugin, which forgets idle ones on its own.
fn close(ended: Vec<Open>) {
    for open in ended {
        let _ = speech(
            &open.person,
            "narrate_end",
            json!({"reading": open.reading}),
            &AtomicBool::new(false),
        );
    }
}

fn theirs(open: &HashMap<u64, Open>, person: &str) -> usize {
    open.values().filter(|r| r.person == person).count()
}

/// The bytes base64 `text` holds, without decoding it.
fn decoded_len(text: &str) -> usize {
    let padding = text
        .bytes()
        .rev()
        .take(2)
        .filter(|byte| *byte == b'=')
        .count();
    (text.len() / 4 * 3 + [0, 0, 1, 2][text.len() % 4]).saturating_sub(padding)
}

/// Refuses a recording over [`MAX_PERSON_AUDIO`], before it goes anywhere.
fn too_large(audio: &str) -> Result<()> {
    ensure!(
        decoded_len(audio) <= MAX_PERSON_AUDIO,
        "voice_too_large: a recording sent to the admin is at most {} MiB",
        MAX_PERSON_AUDIO / (1024 * 1024)
    );
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscribeRequest {
    audio: String,
    max_seconds: u32,
}

/// The admin's peer methods for voice; `None` for any other method.
pub fn serve(
    person: &crate::peers::identity::Person,
    method: &str,
    params: Value,
    stop: &AtomicBool,
) -> Option<Result<Value>> {
    let result = match method {
        "voice_offer" => serves(person).map(|()| offered(&person.name)),
        "transcribe" => serves(person).and_then(|()| transcribe(person, params, stop)),
        "narrate_start" => serves(person).and_then(|()| narrate_start(person, stop)),
        "narrate_piece" => serves(person).and_then(|()| narrate_piece(person, params, stop)),
        "narrate_end" => Ok(narrate_end(person, &params)),
        _ => return None,
    };
    Some(result)
}

fn transcribe(
    person: &crate::peers::identity::Person,
    params: Value,
    stop: &AtomicBool,
) -> Result<Value> {
    let request: TranscribeRequest = serde_json::from_value(params)?;
    ensure!(
        (1..=SPEECH_MAX_SECONDS).contains(&request.max_seconds),
        "max_seconds is 1 to {SPEECH_MAX_SECONDS}"
    );
    too_large(&request.audio)?;
    let _slot = TRANSCRIPTIONS
        .take(&person.name, PERSON_TRANSCRIPTIONS, PEOPLE_TRANSCRIPTIONS)
        .context(
            "voice_busy: the admin is already transcribing for you; try again when it is done",
        )?;
    let heard = speech(
        &person.name,
        "transcribe",
        json!({"audio": request.audio, "max_seconds": request.max_seconds}),
        stop,
    )
    .map_err(|error| match unconfigured(&error) {
        true => anyhow!("voice_unavailable: the admin has no transcription service"),
        false => error,
    })?;
    Ok(json!({"text": heard["text"], "seconds": heard["seconds"], "cut": heard["cut"]}))
}

fn narrate_start(person: &crate::peers::identity::Person, stop: &AtomicBool) -> Result<Value> {
    let room = || -> Result<()> {
        let ended = {
            let mut open = readings().lock().unwrap();
            let ended = expire(&mut open);
            ensure!(
                theirs(&open, &person.name) < PERSON_READINGS,
                "voice_busy: you already have {PERSON_READINGS} readings open"
            );
            ended
        };
        close(ended);
        Ok(())
    };
    room()?;
    // The plugin loads the key: it may take a while, outside the lock.
    let started =
        speech(&person.name, "narrate_start", json!({}), stop).map_err(
            |error| match unconfigured(&error) {
                true => anyhow!("voice_unavailable: the admin has no narration voice"),
                false => error,
            },
        )?;
    let reading = started["reading"]
        .as_str()
        .context("The speech plugin started no reading")?
        .to_owned();
    if let Err(error) = room() {
        close(vec![Open {
            person: person.name.clone(),
            reading,
            used: Instant::now(),
            chars: 0,
            reading_piece: false,
        }]);
        return Err(error);
    }
    let id = NEXT_READING.fetch_add(1, Ordering::Relaxed);
    readings().lock().unwrap().insert(
        id,
        Open {
            person: person.name.clone(),
            reading,
            used: Instant::now(),
            chars: 0,
            reading_piece: false,
        },
    );
    Ok(json!({"reading": id}))
}

fn narrate_piece(
    person: &crate::peers::identity::Person,
    params: Value,
    stop: &AtomicBool,
) -> Result<Value> {
    let id = params["reading"].as_u64().context("reading is required")?;
    let text = params["text"].as_str().context("text is required")?;
    let chars = text.chars().count();
    ensure!(
        (1..=SPEECH_PIECE_CHARS).contains(&chars),
        "A piece is 1 to {SPEECH_PIECE_CHARS} characters"
    );
    let (reading, ended) = {
        let mut open = readings().lock().unwrap();
        let ended = expire(&mut open);
        let entry = open
            .get_mut(&id)
            .filter(|entry| entry.person == person.name)
            .context("voice_unknown_reading: that reading ended or is not yours")?;
        ensure!(
            !entry.reading_piece,
            "voice_busy: that reading is reading a piece already"
        );
        ensure!(
            entry.chars + chars <= READING_CHARS,
            "This reply is too long to read aloud"
        );
        entry.chars += chars;
        entry.used = Instant::now();
        entry.reading_piece = true;
        (entry.reading.clone(), ended)
    };
    close(ended);
    let read = speech(
        &person.name,
        "narrate_piece",
        json!({"reading": reading, "text": text}),
        stop,
    );
    if let Some(entry) = readings().lock().unwrap().get_mut(&id) {
        entry.used = Instant::now();
        entry.reading_piece = false;
    }
    let read = read?;
    Ok(json!({"mime": read["mime"], "seconds": read["seconds"], "audio": read["audio"]}))
}

fn narrate_end(person: &crate::peers::identity::Person, params: &Value) -> Value {
    if let Some(id) = params["reading"].as_u64() {
        let ended = {
            let mut open = readings().lock().unwrap();
            match open.get(&id) {
                Some(entry) if entry.person == person.name => open.remove(&id),
                _ => None,
            }
        };
        close(ended.into_iter().collect());
    }
    json!({})
}

/// A supervised plugin's call of the speech service: its own worker's
/// plugin's, and, for a person who takes voice from the admin, the admin's
/// for what their own lacks or when they run none.
pub fn route(
    publish: &dyn Fn(&Event),
    method: &str,
    args: Value,
    plugin: String,
    deadline: Option<Duration>,
    stop: &AtomicBool,
) -> Result<Value> {
    let caller = Caller {
        kind: CallerKind::Plugin,
        plugin: Some(plugin),
        on_behalf: None,
    };
    let local = |args: Value| {
        crate::services::call(
            publish,
            SPEECH,
            method,
            args,
            caller.clone(),
            deadline,
            stop,
        )
    };
    if !takes_voice(&muxscope_protocol::state_directory()) {
        return local(args);
    }
    match method {
        "offer" => Ok(merge(local(json!({})).ok(), admin_offer())),
        "transcribe" => match local(args.clone()) {
            Err(error) if unconfigured(&error) => transcribe_via_admin(args, stop),
            other => other,
        },
        "narrate_start" => match local(args) {
            Err(error) if unconfigured(&error) => {
                let started = narrate_via_admin("narrate_start", json!({}))?;
                let id = started["reading"]
                    .as_u64()
                    .context("The admin started no reading")?;
                Ok(json!({"reading": format!("{ADMIN_READING}{id}")}))
            }
            other => other,
        },
        "narrate_piece" | "narrate_end" => {
            let admins = args["reading"]
                .as_str()
                .and_then(|reading| reading.strip_prefix(ADMIN_READING))
                .map(str::parse::<u64>);
            match admins {
                Some(id) => {
                    let mut args = args;
                    args["reading"] = json!(id.context("reading is not one the admin opened")?);
                    narrate_via_admin(method, args)
                }
                None => local(args),
            }
        }
        _ => local(args),
    }
}

/// What this person has: their own speech plugin's offer, and the admin's
/// for what it lacks.
fn merge(own: Option<Value>, admin: Option<Value>) -> Value {
    let own = own.unwrap_or_default();
    let admin = admin.unwrap_or_default();
    let transcription = if own["transcription"].is_string() {
        own["transcription"].clone()
    } else if admin["transcription"] == true {
        json!("admin")
    } else {
        Value::Null
    };
    let (narration, rewrite) = if own["narration"] == true {
        (true, own["rewrite"].clone())
    } else if admin["narration"] == true {
        (true, admin["rewrite"].clone())
    } else {
        (false, Value::Null)
    };
    json!({"transcription": transcription, "narration": narration, "rewrite": rewrite})
}

// A person's side.

/// Whether this worker takes voice from the admin: `shared.json` in its
/// state folder, which `instance share` writes.
pub fn takes_voice(state: &Path) -> bool {
    crate::instances::setup::shared(state)
        .is_some_and(|modes| modes.voice == crate::instances::registry::Mode::Proxy)
}
/// The admin's link, once linked, waiting up to `wait` for it.
fn admin_link(wait: Duration) -> Result<(Arc<crate::peers::Peers>, Arc<crate::peers::link::Link>)> {
    let deadline = Instant::now() + wait;
    loop {
        if let Some(peers) = crate::peers::peers()
            && let Some(link) = peers
                .links
                .all()
                .into_iter()
                .find(|link| link.person.lock().unwrap().admin)
            && link.state() == crate::peers::link::State::Linked
        {
            return Ok((peers, link));
        }
        ensure!(
            Instant::now() < deadline,
            "voice_unavailable: the admin's Muxscope cannot be reached"
        );
        thread::sleep(Duration::from_millis(200));
    }
}

fn cached_offer() -> &'static Mutex<Option<(Instant, Value)>> {
    static OFFER: OnceLock<Mutex<Option<(Instant, Value)>>> = OnceLock::new();
    OFFER.get_or_init(Mutex::default)
}

/// What the admin offers this person, when this person takes voice from it;
/// none otherwise, or while the admin cannot be reached. It never waits for
/// the link: the messaging plugin asks again every few seconds, so voice comes
/// when the link does and goes when the admin stops offering it.
pub fn admin_offer() -> Option<Value> {
    if !takes_voice(&muxscope_protocol::state_directory()) {
        return None;
    }
    if let Some((at, offer)) = cached_offer().lock().unwrap().as_ref()
        && at.elapsed() < OFFER_FRESH
    {
        return Some(offer.clone());
    }
    let (peers, link) = admin_link(Duration::ZERO).ok()?;
    let offer = link
        .call(&peers, "voice_offer", json!({}), OFFER_REPLY)
        .inspect_err(|error| eprintln!("The admin's voice: {error:#}"))
        .ok()?;
    *cached_offer().lock().unwrap() = Some((Instant::now(), offer.clone()));
    Some(offer)
}

/// A recording transcribed by the admin, on a link connection of its own
/// that a stop closes, which stops the admin's service too.
pub fn transcribe_via_admin(params: Value, stop: &AtomicBool) -> Result<Value> {
    let audio = params["audio"].as_str().context("audio is required")?;
    too_large(audio)?;
    let (peers, link) = admin_link(LINK_WAIT)?;
    let client = Arc::new(link.connect_fresh(&peers)?);
    let (sender, reply) = mpsc::channel();
    {
        let client = client.clone();
        thread::Builder::new()
            .name("admin transcription".into())
            .spawn(move || {
                let _ = sender.send(client.call_timeout("transcribe", params, TRANSCRIBE_REPLY));
            })?;
    }
    let result = loop {
        match reply.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => break result,
            Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Acquire) => {
                break Err(anyhow!("Transcription cancelled"));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                break Err(anyhow!("Transcription request ended without an answer"));
            }
        }
    };
    client.close();
    result
}

/// A narration call passed on to the admin as it is.
pub fn narrate_via_admin(method: &str, params: Value) -> Result<Value> {
    ensure!(
        takes_voice(&muxscope_protocol::state_directory()),
        "voice_unavailable: this Muxscope does not take voice from the admin"
    );
    let (peers, link) = admin_link(LINK_WAIT)?;
    link.call(&peers, method, params, PIECE_REPLY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    #[test]
    fn a_recording_is_measured_by_its_bytes() {
        for size in [
            0,
            1,
            2,
            3,
            4,
            5,
            1000,
            MAX_PERSON_AUDIO,
            MAX_PERSON_AUDIO + 1,
        ] {
            let encoded = STANDARD.encode(vec![0u8; size]);
            assert_eq!(decoded_len(&encoded), size, "{size}");
        }
        assert!(too_large(&STANDARD.encode(vec![0u8; MAX_PERSON_AUDIO])).is_ok());
        let over = too_large(&STANDARD.encode(vec![0u8; MAX_PERSON_AUDIO + 1])).unwrap_err();
        assert!(over.to_string().starts_with("voice_too_large"), "{over}");
    }

    #[test]
    fn counts_bound_each_person_and_everyone() {
        let counts = Counts::default();
        let first = counts.take("ana", 1, 2).unwrap();
        assert!(counts.take("ana", 1, 2).is_none(), "ana ran two");
        let bo = counts.take("bo", 1, 2).unwrap();
        assert!(counts.take("cy", 1, 2).is_none(), "more than all");
        drop(first);
        assert!(counts.take("ana", 1, 2).is_some());
        drop(bo);
        assert!(counts.0.lock().unwrap().is_empty());
    }

    #[test]
    fn only_a_rewrite_preset_crosses_to_people() {
        let crossed = preset(&json!({"provider": "claude", "model": "haiku", "effort": "low"}));
        assert_eq!(
            crossed,
            json!({"provider": "claude", "model": "haiku", "effort": "low"})
        );
        assert_eq!(
            preset(&json!({"command": ["/home/me/rewrite"]})),
            Value::Null,
            "a command is the admin's own"
        );
        assert_eq!(preset(&Value::Null), Value::Null);
    }

    #[test]
    fn a_persons_own_speech_wins_and_the_admins_fills_in() {
        let admin =
            json!({"transcription": true, "narration": true, "rewrite": {"provider": "omp"}});
        let own = json!({"transcription": "chatgpt", "narration": false, "rewrite": null});
        assert_eq!(
            merge(Some(own), Some(admin.clone())),
            json!({"transcription": "chatgpt", "narration": true, "rewrite": {"provider": "omp"}})
        );
        assert_eq!(
            merge(None, Some(admin)),
            json!({"transcription": "admin", "narration": true, "rewrite": {"provider": "omp"}})
        );
        assert_eq!(
            merge(None, None),
            json!({"transcription": null, "narration": false, "rewrite": null})
        );
        let gone = anyhow!("service_unknown: no service speech");
        assert!(unconfigured(&gone));
        assert!(!unconfigured(&anyhow!(
            "service_timeout: speech did not answer"
        )));
    }
}
