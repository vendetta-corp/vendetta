//! The speech service's methods: what it offers, transcription, and readings
//! aloud opened, read piece by piece, and closed by the caller that opened
//! them. Neither audio nor text is kept or logged, and nothing is retried.

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use muxscope_protocol::{Caller, MethodDeclaration, PeopleDeclaration, ServiceDeclaration};
use muxscope_transcription::{Audio, MAX_AUDIO_BYTES, MAX_AUDIO_SECONDS, TOTAL_TIME, Transcriber};
use muxscope_voice::{CHUNK_CHARS, Reading, Voice};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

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
const PIECE_RESULT: usize = (muxscope_voice::MAX_AUDIO_BYTES as usize).div_ceil(3) * 4 + 4096;
/// The largest recording, as base64 in JSON.
const TRANSCRIBE_ARGS: usize = MAX_AUDIO_BYTES.div_ceil(3) * 4 + 4096;

/// `[plugins.speech.narration.rewrite]`: which model rewrites replies for
/// listening. The messaging plugin runs it; this plugin only hands it over.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rewrite {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
}

impl Rewrite {
    pub fn validate(&self) -> Result<()> {
        match (&self.provider, self.command.is_empty()) {
            (Some(provider), true) => ensure!(
                matches!(provider.as_str(), "claude" | "codex" | "omp"),
                "narration.rewrite.provider is claude, codex, or omp"
            ),
            (None, false) => ensure!(
                !self.command[0].is_empty() && self.command.iter().all(|arg| !arg.contains('\0')),
                "narration.rewrite.command must be a nonempty argv without NUL bytes"
            ),
            _ => bail!("narration.rewrite sets either a provider or a command"),
        }
        ensure!(
            self.timeout_seconds
                .is_none_or(|seconds| (5..=120).contains(&seconds)),
            "narration.rewrite.timeout_seconds is 5 to 120"
        );
        ensure!(
            self.effort
                .as_deref()
                .is_none_or(|effort| matches!(effort, "minimal" | "low" | "medium" | "high")),
            "narration.rewrite.effort is minimal, low, medium, or high"
        );
        Ok(())
    }
}

