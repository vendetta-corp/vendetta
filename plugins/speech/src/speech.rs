//! The speech service's methods: what it offers, transcription, and readings
//! aloud opened, read piece by piece, and closed by the caller that opened
//! them. Neither audio nor text is kept or logged; only a transcription upload's
//! transient failures are retried (vendetta-transcription's http.rs).

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::{Caller, MethodDeclaration, PeopleDeclaration, ServiceDeclaration};
use vendetta_transcription::{
    Audio, MAX_AUDIO_BYTES, MAX_AUDIO_SECONDS, NotHeard, TOTAL_TIME, Transcriber,
};
use vendetta_voice::{CHUNK_CHARS, Reading, Voice};

/// Readings one caller holds open, and how long one may sit unused.
const CALLER_READINGS: usize = 4;
const READING_IDLE: Duration = Duration::from_secs(120);
/// What a person reads through the admin's copy: two readings at once, each
/// at most this much text.
const PERSON_READINGS: usize = 2;
const PERSON_READING_CHARS: usize = 40_000;
/// The most audio a person sends in one recording: its base64 fits a link frame.
const PERSON_AUDIO: usize = 16 * 1024 * 1024;
/// A recording's call: its whole transcription's time, with room for its upload.
const TRANSCRIBE_DEADLINE: Duration = TOTAL_TIME.saturating_add(Duration::from_secs(30));
/// A piece's call: the voice's longest request, with room.
const PIECE_DEADLINE: Duration = Duration::from_secs(310);
/// The longest audio a piece answers, as base64 in JSON.
const PIECE_RESULT: usize = (vendetta_voice::MAX_AUDIO_BYTES as usize).div_ceil(3) * 4 + 4096;
/// The largest recording, as base64 in JSON.
const TRANSCRIBE_ARGS: usize = MAX_AUDIO_BYTES.div_ceil(3) * 4 + 4096;

/// One caller's open reading.
struct Open {
    caller: String,
    reading: Arc<Mutex<Box<dyn Reading + Send>>>,
    used: Instant,
    /// The text read so far, for a person's bound.
    chars: usize,
}

