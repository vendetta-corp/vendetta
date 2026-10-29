//! Reading agent replies aloud for the app through a configured voice service,
//! piece by piece, so playback starts after the first sentences. Each provider
//! is an adapter behind [`Voice`]; ElevenLabs is the first. Credentials come
//! from their source on every reading and are never stored.
use anyhow::{Result, anyhow, bail, ensure};
use muxscope_credentials::TokenSource;
use serde::Deserialize;
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Child, ChildStdout},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, TryRecvError},
    },
    time::{Duration, Instant},
};

/// The most text one request may narrate.
pub(crate) const MAX_TEXT_CHARS: usize = 20_000;
/// ElevenLabs accepts up to 5,000 characters per request with its multilingual model.
const CHUNK_CHARS: usize = 4_500;
/// The first piece is about a sentence, voiced in about a second; each later
/// one may grow four times longer and is still ready long before it is heard.
const FIRST_PIECE_CHARS: usize = 100;
const MAX_AUDIO_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOKEN_BYTES: usize = 4 * 1024;
const CACHE_ENTRIES: usize = 24;
/// ElevenLabs carries a piece's intonation on from at most three before it.
const STITCHED: usize = 3;
const ENDPOINT: &str = "https://api.elevenlabs.io/v1/text-to-speech";
/// `mp3_44100_128` is 128 kbit/s.
const MP3_BYTES_PER_SECOND: f64 = 16_000.0;
/// Seconds of speech per character before any reading measured the voice.
const DEFAULT_PACE: f64 = 0.067;
/// The pace readings before set counts as this many characters of a new one.
const PACE_WEIGHT: f64 = 500.0;
/// How long a listening rewrite runs against the reply's prose; 0.96 to 1.11
/// on replies measured.
const REWRITE_RATIO: f64 = 1.05;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    ElevenLabs,
}

// No Debug: the credential command may name sensitive references.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub provider: Provider,
    pub token: TokenSource,
    /// The provider's voice ID.
    pub voice: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    /// A small model that first turns the reply into something made for listening.
    pub rewrite: Option<RewriteSettings>,
}

/// Extra environment for a rewrite command.
pub(crate) type Environment = Vec<(&'static str, &'static str)>;

/// Which model rewrites replies for listening: a preset for a provider CLI,
/// or a command that reads the instructions and reply on stdin and prints the
/// rewritten text.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RewriteSettings {
    #[serde(default)]
    pub provider: Option<RewriteProvider>,
    pub model: Option<String>,
    /// Reasoning effort for the presets; rewriting needs little.
    #[serde(default = "default_effort")]
    pub effort: String,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default = "default_rewrite_timeout")]
    pub timeout_seconds: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RewriteProvider {
    Claude,
    Codex,
    Omp,
}

fn default_effort() -> String {
    "low".into()
}

fn default_rewrite_timeout() -> u64 {
    30
}

impl RewriteSettings {
    /// The command line, without loading the user's hooks, plugins, MCP
    /// servers, rules, or sessions, which keeps each run quick and private.
    pub(crate) fn argv(&self) -> Result<(Vec<String>, Environment)> {
        let model = |flag: &str, args: &mut Vec<String>| {
            if let Some(model) = &self.model {
                args.extend([flag.to_owned(), model.clone()]);
            }
        };
        let strings = |items: &[&str]| {
            items
                .iter()
                .map(|item| (*item).to_owned())
                .collect::<Vec<_>>()
        };
        match (self.provider, self.command.is_empty()) {
            (Some(RewriteProvider::Claude), true) => {
                let mut args = strings(&[
                    "claude",
                    "-p",
                    "--no-session-persistence",
                    "--tools",
                    "",
                    "--setting-sources",
                    "",
                    "--strict-mcp-config",
                    "--disable-slash-commands",
                    // Streamed, so reading starts with the first sentence.
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--include-partial-messages",
                ]);
                model("--model", &mut args);
                args.extend(["--effort".into(), self.effort.clone()]);
                Ok((
                    args,
                    vec![("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")],
                ))
            }
            (Some(RewriteProvider::Codex), true) => {
                let mut args = strings(&[
                    "codex",
                    "exec",
                    "--ephemeral",
                    "--ignore-user-config",
                    "--ignore-rules",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "read-only",
                    "-c",
                ]);
                args.push(format!("model_reasoning_effort=\"{}\"", self.effort));
                model("-m", &mut args);
                args.push("-".into());
                Ok((args, Vec::new()))
            }
            (Some(RewriteProvider::Omp), true) => {
                let mut args = strings(&[
                    "omp",
                    "-p",
                    "--no-session",
                    "--no-tools",
                    "--no-extensions",
                    "--no-skills",
                    "--no-rules",
                ]);
                model("--model", &mut args);
                args.push(format!("--thinking={}", self.effort));
                Ok((args, Vec::new()))
            }
            (None, false) => Ok((self.command.clone(), Vec::new())),
            _ => bail!("Set either a rewrite provider or a rewrite command"),
        }
    }

    /// The Claude preset prints stream-json events; the others print plain text.
    fn events(&self) -> bool {
        self.provider == Some(RewriteProvider::Claude) && self.command.is_empty()
    }
}

/// Instructions for the rewriting model; the reply follows.
const REWRITE_PROMPT: &str = "Rewrite the reply below so it sounds natural when read aloud by a text-to-speech voice. Keep every fact, decision, and question the listener needs, and numbers that matter, such as counts, versions, and times. Leave out markdown, tables, code, links, file names and paths, line numbers, commit hashes, and other identifiers; where one matters, describe it briefly in plain words. Never say that something was left out, or why, and never mention the reply itself, reading aloud, or where a link is. Use short spoken sentences. Do not greet, comment, or add anything that is not in the reply. Answer with the rewritten text only.\n\nReply:\n";

fn default_model() -> String {
    "eleven_multilingual_v2".into()
}

