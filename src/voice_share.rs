//! Voice for people through the admin: a person's worker transcribes and
//! narrates with the admin's `[transcription]` and narration voice, over the
//! instance link, so the admin's credentials never leave the admin. On the
//! admin's side, the peer methods serve only people who take voice from it,
//! within limits per person; on a person's side, the worker forwards its
//! plugins' calls when it has no service of its own. Neither side keeps or
//! logs audio or text, and nothing is retried.

use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use muxscope_transcription::{Audio as Recording, MAX_AUDIO_SECONDS, TOTAL_TIME, Transcriber};
use muxscope_voice::{CHUNK_CHARS, ElevenLabs, ElevenLabsReading, Reading};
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
const TRANSCRIBE_REPLY: Duration = TOTAL_TIME.saturating_add(Duration::from_secs(30));
const PIECE_REPLY: Duration = Duration::from_secs(320);
const OFFER_REPLY: Duration = Duration::from_secs(5);
/// How long a transcription or reading waits for the link to the admin.
const LINK_WAIT: Duration = Duration::from_secs(10);
/// An answer from the admin is asked again after this; a failed one at once.
const OFFER_FRESH: Duration = Duration::from_secs(5);

/// The admin's narration, from its `[plugins.messaging.narration]`: the voice
/// and, when the rewrite is a provider preset, the preset a person's own
/// Claude, Codex, or omp runs.
struct Narration {
    voice: ElevenLabs,
    rewrite: Option<Value>,
}

fn transcriber() -> &'static Mutex<Option<Arc<dyn Transcriber>>> {
    static TRANSCRIBER: OnceLock<Mutex<Option<Arc<dyn Transcriber>>>> = OnceLock::new();
    TRANSCRIBER.get_or_init(Mutex::default)
}

fn narration() -> &'static Mutex<Option<Narration>> {
    static NARRATION: OnceLock<Mutex<Option<Narration>>> = OnceLock::new();
    NARRATION.get_or_init(Mutex::default)
}

/// The admin's `[transcription]`, offered to people too.
pub fn offer_transcription(service: Arc<dyn Transcriber>) {
    *transcriber().lock().unwrap() = Some(service);
}

/// `[plugins.messaging.narration]` as far as the worker needs it; the rest of
/// the table is the messaging plugin's.
#[derive(Deserialize)]
struct NarrationTable {
    provider: String,
    token: muxscope_credentials::TokenSource,
    voice: String,
    #[serde(default = "muxscope_voice::default_model")]
    model: String,
    #[serde(default = "muxscope_voice::default_timeout")]
    timeout_seconds: u64,
    rewrite: Option<RewriteTable>,
    /// Tests only: a stand-in voice service on loopback.
    endpoint: Option<String>,
}

#[derive(Deserialize)]
struct RewriteTable {
    provider: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    #[serde(default)]
    command: Vec<String>,
    timeout_seconds: Option<u64>,
}

#[derive(Deserialize, Default)]
struct MessagingTable {
    narration: Option<NarrationTable>,
}

/// The admin's narration voice from its messaging plugin's table, offered to
/// people; a table that does not parse offers none.
pub fn offer_narration(messaging: Option<&crate::plugins::Plugin>) {
    let table = messaging
        .filter(|plugin| plugin.enabled)
        .and_then(|plugin| plugin.settings::<MessagingTable>().ok())
        .and_then(|table| table.narration);
    let Some(table) = table.filter(|table| table.provider == "elevenlabs") else {
        return;
    };
    let settings = muxscope_voice::ElevenLabsSettings {
        token: table.token,
        voice: table.voice,
        model: table.model,
        timeout_seconds: table.timeout_seconds,
    };
    let endpoint = match settings
        .validate()
        .and_then(|()| muxscope_voice::endpoint(table.endpoint.as_deref()))
    {
        Ok(endpoint) => endpoint,
        Err(error) => {
            eprintln!("Narration for people unavailable: {error:#}");
            return;
        }
    };
    // Only a preset crosses: a command is the admin's own program.
    let rewrite = table
        .rewrite
        .filter(|rewrite| rewrite.command.is_empty() && rewrite.provider.is_some())
        .map(|rewrite| {
            let mut preset = json!({"provider": rewrite.provider, "model": rewrite.model});
            if let Some(effort) = rewrite.effort {
                preset["effort"] = json!(effort);
            }
            if let Some(timeout) = rewrite.timeout_seconds {
                preset["timeout_seconds"] = json!(timeout);
            }
            preset
        });
    *narration().lock().unwrap() = Some(Narration {
        voice: ElevenLabs::new(&settings, &endpoint),
        rewrite,
    });
}

/// What the admin offers people: `{transcription, narration, rewrite}`.
fn offered() -> Value {
    let narration = narration().lock().unwrap();
    json!({
        "transcription": transcriber().lock().unwrap().is_some(),
        "narration": narration.is_some(),
        "rewrite": narration.as_ref().and_then(|narration| narration.rewrite.clone()),
    })
}