/// What the service holds: the configured transcription and narration, and
/// the readings open.
pub struct Speech {
    transcriber: Option<(Arc<dyn Transcriber>, &'static str)>,
    narration: Option<Box<dyn Voice>>,
    readings: Mutex<HashMap<String, Open>>,
    next: AtomicU64,
}

/// Who opened a reading, as the worker named the caller.
fn caller_key(caller: &Caller) -> String {
    serde_json::to_string(caller).unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transcribe {
    /// Base64 Ogg/Opus, WebM/Opus, WAV, MP3, or M4A, up to 32 MiB.
    audio: String,
    /// How much of it to transcribe; longer audio is cut there.
    #[serde(default = "most_seconds")]
    max_seconds: u32,
}

fn most_seconds() -> u32 {
    MAX_AUDIO_SECONDS
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Piece {
    reading: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct End {
    reading: String,
}

impl Speech {
    pub fn new(
        transcriber: Option<(Arc<dyn Transcriber>, &'static str)>,
        narration: Option<Box<dyn Voice>>,
    ) -> Self {
        Self {
            transcriber,
            narration,
            readings: Mutex::default(),
            next: AtomicU64::new(1),
        }
    }

    /// The service as `set_services` declares it: for supervised plugins,
    /// and the worker, which always may call, only what is configured. People
    /// the admin gives its services use the admin's copy within their own bounds.
    pub fn declaration(&self) -> ServiceDeclaration {
        let method = |name: &str, deadline: Duration, each: usize, all: usize| MethodDeclaration {
            name: name.into(),
            callers: vec![vendetta_protocol::CallerKind::Plugin],
            deadline_ms: Some(deadline.as_millis() as u64),
            max_args: None,
            max_result: None,
            max_calls: Some(8),
            people: Some(PeopleDeclaration {
                each,
                all,
                max_args: None,
                fill: false,
            }),
            limits: Default::default(),
            remote: Vec::new(),
            fill: false,
            session_key: None,
            session_end: false,
        };
        let configured = self.transcriber.is_some() || self.narration.is_some();
        let mut methods = vec![MethodDeclaration {
            max_calls: None,
            fill: true,
            // What it offers is filled in from the admin's for what a person's own lacks.
            people: configured.then_some(PeopleDeclaration {
                each: 2,
                all: 4,
                max_args: None,
                fill: true,
            }),
            ..method("offer", Duration::from_secs(5), 2, 4)
        }];
        if self.transcriber.is_some() {
            methods.push(MethodDeclaration {
                max_args: Some(TRANSCRIBE_ARGS),
                people: Some(PeopleDeclaration {
                    each: 1,
                    all: 4,
                    max_args: Some(PERSON_AUDIO.div_ceil(3) * 4 + 1024),
                    fill: false,
                }),
                limits: [("max_seconds".to_owned(), u64::from(MAX_AUDIO_SECONDS))].into(),
                ..method("transcribe", TRANSCRIBE_DEADLINE, 1, 4)
            });
        }
        if self.narration.is_some() {
            methods.extend([
                MethodDeclaration {
                    session_key: Some("reading".into()),
                    ..method("narrate_start", PIECE_DEADLINE, PERSON_READINGS, 8)
                },
                MethodDeclaration {
                    max_result: Some(PIECE_RESULT),
                    limits: [("max_chars".to_owned(), CHUNK_CHARS as u64)].into(),
                    session_key: Some("reading".into()),
                    ..method("narrate_piece", PIECE_DEADLINE, PERSON_READINGS, 8)
                },
                MethodDeclaration {
                    max_calls: None,
                    session_key: Some("reading".into()),
                    session_end: true,
                    ..method("narrate_end", Duration::from_secs(5), PERSON_READINGS, 4)
                },
            ]);
        }
        ServiceDeclaration {
            name: vendetta_protocol::services::SPEECH.into(),
            methods,
            events: Vec::new(),
        }
    }

    /// One call, as the worker carried it. `stop` fires when the caller went
    /// or its deadline passed.
    pub fn handle(
        &self,
        method: &str,
        args: Value,
        caller: &Caller,
        stop: &AtomicBool,
    ) -> Result<Value> {
        match method {
            "offer" => Ok(self.offer()),
            "transcribe" => self.transcribe(serde_json::from_value(args)?, stop),
            "narrate_start" => self.narrate_start(caller, stop),
            "narrate_piece" => self.narrate_piece(caller, serde_json::from_value(args)?, stop),
            "narrate_end" => {
                let end: End = serde_json::from_value(args)?;
                let key = caller_key(caller);
                let mut readings = self.readings.lock().unwrap();
                if readings
                    .get(&end.reading)
                    .is_some_and(|open| open.caller == key)
                {
                    readings.remove(&end.reading);
                }
                Ok(json!({}))
            }
            _ => bail!("service_unknown: speech has no method {method}"),
        }
    }

    /// `{transcription, narration, max_seconds, piece_chars}`: the
    /// transcription provider's name or null, whether a voice reads aloud,
    /// and the declared limits callers need, `transcribe`'s `max_seconds`
    /// and `narrate_piece`'s `max_chars`, each null without its method.
    /// They are offered too because a person's worker sees only the offer.
    fn offer(&self) -> Value {
        let declared = self.declaration();
        let limit = |method: &str, name: &str| {
            declared
                .methods
                .iter()
                .find(|declared| declared.name == method)
                .and_then(|declared| declared.limits.get(name).copied())
        };
        json!({
            "transcription": self.transcriber.as_ref().map(|(_, provider)| *provider),
            "narration": self.narration.is_some(),
            "max_seconds": limit("transcribe", "max_seconds"),
            "piece_chars": limit("narrate_piece", "max_chars"),
        })
    }

    /// Readings a caller may hold open: fewer for a person.
    fn most_readings(caller: &Caller) -> usize {
        if caller.on_behalf.is_some() {
            PERSON_READINGS
        } else {
            CALLER_READINGS
        }
    }

    fn transcribe(&self, request: Transcribe, stop: &AtomicBool) -> Result<Value> {
        let (transcriber, _) = self.transcriber.as_ref().context(
            "speech_unconfigured: set [plugins.speech.transcription] for speech to text",
        )?;
        ensure!(
            (1..=MAX_AUDIO_SECONDS).contains(&request.max_seconds),
            "max_seconds is 1 to {MAX_AUDIO_SECONDS}"
        );
        let bytes = STANDARD
            .decode(request.audio)
            .map_err(|_| anyhow!("audio must be base64"))?;
        let transcript = Audio::from_bytes(bytes)
            .map_err(|error| anyhow!("{}{error:#}", NotHeard::CODE))
            .and_then(|audio| transcriber.transcribe_up_to(audio, request.max_seconds, stop))
            .map_err(|error| match NotHeard::of(&error) {
                Some(why) => anyhow!("{}{why}", NotHeard::CODE),
                None => error,
            })?;
        Ok(json!({"text": transcript.text, "seconds": transcript.seconds, "cut": transcript.cut}))
    }

    fn expire(readings: &mut HashMap<String, Open>) {
        readings.retain(|_, open| open.used.elapsed() < READING_IDLE);
    }

    fn room(&self, key: &str, most: usize) -> Result<()> {
        let mut readings = self.readings.lock().unwrap();
        Self::expire(&mut readings);
        let theirs = readings.values().filter(|open| open.caller == key).count();
        ensure!(
            theirs < most,
            "speech_busy: {most} readings are open already"
        );
        Ok(())
    }

    fn narrate_start(&self, caller: &Caller, stop: &AtomicBool) -> Result<Value> {
        let narration = self
            .narration
            .as_ref()
            .context("speech_unconfigured: set [plugins.speech.narration] to read aloud")?;
        let key = caller_key(caller);
        let most = Self::most_readings(caller);
        self.room(&key, most)?;
        // The key is loaded outside the lock: it may take a while.
        let reading = narration.begin(stop)?;
        self.room(&key, most)?;
        let id = format!("r{}", self.next.fetch_add(1, Ordering::Relaxed));
        self.readings.lock().unwrap().insert(
            id.clone(),
            Open {
                caller: key,
                reading: Arc::new(Mutex::new(reading)),
                used: Instant::now(),
                chars: 0,
            },
        );
        Ok(json!({"reading": id}))
    }

    fn narrate_piece(&self, caller: &Caller, piece: Piece, stop: &AtomicBool) -> Result<Value> {
        let chars = piece.text.chars().count();
        ensure!(
            (1..=CHUNK_CHARS).contains(&chars),
            "A piece is 1 to {CHUNK_CHARS} characters"
        );
        let key = caller_key(caller);
        let reading = {
            let mut readings = self.readings.lock().unwrap();
            Self::expire(&mut readings);
            let open = readings
                .get_mut(&piece.reading)
                .filter(|open| open.caller == key)
                .context("speech_unknown_reading: that reading ended or is not yours")?;
            ensure!(
                caller.on_behalf.is_none() || open.chars + chars <= PERSON_READING_CHARS,
                "speech_too_long: a reading for a person is at most {PERSON_READING_CHARS} characters"
            );
            open.chars += chars;
            open.used = Instant::now();
            open.reading.clone()
        };
        // One piece at a time per reading: each carries on from the one before.
        let audio = reading
            .try_lock()
            .map_err(|_| anyhow!("speech_busy: that reading is reading a piece already"))?
            .read(&piece.text, stop)?;
        if let Some(open) = self.readings.lock().unwrap().get_mut(&piece.reading) {
            open.used = Instant::now();
        }
        Ok(
            json!({"mime": audio.mime, "seconds": audio.seconds, "audio": STANDARD.encode(audio.bytes)}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::CallerKind;
    use vendetta_voice::Audio as Spoken;

    struct Echo;

    impl Transcriber for Echo {
        fn transcribe(&self, audio: Audio, _stop: &AtomicBool) -> Result<String> {
            Ok(format!("{} bytes", audio.into_bytes().len()))
        }
    }

    struct Pieces;

    struct Counting(usize);

    impl Voice for Pieces {
        fn begin(&self, _stop: &AtomicBool) -> Result<Box<dyn Reading + Send>> {
            Ok(Box::new(Counting(0)))
        }
    }

    impl Reading for Counting {
        fn read(&mut self, piece: &str, _stop: &AtomicBool) -> Result<Spoken> {
            self.0 += 1;
            Ok(Spoken {
                mime: "audio/mpeg",
                bytes: format!("{}:{piece}", self.0).into_bytes(),
                seconds: 1.0,
            })
        }
    }

    fn caller(plugin: &str, on_behalf: Option<&str>) -> Caller {
        Caller {
            kind: if on_behalf.is_some() {
                CallerKind::Worker
            } else {
                CallerKind::Plugin
            },
            plugin: on_behalf.is_none().then(|| plugin.into()),
            on_behalf: on_behalf.map(str::to_owned),
        }
    }

    fn wav() -> Vec<u8> {
        let samples = 1600u32;
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + samples * 2).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(16_000u32.to_le_bytes());
        wav.extend(32_000u32.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend((samples * 2).to_le_bytes());
        wav.extend(vec![0u8; samples as usize * 2]);
        wav
    }

    #[test]
    fn an_unconfigured_service_says_so_and_offers_nothing() {
        let speech = Speech::new(None, None);
        let stop = AtomicBool::new(false);
        let me = caller("messaging", None);
        assert_eq!(
            speech.handle("offer", json!({}), &me, &stop).unwrap(),
            json!({"transcription": null, "narration": false, "max_seconds": null, "piece_chars": null})
        );
        for (method, args) in [
            ("transcribe", json!({"audio": STANDARD.encode(wav())})),
            ("narrate_start", json!({})),
        ] {
            let error = speech.handle(method, args, &me, &stop).unwrap_err();
            assert!(
                error.to_string().starts_with("speech_unconfigured"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_recording_is_transcribed_and_checked_first() {
        let speech = Speech::new(Some((Arc::new(Echo), "command")), None);
        let stop = AtomicBool::new(false);
        let me = caller("dictation", None);
        let offer = speech.handle("offer", json!({}), &me, &stop).unwrap();
        assert_eq!(offer["transcription"], "command");
        assert_eq!(offer["max_seconds"], MAX_AUDIO_SECONDS);
        assert_eq!(offer["piece_chars"], Value::Null);
        let audio = wav();
        let heard = speech
            .handle(
                "transcribe",
                json!({"audio": STANDARD.encode(&audio)}),
                &me,
                &stop,
            )
            .unwrap();
        assert_eq!(heard["text"], format!("{} bytes", audio.len()));
        for bad in [
            json!({"audio": "not base64!"}),
            json!({"audio": STANDARD.encode(b"not audio")}),
            json!({"audio": STANDARD.encode(&audio), "max_seconds": 0}),
            json!({"audio": STANDARD.encode(&audio), "extra": 1}),
        ] {
            assert!(
                speech
                    .handle("transcribe", bad.clone(), &me, &stop)
                    .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_cancelled_transcription_ends_its_service_promptly() {
        let settings: vendetta_transcription::Settings =
            toml::from_str("provider = 'command'\ncommand = ['sh', '-c', 'exec sleep 600']")
                .unwrap();
        let transcriber: Arc<dyn Transcriber> =
            Arc::from(vendetta_transcription::create(&settings).unwrap());
        let speech = Speech::new(Some((transcriber, "command")), None);
        let stop = AtomicBool::new(false);
        let begun = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // sleep-ok: lets the transcription's command start before the stop
                std::thread::sleep(Duration::from_millis(300));
                stop.store(true, Ordering::Release);
            });
            let heard = speech.handle(
                "transcribe",
                json!({"audio": STANDARD.encode(wav())}),
                &caller("messaging", None),
                &stop,
            );
            assert!(heard.is_err());
        });
        // The command runs 600 s: 10 s tells a stop apart on any host.
        assert!(begun.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn readings_are_their_callers_and_bounded() {
        let speech = Speech::new(None, Some(Box::new(Pieces)));
        let stop = AtomicBool::new(false);
        let (mine, ana) = (caller("messaging", None), caller("", Some("ana")));
        let offer = speech.handle("offer", json!({}), &mine, &stop).unwrap();
        assert_eq!(offer["narration"], true);
        assert_eq!(offer["piece_chars"], CHUNK_CHARS);
        assert_eq!(offer["max_seconds"], Value::Null);
        let id = speech
            .handle("narrate_start", json!({}), &mine, &stop)
            .unwrap()["reading"]
            .clone();
        let piece = |who: &Caller, text: &str| {
            speech.handle(
                "narrate_piece",
                json!({"reading": id, "text": text}),
                who,
                &stop,
            )
        };
        let first = piece(&mine, "Hello.").unwrap();
        assert_eq!(
            STANDARD.decode(first["audio"].as_str().unwrap()).unwrap(),
            b"1:Hello."
        );
        assert_eq!(
            STANDARD
                .decode(piece(&mine, "Again.").unwrap()["audio"].as_str().unwrap())
                .unwrap(),
            b"2:Again."
        );
        let theirs = piece(&ana, "Mine now.").unwrap_err();
        assert!(
            theirs.to_string().starts_with("speech_unknown_reading"),
            "{theirs}"
        );
        assert!(piece(&mine, "").is_err());
        assert!(piece(&mine, &"a".repeat(CHUNK_CHARS + 1)).is_err());
        // Another's end leaves it open; the caller's own closes it.
        speech
            .handle("narrate_end", json!({"reading": id}), &ana, &stop)
            .unwrap();
        assert!(piece(&mine, "Still.").is_ok());
        speech
            .handle("narrate_end", json!({"reading": id}), &mine, &stop)
            .unwrap();
        assert!(piece(&mine, "Gone.").is_err());
        for _ in 0..PERSON_READINGS {
            speech
                .handle("narrate_start", json!({}), &ana, &stop)
                .unwrap();
        }
        let full = speech
            .handle("narrate_start", json!({}), &ana, &stop)
            .unwrap_err();
        assert!(full.to_string().starts_with("speech_busy"), "{full}");
        assert!(
            speech
                .handle("narrate_start", json!({}), &mine, &stop)
                .is_ok()
        );
    }

    #[test]
    fn a_person_reads_within_their_bounds() {
        let speech = Speech::new(None, Some(Box::new(Pieces)));
        let stop = AtomicBool::new(false);
        let ana = caller("", Some("ana"));
        let id = speech
            .handle("narrate_start", json!({}), &ana, &stop)
            .unwrap()["reading"]
            .clone();
        let piece = |text: String| {
            speech.handle(
                "narrate_piece",
                json!({"reading": id, "text": text}),
                &ana,
                &stop,
            )
        };
        for _ in 0..PERSON_READING_CHARS / CHUNK_CHARS {
            piece("a".repeat(CHUNK_CHARS)).unwrap();
        }
        let over = piece("a".repeat(CHUNK_CHARS)).unwrap_err();
        assert!(over.to_string().starts_with("speech_too_long"), "{over}");
    }

    #[test]
    fn it_declares_only_what_is_configured() {
        let names = |speech: &Speech| -> Vec<String> {
            speech
                .declaration()
                .methods
                .into_iter()
                .map(|method| method.name)
                .collect()
        };
        let none = Speech::new(None, None);
        assert_eq!(names(&none), ["offer"]);
        assert_eq!(
            none.declaration().methods[0].people,
            None,
            "nothing to share"
        );
        let heard = Speech::new(Some((Arc::new(Echo), "command")), None);
        assert_eq!(names(&heard), ["offer", "transcribe"]);
        assert!(heard.declaration().methods[0].people.unwrap().fill);
        let read = Speech::new(None, Some(Box::new(Pieces)));
        assert_eq!(
            names(&read),
            ["offer", "narrate_start", "narrate_piece", "narrate_end"]
        );
    }

    #[test]
    fn the_declaration_is_one_the_worker_takes() {
        let speech = Speech::new(Some((Arc::new(Echo), "command")), Some(Box::new(Pieces)));
        let declared = serde_json::to_value(speech.declaration()).unwrap();
        let back: ServiceDeclaration = serde_json::from_value(declared).unwrap();
        for method in &back.methods {
            assert!(
                method.deadline_ms.unwrap()
                    <= vendetta_protocol::services::MAX_DEADLINE.as_millis() as u64
            );
            if let Some(people) = method.people {
                assert!(
                    people.max_args.is_none_or(|args| args
                        <= vendetta_protocol::services::MAX_PEOPLE_ARGS
                        && args
                            <= method
                                .max_args
                                .unwrap_or(vendetta_protocol::services::DEFAULT_ARGS)),
                    "{}",
                    method.name
                );
                assert!(
                    people.each <= people.all
                        && people.all
                            <= method
                                .max_calls
                                .unwrap_or(vendetta_protocol::services::DEFAULT_CALLS)
                );
            }
            for bound in [method.max_args, method.max_result].into_iter().flatten() {
                assert!(
                    bound <= vendetta_protocol::services::MAX_PAYLOAD,
                    "{}",
                    method.name
                );
            }
        }
    }
}