fn default_timeout() -> u64 {
    60
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    settings.token.validate()?;
    ensure!(
        !settings.voice.is_empty()
            && settings.voice.len() <= 64
            && settings
                .voice
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric()),
        "Narration voice must be the provider's voice ID"
    );
    ensure!(
        !settings.model.is_empty()
            && settings.model.len() <= 64
            && settings
                .model
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
        "Invalid narration model"
    );
    ensure!(
        (5..=300).contains(&settings.timeout_seconds),
        "Narration timeout must be 5 to 300 seconds"
    );
    if let Some(rewrite) = &settings.rewrite {
        let (argv, _) = rewrite.argv()?;
        ensure!(
            argv.first().is_some_and(|program| !program.is_empty())
                && argv.iter().all(|argument| !argument.contains('\0')),
            "Invalid rewrite command"
        );
        ensure!(
            (5..=120).contains(&rewrite.timeout_seconds),
            "Rewrite timeout must be 5 to 120 seconds"
        );
        ensure!(
            matches!(
                rewrite.effort.as_str(),
                "minimal" | "low" | "medium" | "high"
            ),
            "Rewrite effort must be minimal, low, medium, or high"
        );
    }
    Ok(())
}

/// Web addresses as the words "a link": a model handed a raw URL tends to talk
/// about not reading it.
pub(crate) fn without_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = ["https://", "http://"]
        .iter()
        .filter_map(|scheme| rest.find(scheme))
        .min()
    {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let mut end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '>' | '"' | '\''))
            .unwrap_or(tail.len());
        // Sentence punctuation after an address belongs to the sentence.
        while tail[..end].ends_with(['.', ',', ';', ':', '!', '?']) {
            end -= 1;
        }
        out.push_str("a link");
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Turns a reply into text made for listening with a small model, read out
/// as the model writes it.
struct Rewrite {
    argv: Vec<String>,
    env: Environment,
    events: bool,
    timeout: Duration,
    directory: PathBuf,
}

impl Rewrite {
    fn new(settings: &RewriteSettings, directory: PathBuf) -> Result<Self> {
        let (argv, env) = settings.argv()?;
        Ok(Self {
            argv,
            env,
            events: settings.events(),
            timeout: Duration::from_secs(settings.timeout_seconds),
            directory,
        })
    }

    fn start(&self, text: &str) -> Result<Stream> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        std::fs::create_dir_all(&self.directory)?;
        let mut command = Command::new(&self.argv[0]);
        command
            .args(&self.argv[1..])
            // An empty private folder: no project files or instructions to pick up.
            .current_dir(&self.directory)
            // Never an agent: discovery skips processes carrying this marker.
            .env(muxscope_protocol::INTERNAL_ENV, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, value) in &self.env {
            command.env(key, value);
        }
        let mut child = command
            .spawn()
            .map_err(|_| anyhow!("The rewrite command could not start"))?;
        let mut stdin = child.stdin.take().expect("piped");
        let input = format!("{REWRITE_PROMPT}{}", without_links(text));
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
        let stdout = child.stdout.take().expect("piped");
        let (sender, receiver) = mpsc::channel();
        let events = self.events;
        std::thread::spawn(move || read_rewrite(stdout, events, &sender));
        Ok(Stream {
            child,
            receiver,
            deadline: Instant::now() + self.timeout,
        })
    }
}

/// What the rewrite's reader passes on: text as it is written, then its end.
/// A reader that stops without the end could not read the output within limits.
enum Output {
    Text(String),
    End,
}

fn read_rewrite(stdout: ChildStdout, events: bool, sender: &mpsc::Sender<Output>) {
    const MAX_LINE: u64 = 256 * 1024;
    const MAX_TEXT: usize = 64 * 1024;
    let mut reader = BufReader::new(stdout);
    let mut written = 0;
    loop {
        let mut line = Vec::new();
        match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(0) => {
                let _ = sender.send(Output::End);
                return;
            }
            Ok(count) if count < MAX_LINE as usize || line.ends_with(b"\n") => {}
            _ => return,
        }
        let Ok(line) = String::from_utf8(line) else {
            return;
        };
        let text = if events { delta(&line) } else { Some(line) };
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            written += text.len();
            if written > MAX_TEXT || sender.send(Output::Text(text)).is_err() {
                return;
            }
        }
    }
}

/// The answer text a Claude stream-json event adds, if any.
fn delta(line: &str) -> Option<String> {
    let event: serde_json::Value = serde_json::from_str(line).ok()?;
    let delta = &event["event"]["delta"];
    (event["type"] == "stream_event" && delta["type"] == "text_delta")
        .then(|| delta["text"].as_str().map(str::to_owned))
        .flatten()
}

/// A rewrite being written; dropping it ends the command.
struct Stream {
    child: Child,
    receiver: mpsc::Receiver<Output>,
    deadline: Instant,
}

/// What the rewrite wrote since it was last asked.
enum Written {
    Text(String),
    /// Nothing new yet.
    Nothing,
    /// It ended well.
    End,
}

impl Stream {
    /// The rewrite's next text or its end; without `wait`, Nothing when it has
    /// written nothing new. Text already written counts even when reading
    /// earlier pieces took past the deadline.
    fn next(&mut self, stop: &AtomicBool, wait: bool) -> Result<Written> {
        loop {
            let output = if wait {
                self.receiver.recv_timeout(Duration::from_millis(50))
            } else {
                self.receiver.try_recv().map_err(|error| match error {
                    TryRecvError::Empty => RecvTimeoutError::Timeout,
                    TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                })
            };
            match output {
                Ok(Output::Text(text)) => return Ok(Written::Text(text)),
                Ok(Output::End) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("The rewrite's output could not be read")
                }
                Err(RecvTimeoutError::Timeout) if !wait => return Ok(Written::Nothing),
                Err(RecvTimeoutError::Timeout) => {
                    ensure!(!stop.load(Ordering::Acquire), "Reading aloud was cancelled");
                    ensure!(Instant::now() < self.deadline, "The rewrite took too long");
                }
            }
        }
        loop {
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "The rewrite command failed");
                return Ok(Written::End);
            }
            ensure!(Instant::now() < self.deadline, "The rewrite took too long");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug)]