/// The voice that reads aloud, and the rewrite it hands over.
pub struct Narration {
    pub voice: Box<dyn Voice>,
    pub rewrite: Option<Rewrite>,
}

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
    narration: Option<Narration>,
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
        narration: Option<Narration>,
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
            callers: vec![muxscope_protocol::CallerKind::Plugin],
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
        };
        let configured = self.transcriber.is_some() || self.narration.is_some();
        let mut methods = vec![MethodDeclaration {
            max_calls: None,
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
                ..method("transcribe", TRANSCRIBE_DEADLINE, 1, 4)
            });
        }
        if self.narration.is_some() {
            methods.extend([
                method("narrate_start", PIECE_DEADLINE, PERSON_READINGS, 8),
                MethodDeclaration {
                    max_result: Some(PIECE_RESULT),
                    ..method("narrate_piece", PIECE_DEADLINE, PERSON_READINGS, 8)
                },
                MethodDeclaration {
                    max_calls: None,
                    ..method("narrate_end", Duration::from_secs(5), PERSON_READINGS, 4)
                },
            ]);
        }
        ServiceDeclaration {
            name: muxscope_protocol::services::SPEECH.into(),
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
            "offer" => Ok(self.offer(caller)),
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

    /// `{transcription, narration, rewrite}`: the transcription provider's
    /// name or null, whether a voice reads aloud, and its listening rewrite.
    /// A person gets only a rewrite preset: a command is the admin's own program.
    fn offer(&self, caller: &Caller) -> Value {
        let narration = self.narration.as_ref();
        let rewrite = narration
            .and_then(|narration| narration.rewrite.as_ref())
            .filter(|rewrite| caller.on_behalf.is_none() || rewrite.command.is_empty());
        json!({
            "transcription": self.transcriber.as_ref().map(|(_, provider)| *provider),
            "narration": narration.is_some(),
            "rewrite": rewrite,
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
        let transcript =
            transcriber.transcribe_up_to(Audio::from_bytes(bytes)?, request.max_seconds, stop)?;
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
        let reading = narration.voice.begin(stop)?;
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
    use muxscope_protocol::CallerKind;
    use muxscope_voice::Audio as Spoken;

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
            json!({"transcription": null, "narration": false, "rewrite": null})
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
        assert_eq!(
            speech.handle("offer", json!({}), &me, &stop).unwrap()["transcription"],
            "command"
        );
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
        let settings: muxscope_transcription::Settings =
            toml::from_str("provider = 'command'\ncommand = ['sh', '-c', 'exec sleep 600']")
                .unwrap();
        let transcriber: Arc<dyn Transcriber> =
            Arc::from(muxscope_transcription::create(&settings).unwrap());
        let speech = Speech::new(Some((transcriber, "command")), None);
        let stop = AtomicBool::new(false);
        let begun = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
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
        // The command runs 600 s: 10 s tells a stop apart on any machine.
        assert!(begun.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn readings_are_their_callers_and_bounded() {
        let rewrite = Rewrite {
            provider: Some("claude".into()),
            model: Some("haiku".into()),
            effort: None,
            command: Vec::new(),
            timeout_seconds: None,
        };
        let speech = Speech::new(
            None,
            Some(Narration {
                voice: Box::new(Pieces),
                rewrite: Some(rewrite),
            }),
        );
        let stop = AtomicBool::new(false);
        let (mine, ana) = (caller("messaging", None), caller("", Some("ana")));
        let offer = speech.handle("offer", json!({}), &mine, &stop).unwrap();
        assert_eq!(offer["narration"], true);
        assert_eq!(
            offer["rewrite"],
            json!({"provider": "claude", "model": "haiku"})
        );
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
    fn a_person_reads_within_their_bounds_and_gets_no_rewrite_command() {
        let speech = Speech::new(
            None,
            Some(Narration {
                voice: Box::new(Pieces),
                rewrite: Some(Rewrite {
                    provider: None,
                    model: None,
                    effort: None,
                    command: vec!["/home/admin/rewrite".into()],
                    timeout_seconds: None,
                }),
            }),
        );
        let stop = AtomicBool::new(false);
        let (mine, ana) = (caller("messaging", None), caller("", Some("ana")));
        let offer = |who: &Caller| speech.handle("offer", json!({}), who, &stop).unwrap();
        assert_eq!(offer(&mine)["rewrite"]["command"][0], "/home/admin/rewrite");
        assert_eq!(offer(&ana)["rewrite"], Value::Null);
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
        let read = Speech::new(
            None,
            Some(Narration {
                voice: Box::new(Pieces),
                rewrite: None,
            }),
        );
        assert_eq!(
            names(&read),
            ["offer", "narrate_start", "narrate_piece", "narrate_end"]
        );
    }

    #[test]
    fn the_declaration_is_one_the_worker_takes() {
        let speech = Speech::new(
            Some((Arc::new(Echo), "command")),
            Some(Narration {
                voice: Box::new(Pieces),
                rewrite: None,
            }),
        );
        let declared = serde_json::to_value(speech.declaration()).unwrap();
        let back: ServiceDeclaration = serde_json::from_value(declared).unwrap();
        for method in &back.methods {
            assert!(
                method.deadline_ms.unwrap()
                    <= muxscope_protocol::services::MAX_DEADLINE.as_millis() as u64
            );
            if let Some(people) = method.people {
                assert!(
                    people.max_args.is_none_or(|args| args
                        <= muxscope_protocol::services::MAX_PEOPLE_ARGS
                        && args
                            <= method
                                .max_args
                                .unwrap_or(muxscope_protocol::services::DEFAULT_ARGS)),
                    "{}",
                    method.name
                );
                assert!(
                    people.each <= people.all
                        && people.all
                            <= method
                                .max_calls
                                .unwrap_or(muxscope_protocol::services::DEFAULT_CALLS)
                );
            }
            for bound in [method.max_args, method.max_result].into_iter().flatten() {
                assert!(
                    bound <= muxscope_protocol::services::MAX_PAYLOAD,
                    "{}",
                    method.name
                );
            }
        }
        for rewrite in [
            json!({"provider": "claude"}),
            json!({"command": ["/bin/rewrite"], "timeout_seconds": 20}),
        ] {
            serde_json::from_value::<Rewrite>(rewrite)
                .unwrap()
                .validate()
                .unwrap();
        }
        for rewrite in [
            json!({"provider": "gemini"}),
            json!({}),
            json!({"provider": "claude", "command": ["x"]}),
            json!({"provider": "claude", "effort": "max"}),
            json!({"provider": "claude", "timeout_seconds": 1}),
        ] {
            assert!(
                serde_json::from_value::<Rewrite>(rewrite.clone())
                    .unwrap()
                    .validate()
                    .is_err(),
                "{rewrite}"
            );
        }
    }
}