/// Whether the admin serves `person` voice: someone in its registry who takes
/// it, under the uid the link came from. Under the test seam, the seam's
/// directory stands in for the registry.
fn serves(person: &crate::peers::identity::Person) -> Result<()> {
    ensure!(
        !person.admin,
        "voice_unavailable: the admin uses their own voice services"
    );
    if std::env::var_os(crate::peers::identity::TEST_ENV).is_some() {
        return Ok(());
    }
    let registry = crate::instances::registry::Store::peek(&muxscope_protocol::state_directory())?;
    let taken = registry.instances.iter().any(|instance| {
        instance.name == person.name
            && instance.uid == Some(person.uid)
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

/// One person's open reading on the admin: the voice's reading, holding the
/// key only while it lasts.
struct Open {
    person: String,
    reading: Arc<Mutex<ElevenLabsReading>>,
    used: Instant,
    chars: usize,
}

fn readings() -> &'static Mutex<HashMap<u64, Open>> {
    static READINGS: OnceLock<Mutex<HashMap<u64, Open>>> = OnceLock::new();
    READINGS.get_or_init(Mutex::default)
}

static NEXT_READING: AtomicU64 = AtomicU64::new(1);

fn expire(open: &mut HashMap<u64, Open>) {
    open.retain(|_, reading| reading.used.elapsed() < READING_IDLE);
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
        "voice_offer" => serves(person).map(|()| offered()),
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
    let service = transcriber()
        .lock()
        .unwrap()
        .clone()
        .context("voice_unavailable: the admin has no transcription service")?;
    let request: TranscribeRequest = serde_json::from_value(params)?;
    ensure!(
        (1..=MAX_AUDIO_SECONDS).contains(&request.max_seconds),
        "max_seconds is 1 to {MAX_AUDIO_SECONDS}"
    );
    too_large(&request.audio)?;
    let _slot = TRANSCRIPTIONS
        .take(&person.name, PERSON_TRANSCRIPTIONS, PEOPLE_TRANSCRIPTIONS)
        .context(
            "voice_busy: the admin is already transcribing for you; try again when it is done",
        )?;
    let bytes = STANDARD
        .decode(request.audio)
        .map_err(|_| anyhow!("audio must be base64"))?;
    let transcript =
        service.transcribe_up_to(Recording::from_bytes(bytes)?, request.max_seconds, stop)?;
    Ok(json!({"text": transcript.text, "seconds": transcript.seconds, "cut": transcript.cut}))
}

fn narrate_start(person: &crate::peers::identity::Person, stop: &AtomicBool) -> Result<Value> {
    let voice = narration()
        .lock()
        .unwrap()
        .as_ref()
        .map(|narration| narration.voice.clone())
        .context("voice_unavailable: the admin has no narration voice")?;
    {
        let mut open = readings().lock().unwrap();
        expire(&mut open);
        let theirs = open.values().filter(|r| r.person == person.name).count();
        ensure!(
            theirs < PERSON_READINGS,
            "voice_busy: you already have {PERSON_READINGS} readings open"
        );
    }
    // The key is loaded outside the lock: it may take a while.
    let reading = voice.begin(stop)?;
    let id = NEXT_READING.fetch_add(1, Ordering::Relaxed);
    let mut open = readings().lock().unwrap();
    expire(&mut open);
    let theirs = open.values().filter(|r| r.person == person.name).count();
    ensure!(
        theirs < PERSON_READINGS,
        "voice_busy: you already have {PERSON_READINGS} readings open"
    );
    open.insert(
        id,
        Open {
            person: person.name.clone(),
            reading: Arc::new(Mutex::new(reading)),
            used: Instant::now(),
            chars: 0,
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
        (1..=CHUNK_CHARS).contains(&chars),
        "A piece is 1 to {CHUNK_CHARS} characters"
    );
    let reading = {
        let mut open = readings().lock().unwrap();
        expire(&mut open);
        let entry = open
            .get_mut(&id)
            .filter(|entry| entry.person == person.name)
            .context("voice_unknown_reading: that reading ended or is not yours")?;
        ensure!(
            entry.chars + chars <= READING_CHARS,
            "This reply is too long to read aloud"
        );
        entry.chars += chars;
        entry.used = Instant::now();
        entry.reading.clone()
    };
    // One piece at a time per reading: each carries on from the one before.
    let audio = reading
        .try_lock()
        .map_err(|_| anyhow!("voice_busy: that reading is reading a piece already"))?
        .read(text, stop)?;
    if let Some(entry) = readings().lock().unwrap().get_mut(&id) {
        entry.used = Instant::now();
    }
    Ok(json!({"mime": audio.mime, "seconds": audio.seconds, "audio": STANDARD.encode(audio.bytes)}))
}

fn narrate_end(person: &crate::peers::identity::Person, params: &Value) -> Value {
    if let Some(id) = params["reading"].as_u64() {
        let mut open = readings().lock().unwrap();
        if open
            .get(&id)
            .is_some_and(|entry| entry.person == person.name)
        {
            open.remove(&id);
        }
    }
    json!({})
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
        let parse = |text: &str| {
            let plugin: crate::plugins::Plugin = toml::from_str(text).unwrap();
            offer_narration(Some(&plugin));
            offered()
        };
        let base = "[narration]\nprovider = 'elevenlabs'\ntoken = { env = 'KEY' }\nvoice = 'abc'\n";
        let offer = parse(&format!(
            "{base}[narration.rewrite]\nprovider = 'claude'\nmodel = 'haiku'\n"
        ));
        assert_eq!(offer["narration"], true);
        assert_eq!(offer["rewrite"]["provider"], "claude");
        assert_eq!(offer["rewrite"]["model"], "haiku");
        let offer = parse(&format!(
            "{base}[narration.rewrite]\ncommand = ['/home/me/rewrite']\n"
        ));
        assert_eq!(
            offer["rewrite"],
            Value::Null,
            "a command is the admin's own"
        );
    }
}