pub(crate) struct Audio {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    pub seconds: f64,
}

/// A voice service adapter.
pub(crate) trait Voice: Send + Sync {
    /// Gets ready to read one reply, such as by loading the service's key.
    fn start(&self, stop: &AtomicBool) -> Result<Box<dyn Reading + '_>>;
}

/// One reply read aloud piece by piece, each continuing from those before it.
pub(crate) trait Reading {
    fn read(&mut self, piece: &str, stop: &AtomicBool) -> Result<Audio>;
}

/// Reads replies aloud with the configured voice, after the listening rewrite
/// when there is one, and keeps recent readings by the reply they read, so
/// neither runs twice for it.
pub(crate) struct Narrator {
    voice: Box<dyn Voice>,
    rewrite: Option<Rewrite>,
    recent: Mutex<VecDeque<(String, Arc<Vec<Audio>>)>>,
    /// The voice's seconds per character, learned from earlier readings.
    pace: Mutex<f64>,
}

pub(crate) fn create(settings: &Settings, directory: &std::path::Path) -> Result<Narrator> {
    validate(settings)?;
    let voice = match settings.provider {
        Provider::ElevenLabs => Box::new(ElevenLabs::new(settings, ENDPOINT)),
    };
    let rewrite = settings
        .rewrite
        .as_ref()
        .map(|rewrite| Rewrite::new(rewrite, directory.join("narration-rewrite")))
        .transpose()?;
    Ok(Narrator::new(voice, rewrite))
}

impl Narrator {
    fn new(voice: Box<dyn Voice>, rewrite: Option<Rewrite>) -> Self {
        Self {
            voice,
            rewrite,
            recent: Mutex::new(VecDeque::new()),
            pace: Mutex::new(DEFAULT_PACE),
        }
    }

    /// Reads text aloud, handing each piece's audio to `part` in order as soon
    /// as it is ready, with the whole reading's length in seconds, estimated
    /// until the last piece; an error from `part` ends the reading.
    pub(crate) fn narrate(
        &self,
        text: &str,
        stop: &AtomicBool,
        part: &mut dyn FnMut(&Audio, f64) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            text.chars().count() <= MAX_TEXT_CHARS,
            "This reply is too long to read aloud"
        );
        let hit = self
            .recent
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|(cached, _)| cached == text)
            .map(|(_, parts)| parts.clone());
        if let Some(parts) = hit {
            let length = parts.iter().map(|audio| audio.seconds).sum();
            return parts.iter().try_for_each(|audio| part(audio, length));
        }
        let mut parts = Vec::new();
        self.read(text, stop, &mut |audio, length| {
            part(&audio, length)?;
            parts.push(audio);
            Ok(())
        })?;
        let mut recent = self.recent.lock().unwrap_or_else(|p| p.into_inner());
        recent.push_back((text.to_owned(), Arc::new(parts)));
        while recent.len() > CACHE_ENTRIES {
            recent.pop_front();
        }
        Ok(())
    }

    fn read(
        &self,
        text: &str,
        stop: &AtomicBool,
        deliver: &mut dyn FnMut(Audio, f64) -> Result<()>,
    ) -> Result<()> {
        // The rewrite starts first, so its model loads while the voice gets ready.
        let stream = self.rewrite.as_ref().and_then(|rewrite| {
            rewrite
                .start(text)
                .inspect_err(|error| eprintln!("Listening rewrite skipped: {error}"))
                .ok()
        });
        let mut reading = self.voice.start(stop)?;
        let prose = if self.rewrite.is_some() {
            speakable(text)
        } else {
            text.to_owned()
        };
        let mut script = Script::new(stream, prose);
        let prior = *self.pace.lock().unwrap_or_else(|p| p.into_inner());
        let mut length = Length::new(prior);
        loop {
            script.take(stop, true, length.read > 0)?;
            let Some(piece) = script.queue.pop_front() else {
                break;
            };
            let audio = reading.read(&piece, stop)?;
            length.add(&piece, &audio);
            // What the rewrite wrote meanwhile sharpens the estimate; a failure
            // shows after this piece.
            let taken = script.take(stop, false, true);
            deliver(audio, length.estimate(script.remaining()))?;
            taken?;
        }
        ensure!(length.read > 0, "Nothing to read aloud");
        *self.pace.lock().unwrap_or_else(|p| p.into_inner()) = length.pace();
        Ok(())
    }
}

/// What there is to read: the reply's prose, or its rewrite as it is written,
/// in pieces.
struct Script {
    rewrite: Option<Stream>,
    pieces: Pieces,
    /// Pieces ready to read, in order.
    queue: VecDeque<String>,
    /// Read instead when the rewrite fails before anything is heard.
    prose: String,
    written: usize,
    /// Until the rewrite ends, it is expected to run about as long as the prose.
    expected: usize,
}

impl Script {
    fn new(rewrite: Option<Stream>, prose: String) -> Self {
        let mut script = Self {
            expected: (prose.chars().count() as f64 * REWRITE_RATIO) as usize,
            rewrite,
            pieces: Pieces::default(),
            queue: VecDeque::new(),
            prose,
            written: 0,
        };
        if script.rewrite.is_none() {
            script.read_prose();
        }
        script
    }

    fn read_prose(&mut self) {
        self.rewrite = None;
        self.pieces = Pieces::default();
        self.queue = self.pieces.push(&self.prose).into();
        self.queue.extend(self.pieces.finish());
    }

    /// Takes in what the rewrite wrote so far, waiting for more only with
    /// `wait` while nothing is left to read. Once a piece was `heard`, a
    /// failed rewrite cannot start over with the prose.
    fn take(&mut self, stop: &AtomicBool, wait: bool, heard: bool) -> Result<()> {
        while let Some(rewrite) = self.rewrite.as_mut() {
            match rewrite.next(stop, wait && self.queue.is_empty()) {
                Ok(Written::Text(more)) => {
                    self.written += more.chars().count();
                    self.queue.extend(self.pieces.push(&more));
                }
                Ok(Written::Nothing) => break,
                Ok(Written::End) if heard || !self.queue.is_empty() || !self.pieces.is_empty() => {
                    self.rewrite = None;
                    self.queue.extend(self.pieces.finish());
                }
                Err(_) if heard => {
                    self.rewrite = None;
                    bail!("The rewrite stopped partway");
                }
                outcome => {
                    let reason = match outcome {
                        Err(error) => error.to_string(),
                        _ => "The rewrite was empty".into(),
                    };
                    eprintln!("Listening rewrite skipped: {reason}");
                    self.read_prose();
                }
            }
        }
        Ok(())
    }

    /// Characters left to read, as far as is known.
    fn remaining(&self) -> usize {
        let queued: usize = self.queue.iter().map(|piece| piece.chars().count()).sum();
        let unwritten = match self.rewrite {
            Some(_) => self.expected.saturating_sub(self.written),
            None => 0,
        };
        queued + self.pieces.pending() + unwritten
    }
}

/// How long a reading lasts, estimated as it is read: the audio so far, then
/// the text left at the pace heard so far, weighed against the pace of readings
/// before until this one has heard enough of its own.
struct Length {
    prior: f64,
    seconds: f64,
    read: usize,
}

impl Length {
    fn new(prior: f64) -> Self {
        Self {
            prior,
            seconds: 0.0,
            read: 0,
        }
    }

    fn add(&mut self, piece: &str, audio: &Audio) {
        self.read += piece.chars().count();
        self.seconds += audio.seconds;
    }

    fn pace(&self) -> f64 {
        (self.seconds + PACE_WEIGHT * self.prior) / (self.read as f64 + PACE_WEIGHT)
    }

    fn estimate(&self, remaining: usize) -> f64 {
        self.seconds + remaining as f64 * self.pace()
    }
}

/// Text cut into pieces to read aloud as it is written: whole sentences, the
/// first piece short so playback starts soon, later ones longer, none past
/// what one request takes.
#[derive(Default)]
struct Pieces {
    /// Finished sentences not yet handed out.
    ready: String,
    ready_chars: usize,
    /// The sentence still being written.
    partial: String,
    given: u32,
}

impl Pieces {
    fn target(&self) -> usize {
        FIRST_PIECE_CHARS
            .saturating_mul(4usize.saturating_pow(self.given))
            .min(CHUNK_CHARS)
    }

    fn is_empty(&self) -> bool {
        self.ready.trim().is_empty() && self.partial.trim().is_empty()
    }

    /// Characters written but not yet handed out.
    fn pending(&self) -> usize {
        self.ready_chars + self.partial.chars().count()
    }

    /// Adds written text; returns the pieces it completes.
    fn push(&mut self, text: &str) -> Vec<String> {
        self.partial.push_str(text);
        let mut pieces = Vec::new();
        while let Some(end) = sentence_end(&self.partial) {
            let sentence: String = self.partial.drain(..end).collect();
            self.sentence(&sentence, &mut pieces);
        }
        pieces
    }

    /// The rest, once all text is written.
    fn finish(&mut self) -> Vec<String> {
        let mut pieces = Vec::new();
        let rest = std::mem::take(&mut self.partial);
        self.sentence(&rest, &mut pieces);
        self.flush(&mut pieces);
        pieces
    }

    fn sentence(&mut self, sentence: &str, pieces: &mut Vec<String>) {
        if sentence.chars().count() > CHUNK_CHARS {
            // One overlong sentence splits at spaces.
            for word in sentence.split_inclusive(' ') {
                self.append(word, pieces);
            }
        } else {
            self.append(sentence, pieces);
        }
        if self.ready_chars >= self.target() {
            self.flush(pieces);
        }
    }

    fn append(&mut self, text: &str, pieces: &mut Vec<String>) {
        let length = text.chars().count();
        if self.ready_chars + length > CHUNK_CHARS {
            self.flush(pieces);
        }
        self.ready.push_str(text);
        self.ready_chars += length;
    }

    fn flush(&mut self, pieces: &mut Vec<String>) {
        let piece = self.ready.trim();
        if !piece.is_empty() {
            pieces.push(piece.to_owned());
            self.given += 1;
        }
        self.ready.clear();
        self.ready_chars = 0;
    }
}

/// Where the first finished sentence ends: after a line end, or after its
/// closing mark and any quotes or brackets once whitespace follows, so a
/// version such as 1.1 never ends one.
fn sentence_end(text: &str) -> Option<usize> {
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if c == '\n' {
            return Some(index + 1);
        }
        if matches!(c, '.' | '!' | '?' | '…') {
            let mut end = index + c.len_utf8();
            while let Some(&(at, closer)) = chars.peek()
                && matches!(closer, '"' | '\'' | ')' | ']' | '”' | '’' | '»')
            {
                end = at + closer.len_utf8();
                chars.next();
            }
            if chars.peek().is_some_and(|(_, next)| next.is_whitespace()) {
                return Some(end);
            }
        }
    }
    None
}

struct ElevenLabs {
    settings: Settings,
    endpoint: String,
    agent: ureq::Agent,
}

impl ElevenLabs {
    fn new(settings: &Settings, endpoint: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(endpoint.starts_with("https://"))
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(16 * 1024)
            .timeout_global(Some(Duration::from_secs(settings.timeout_seconds)))
            .build();
        Self {
            settings: settings.clone(),
            endpoint: endpoint.to_owned(),
            agent: ureq::Agent::new_with_config(config),
        }
    }
}

impl Voice for ElevenLabs {
    fn start(&self, stop: &AtomicBool) -> Result<Box<dyn Reading + '_>> {
        let deadline = Instant::now() + Duration::from_secs(self.settings.timeout_seconds);
        let key = self
            .settings
            .token
            .load_with_limits(stop, deadline, MAX_TOKEN_BYTES)?;
        let mut key = ureq::http::HeaderValue::from_str(key.trim())
            .map_err(|_| anyhow!("The narration key is invalid"))?;
        key.set_sensitive(true);
        Ok(Box::new(ElevenLabsReading {
            voice: self,
            key,
            previous: VecDeque::new(),
        }))
    }
}

struct ElevenLabsReading<'a> {
    voice: &'a ElevenLabs,
    key: ureq::http::HeaderValue,
    /// The latest pieces' request IDs, which carry their intonation on.
    previous: VecDeque<String>,
}

impl Reading for ElevenLabsReading<'_> {
    fn read(&mut self, piece: &str, stop: &AtomicBool) -> Result<Audio> {
        ensure!(!stop.load(Ordering::Acquire), "Reading aloud was cancelled");
        let url = format!(
            "{}/{}?output_format=mp3_44100_128",
            self.voice.endpoint, self.voice.settings.voice
        );
        let mut body = serde_json::json!({"text": piece, "model_id": self.voice.settings.model});
        if !self.previous.is_empty() {
            body["previous_request_ids"] = serde_json::json!(self.previous);
        }
        let mut response = self
            .voice
            .agent
            .post(&url)
            .header("xi-api-key", self.key.clone())
            .header("Accept", "audio/mpeg")
            .header("Content-Type", "application/json")
            .send(body.to_string())
            // Error sources can echo headers; report the failure only.
            .map_err(|_| anyhow!("The voice service could not be reached"))?;
        ensure!(
            response.status().is_success(),
            "The voice service refused the request (HTTP {})",
            response.status().as_u16()
        );
        if let Some(id) = response
            .headers()
            .get("request-id")
            .and_then(|id| id.to_str().ok())
            .filter(|id| !id.is_empty() && id.len() <= 128)
        {
            self.previous.push_back(id.to_owned());
            if self.previous.len() > STITCHED {
                self.previous.pop_front();
            }
        }
        let mut audio = Vec::new();
        response
            .body_mut()
            .with_config()
            .limit(MAX_AUDIO_BYTES)
            .reader()
            .read_to_end(&mut audio)
            .map_err(|_| anyhow!("The voice service's audio could not be read within limits"))?;
        ensure!(!audio.is_empty(), "The voice service returned no audio");
        Ok(Audio {
            mime: "audio/mpeg",
            seconds: audio.len() as f64 / MP3_BYTES_PER_SECOND,
            bytes: audio,
        })
    }
}

/// What a reply sounds like read aloud: its prose only. Code, tables, quotes,
/// and tool lines are left out; links read as their text and bare addresses
/// as "link"; each heading, paragraph, and list item ends as a sentence.
pub(crate) fn speakable(markdown: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let markdown = markdown.replace('\u{2029}', "\n\n");
    let mut sentences = Vec::new();
    let mut current = String::new();
    let mut skipped = 0usize;
    let flush = |current: &mut String, sentences: &mut Vec<String>| {
        let text = current.split_whitespace().collect::<Vec<_>>().join(" ");
        current.clear();
        // Tool calls render as their own `⏺ Tool(…)` lines.
        if text.is_empty() || text.starts_with('⏺') {
            return;
        }
        let ends = text.ends_with(['.', '!', '?', ':', ';', '…']);
        sentences.push(if ends { text } else { format!("{text}.") });
    };
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(&markdown, options) {
        match event {
            Event::Start(
                Tag::CodeBlock(_) | Tag::BlockQuote(_) | Tag::Table(_) | Tag::HtmlBlock,
            ) => skipped += 1,
            Event::End(
                TagEnd::CodeBlock | TagEnd::BlockQuote(_) | TagEnd::Table | TagEnd::HtmlBlock,
            ) => skipped = skipped.saturating_sub(1),
            _ if skipped > 0 => {}
            Event::Start(Tag::Item) => flush(&mut current, &mut sentences),
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item) => {
                flush(&mut current, &mut sentences)
            }
            Event::Text(text) | Event::Code(text) => {
                for word in text.split_inclusive(char::is_whitespace) {
                    let bare = word.trim_end();
                    if bare.starts_with("http://") || bare.starts_with("https://") {
                        current.push_str("link");
                        current.push_str(&word[bare.len()..]);
                    } else {
                        current.push_str(word);
                    }
                }
            }
            Event::SoftBreak | Event::HardBreak => current.push(' '),
            _ => {}
        }
    }
    flush(&mut current, &mut sentences);
    sentences.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn speakable_keeps_prose_and_drops_code_tables_quotes_and_tools() {
        let reply = "# Done\n\nI fixed **the bug** in `app.rs`; see [the PR](https://x.dev/1) \
                     or https://x.dev/2\n\n> thinking\n\n```\ncode\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n\
                     \u{2029}⏺ Bash(ls)\n\n- first\n- second!\n";
        assert_eq!(
            speakable(reply),
            "Done. I fixed the bug in app.rs; see the PR or link. first. second!"
        );
    }

    fn settings(command: &str) -> Settings {
        Settings {
            provider: Provider::ElevenLabs,
            token: TokenSource::Command {
                command: vec!["/bin/sh".into(), "-c".into(), command.into()],
            },
            voice: "JBFqnCBsd6RMkjVDRZzb".into(),
            model: default_model(),
            timeout_seconds: 10,
            rewrite: None,
        }
    }

    /// Hands back what it was asked to read, to show what reached the voice,
    /// as if read at this pace.
    struct Echo;

    const ECHO_PACE: f64 = 0.05;

    impl Voice for Echo {
        fn start(&self, _: &AtomicBool) -> Result<Box<dyn Reading + '_>> {
            Ok(Box::new(Echo))
        }
    }

    impl Reading for Echo {
        fn read(&mut self, piece: &str, _: &AtomicBool) -> Result<Audio> {
            Ok(Audio {
                mime: "text/plain",
                bytes: piece.as_bytes().to_vec(),
                seconds: piece.chars().count() as f64 * ECHO_PACE,
            })
        }
    }

    /// Echo, taking a second over the first piece, as a voice service takes a while.
    struct Slow;

    impl Voice for Slow {
        fn start(&self, _: &AtomicBool) -> Result<Box<dyn Reading + '_>> {
            Ok(Box::new(SlowReading { first: true }))
        }
    }

    struct SlowReading {
        first: bool,
    }

    impl Reading for SlowReading {
        fn read(&mut self, piece: &str, stop: &AtomicBool) -> Result<Audio> {
            if std::mem::take(&mut self.first) {
                std::thread::sleep(Duration::from_secs(1));
            }
            Echo.read(piece, stop)
        }
    }

    /// Each piece read, as text, and how long after the start it came.
    fn parts(narrator: &Narrator, text: &str) -> (Vec<(String, Duration)>, Result<()>) {
        let (parts, result) = lengths(narrator, text);
        let parts = parts.into_iter().map(|(text, at, _)| (text, at)).collect();
        (parts, result)
    }

    /// Each piece read, as text, when it came, and the whole reading's length
    /// estimated with it.
    fn lengths(narrator: &Narrator, text: &str) -> (Vec<(String, Duration, f64)>, Result<()>) {
        let started = Instant::now();
        let mut parts = Vec::new();
        let result = narrator.narrate(text, &AtomicBool::new(false), &mut |audio, length| {
            parts.push((
                String::from_utf8(audio.bytes.clone()).unwrap(),
                started.elapsed(),
                length,
            ));
            Ok(())
        });
        (parts, result)
    }

    fn texts(parts: &[(String, Duration)]) -> Vec<&str> {
        parts.iter().map(|(text, _)| text.as_str()).collect()
    }

    fn rewriter(script: &str, timeout: u64) -> (tempfile::TempDir, Narrator) {
        let directory = tempfile::tempdir().unwrap();
        let settings = RewriteSettings {
            provider: None,
            model: None,
            effort: default_effort(),
            command: vec!["/bin/sh".into(), "-c".into(), script.into()],
            timeout_seconds: timeout,
        };
        let rewrite = Rewrite::new(&settings, directory.path().join("rewrite")).unwrap();
        (directory, Narrator::new(Box::new(Echo), Some(rewrite)))
    }

    #[test]
    fn replies_are_rewritten_for_listening_in_a_private_folder_never_as_agents() {
        let (directory, narrator) = rewriter(
            "input=$(cat); case \"$input\" in *'Reply:'*'**Done**'*) ;; *) exit 3;; esac; \
             printf '%s' \"$MUXSCOPE_INTERNAL\" > marker; echo '  Done, spoken.  '",
            10,
        );
        let (parts, result) = parts(&narrator, "**Done**");
        result.unwrap();
        assert_eq!(texts(&parts), ["Done, spoken."]);
        let marker = directory.path().join("rewrite/marker");
        assert_eq!(std::fs::read_to_string(marker).unwrap(), "1");
    }

    #[test]
    fn pieces_are_read_while_the_rewrite_is_still_writing() {
        let first = format!("First {}.", "a".repeat(300));
        let (_directory, narrator) = rewriter(
            &format!("cat >/dev/null; echo '{first}'; sleep 2; echo 'Second. Third.'"),
            10,
        );
        let (parts, result) = parts(&narrator, "Reply.");
        result.unwrap();
        assert_eq!(texts(&parts), [first.as_str(), "Second. Third."]);
        assert!(parts[0].1 < Duration::from_millis(1500), "{:?}", parts[0].1);
        assert!(parts[1].1 >= Duration::from_secs(2));
    }

    #[test]
    fn each_part_estimates_the_whole_reading_with_the_pace_learned_before() {
        let narrator = Narrator::new(Box::new(Echo), None);
        let text = |word: &str| -> String {
            (0..60)
                .map(|n| format!("Sentence {n} {}. ", word.repeat(88 / word.len())))
                .collect()
        };
        let exact = |parts: &[(String, Duration, f64)]| -> f64 {
            parts
                .iter()
                .map(|(text, _, _)| text.chars().count() as f64 * ECHO_PACE)
                .sum()
        };
        let (first, result) = lengths(&narrator, &text("x"));
        result.unwrap();
        let total = exact(&first);
        assert!(first.len() > 2);
        // Even the first part tells about how long the whole reading is.
        assert!(first[0].2 > total * 0.8, "{} of {total}", first[0].2);
        assert!((first.last().unwrap().2 - total).abs() < 1e-9);
        // The next reading starts from the pace this one had.
        let (next, result) = lengths(&narrator, &text("y"));
        result.unwrap();
        let total = exact(&next);
        assert!(
            (next[0].2 / total - 1.0).abs() < 0.05,
            "{} of {total}",
            next[0].2
        );
        // A cached replay knows its length exactly.
        let (replayed, _) = lengths(&narrator, &text("x"));
        let total = exact(&first);
        assert!(
            replayed
                .iter()
                .all(|(_, _, length)| (length - total).abs() < 1e-9)
        );
    }

    #[test]
    fn until_the_rewrite_ends_it_is_expected_to_run_as_long_as_the_prose() {
        let sentences: Vec<String> = (0..30)
            .map(|n| format!("Sentence {n} {}.", "x".repeat(88)))
            .collect();
        let (head, rest) = (sentences[..3].join(" "), sentences[3..].join(" "));
        let (_directory, narrator) = rewriter(
            &format!("cat >/dev/null; echo '{head}'; sleep 2; echo '{rest}'"),
            10,
        );
        *narrator.pace.lock().unwrap() = ECHO_PACE;
        let (parts, result) = lengths(&narrator, &sentences.join("\n\n"));
        result.unwrap();
        let total: f64 = parts
            .iter()
            .map(|(text, _, _)| text.chars().count() as f64 * ECHO_PACE)
            .sum();
        assert!(
            parts[0].1 < Duration::from_millis(1500),
            "read before the rewrite ended"
        );
        assert!(
            (parts[0].2 / total - 1.0).abs() < 0.1,
            "{} of {total}",
            parts[0].2
        );
        assert!((parts.last().unwrap().2 - total).abs() < 1e-9);
    }

    #[test]
    fn what_the_rewrite_wrote_while_a_piece_was_read_counts_toward_its_estimate() {
        let sentences: Vec<String> = (0..30)
            .map(|n| format!("Sentence {n} {}.", "x".repeat(88)))
            .collect();
        let (head, rest) = (sentences[0].clone(), sentences[1..].join(" "));
        let (_directory, mut narrator) = rewriter(
            &format!("cat >/dev/null; echo '{head}'; sleep 0.1; echo '{rest}'"),
            10,
        );
        narrator.voice = Box::new(Slow);
        *narrator.pace.lock().unwrap() = ECHO_PACE;
        // Far shorter than the rewrite, so an estimate from it would be wrong.
        let (parts, result) = lengths(&narrator, "Reply.");
        result.unwrap();
        let total: f64 = parts
            .iter()
            .map(|(text, _, _)| text.chars().count() as f64 * ECHO_PACE)
            .sum();
        assert!(parts.len() > 2);
        assert!(
            (parts[0].2 - total).abs() < 1e-6,
            "{} of {total}",
            parts[0].2
        );
    }

    #[test]
    fn a_failed_or_slow_rewrite_reads_the_reply_prose_unless_some_was_read() {
        let reply = "# As is\n\n```\ncode\n```\n";
        let (_failed, failing) = rewriter("cat >/dev/null; exit 1", 10);
        let (read, result) = parts(&failing, reply);
        result.unwrap();
        assert_eq!(texts(&read), ["As is."]);
        let (_empty, empty) = rewriter("cat >/dev/null; echo '  '", 10);
        assert_eq!(texts(&parts(&empty, reply).0), ["As is."]);
        let (_slow, mut slow) = rewriter("sleep 30", 5);
        slow.rewrite.as_mut().unwrap().timeout = Duration::from_millis(200);
        let started = Instant::now();
        assert_eq!(texts(&parts(&slow, reply).0), ["As is."]);
        assert!(started.elapsed() < Duration::from_secs(5));
        // Once a piece was heard, starting over would repeat it.
        let first = format!("First {}.", "a".repeat(300));
        let (_partway, partway) = rewriter(
            &format!("cat >/dev/null; echo '{first}'; sleep 1; exit 1"),
            10,
        );
        let (read, result) = parts(&partway, reply);
        assert_eq!(texts(&read), [first.as_str()]);
        assert!(result.unwrap_err().to_string().contains("partway"));
    }

    #[test]
    fn readings_are_cached_by_reply() {
        let (_directory, narrator) = rewriter("cat >/dev/null; date +%s%N", 10);
        let first = parts(&narrator, "Reply.").0;
        assert_eq!(parts(&narrator, "Reply.").0[0].0, first[0].0);
        assert_ne!(parts(&narrator, "Another.").0[0].0, first[0].0);
    }

    #[test]
    fn claude_events_give_only_the_answer_text() {
        let delta = |kind: &str, text: &str| {
            serde_json::json!({"type":"stream_event","event":{"type":"content_block_delta",
                "delta":{"type":kind,"text":text,"thinking":text}}})
            .to_string()
        };
        assert_eq!(
            super::delta(&delta("text_delta", "Hi.")).as_deref(),
            Some("Hi.")
        );
        assert_eq!(super::delta(&delta("thinking_delta", "Hmm")), None);
        assert_eq!(
            super::delta(r#"{"type":"result","result":"Hi."}"#),
            None,
            "the final result repeats the text"
        );
        assert_eq!(super::delta("not json"), None);
    }

    #[test]
    fn the_first_piece_is_short_and_later_ones_grow() {
        let sentence = |n: usize| format!("Sentence {n} {}. ", "x".repeat(88));
        let text: String = (0..80).map(sentence).collect();
        let mut pieces = Pieces::default();
        let mut all = Vec::new();
        // Written a few characters at a time, as a model streams it.
        for chunk in text.as_bytes().chunks(7) {
            all.extend(pieces.push(std::str::from_utf8(chunk).unwrap()));
        }
        all.extend(pieces.finish());
        let lengths: Vec<usize> = all.iter().map(|piece| piece.chars().count()).collect();
        assert!((100..250).contains(&lengths[0]), "{lengths:?}");
        assert!((400..520).contains(&lengths[1]), "{lengths:?}");
        assert!(lengths.iter().all(|length| *length <= CHUNK_CHARS));
        assert_eq!(all.join(" "), text.trim());
        assert!(all.iter().all(|piece| piece.ends_with('.')));
    }

    #[test]
    fn sentences_end_at_marks_followed_by_space_and_overlong_ones_split_at_words() {
        assert_eq!(sentence_end("Version 1.1 is out. Next"), Some(19));
        assert_eq!(sentence_end("He said \"done.\" Then"), Some(15));
        assert_eq!(sentence_end("Line\nnext"), Some(5));
        assert_eq!(sentence_end("Not yet."), None, "more may follow");
        let mut pieces = Pieces::default();
        let long = "word ".repeat(1_000);
        let mut all = pieces.push(&long);
        all.extend(pieces.finish());
        assert!(all.len() == 2 && all.iter().all(|piece| piece.len() <= CHUNK_CHARS));
        assert!(Pieces::default().finish().is_empty());
    }

    #[test]
    fn links_become_words_before_the_rewrite() {
        assert_eq!(
            without_links("Ready: https://x.dev/a?b=1. See [log](http://y/z) and <https://q>"),
            "Ready: a link. See [log](a link) and <a link>"
        );
        assert_eq!(without_links("no links"), "no links");
    }

    #[test]
    fn rewrite_presets_skip_user_configuration_and_need_one_choice() {
        let preset = |provider, model: Option<&str>| RewriteSettings {
            provider: Some(provider),
            model: model.map(str::to_owned),
            effort: default_effort(),
            command: Vec::new(),
            timeout_seconds: 30,
        };
        let (claude, env) = preset(RewriteProvider::Claude, Some("haiku"))
            .argv()
            .unwrap();
        assert_eq!(claude[..2], ["claude", "-p"]);
        assert!(
            claude
                .windows(2)
                .any(|pair| pair == ["--output-format", "stream-json"])
        );
        assert!(claude.contains(&"--include-partial-messages".to_owned()));
        assert!(
            claude
                .windows(2)
                .any(|pair| pair == ["--setting-sources", ""])
        );
        assert!(claude.contains(&"--strict-mcp-config".to_owned()));
        assert!(claude.windows(2).any(|pair| pair == ["--model", "haiku"]));
        assert!(claude.ends_with(&["--effort".to_owned(), "low".to_owned()]));
        assert_eq!(env, [("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")]);
        let (codex, _) = preset(RewriteProvider::Codex, None).argv().unwrap();
        assert!(codex.contains(&"--ignore-user-config".to_owned()) && codex.last().unwrap() == "-");
        assert!(codex.contains(&"model_reasoning_effort=\"low\"".to_owned()));
        let (omp, _) = preset(RewriteProvider::Omp, Some("haiku")).argv().unwrap();
        assert!(
            omp.contains(&"--no-extensions".to_owned())
                && omp.contains(&"--thinking=low".to_owned())
        );
        assert!(preset(RewriteProvider::Claude, None).events());
        assert!(!preset(RewriteProvider::Codex, None).events());
        let mut both = preset(RewriteProvider::Claude, None);
        both.command = vec!["x".into()];
        assert!(both.argv().is_err());
    }

    #[test]
    fn settings_reject_odd_voices_models_and_timeouts() {
        assert!(validate(&settings("echo k")).is_ok());
        let mut bad = settings("echo k");
        bad.voice = "../x".into();
        assert!(validate(&bad).is_err());
        let mut bad = settings("echo k");
        bad.model = "m odel".into();
        assert!(validate(&bad).is_err());
        let mut bad = settings("echo k");
        bad.timeout_seconds = 1;
        assert!(validate(&bad).is_err());
    }

    /// A loopback stand-in for the voice service: checks the key, voice, and
    /// model, answers with fake MP3 bytes and a request ID, and keeps each body.
    fn service(status: u16) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let seen = bodies.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut length = 0;
                let mut key = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if lower.starts_with("xi-api-key:") {
                        key = line[11..].trim().to_owned();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert!(
                    request.contains("/JBFqnCBsd6RMkjVDRZzb?output_format=mp3_44100_128"),
                    "{request}"
                );
                assert_eq!(key, "secret-key");
                assert_eq!(body["model_id"], "eleven_multilingual_v2");
                let audio = format!("MP3[{}]", body["text"].as_str().unwrap());
                let mut bodies = seen.lock().unwrap();
                bodies.push(body);
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: audio/mpeg\r\nrequest-id: r{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{audio}",
                    bodies.len(),
                    audio.len()
                )
                .unwrap();
            }
        });
        (format!("http://{address}/v1/text-to-speech"), bodies)
    }

    #[test]
    fn elevenlabs_reads_each_piece_after_the_ones_before_and_replays_from_cache() {
        let (endpoint, seen) = service(200);
        let narrator = Narrator::new(
            Box::new(ElevenLabs::new(&settings("printf secret-key"), &endpoint)),
            None,
        );
        let text: String = (0..60)
            .map(|n| format!("Sentence {n} {}. ", "x".repeat(88)))
            .collect();
        let mut read = Vec::new();
        let mut collect = |audio: &Audio, _| {
            assert_eq!(audio.mime, "audio/mpeg");
            read.push(String::from_utf8(audio.bytes.clone()).unwrap());
            Ok(())
        };
        narrator
            .narrate(&text, &AtomicBool::new(false), &mut collect)
            .unwrap();
        let bodies = seen.lock().unwrap().clone();
        assert_eq!(bodies.len(), 4);
        assert!(read[0].starts_with("MP3[Sentence 0 ") && read.len() == 4);
        assert!(bodies[0].get("previous_request_ids").is_none());
        assert_eq!(bodies[1]["previous_request_ids"], serde_json::json!(["r1"]));
        assert_eq!(
            bodies[3]["previous_request_ids"],
            serde_json::json!(["r1", "r2", "r3"])
        );
        let mut replayed = Vec::new();
        narrator
            .narrate(&text, &AtomicBool::new(false), &mut |audio, _| {
                replayed.push(String::from_utf8(audio.bytes.clone()).unwrap());
                Ok(())
            })
            .unwrap();
        assert_eq!(replayed, read, "a replay sends every part again");
        assert_eq!(seen.lock().unwrap().len(), 4, "a replay is cached");
    }

    #[test]
    fn a_closed_listener_ends_the_reading() {
        let (endpoint, bodies) = service(200);
        let narrator = Narrator::new(
            Box::new(ElevenLabs::new(&settings("printf secret-key"), &endpoint)),
            None,
        );
        let text: String = (0..60).map(|n| format!("Sentence {n}. ")).collect();
        let error = narrator
            .narrate(&text, &AtomicBool::new(false), &mut |_, _| {
                bail!("The app left")
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "The app left");
        assert_eq!(bodies.lock().unwrap().len(), 1);
    }

    #[test]
    fn refusals_report_status_without_the_key() {
        let (endpoint, _) = service(401);
        let narrator = Narrator::new(
            Box::new(ElevenLabs::new(&settings("printf secret-key"), &endpoint)),
            None,
        );
        let error = narrator
            .narrate("Hi.", &AtomicBool::new(false), &mut |_, _| Ok(()))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("401") && !error.contains("secret-key"),
            "{error}"
        );
    }
}
