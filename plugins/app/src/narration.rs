//! Reading agent replies aloud for the app with the speech service's voice
//! (`vendetta-speech`, through the worker; for a person without one, the
//! admin's), piece by piece, so playback starts after the first sentences,
//! after `[plugins.app.narration.rewrite]` rewrote them for listening.
use anyhow::{Result, anyhow, bail, ensure};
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
use vendetta_protocol::{Capability, services::SPEECH};

/// The most text one request may narrate.
pub(crate) const MAX_TEXT_CHARS: usize = 20_000;
/// The first piece is about a sentence, voiced in about a second; each later
/// one may grow four times longer and is still ready long before it is heard.
const FIRST_PIECE_CHARS: usize = 100;
const CACHE_ENTRIES: usize = 24;
/// Seconds of speech per character before any reading measured the voice.
const DEFAULT_PACE: f64 = 0.067;
/// The pace readings before set counts as this many characters of a new one.
const PACE_WEIGHT: f64 = 500.0;
/// How long a listening rewrite runs against the reply's prose; 0.96 to 1.11
/// on replies measured.
const REWRITE_RATIO: f64 = 1.05;

/// One piece of a reading: its audio, and how long it plays.
#[derive(Debug)]
pub(crate) struct Audio {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    pub seconds: f64,
}

/// A voice that reads aloud.
pub(crate) trait Voice: Send + Sync {
    /// Gets ready to read one reply.
    fn start(&self, stop: &AtomicBool) -> Result<Box<dyn Reading + '_>>;
}

/// One reply read aloud piece by piece, each continuing from those before it.
pub(crate) trait Reading {
    fn read(&mut self, piece: &str, stop: &AtomicBool) -> Result<Audio>;
}

/// The most audio one piece may return.
const MAX_AUDIO_BYTES: u64 = 16 * 1024 * 1024;

/// Which model rewrites replies for listening: a harness that answers one
/// prompt headless (`completes`), or a command that reads the instructions
/// and reply on stdin and prints the rewritten text.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RewriteSettings {
    /// The harness that rewrites, by id, such as `claude`; the default harness
    /// when neither it nor `command` is set.
    #[serde(default)]
    pub provider: Option<String>,
    /// The model the harness rewrites with; its own default when unset.
    pub model: Option<String>,
    /// Reasoning effort for the harness: `minimal`, `low`, `medium`, or `high`.
    #[serde(default = "default_effort")]
    pub effort: String,
    /// A command that rewrites instead of a harness: it reads the instructions and
    /// the reply on its input and prints the rewritten text.
    #[serde(default)]
    pub command: Vec<String>,
    /// The longest one rewrite may take, in seconds: 5 to 120.
    #[serde(default = "default_rewrite_timeout")]
    pub timeout_seconds: u64,
}

fn default_effort() -> String {
    "low".into()
}

fn default_rewrite_timeout() -> u64 {
    30
}

/// Instructions for the rewriting model; the reply follows.
const REWRITE_PROMPT: &str = "Rewrite the reply below so it sounds natural when read aloud by a text-to-speech voice. Keep every fact, decision, and question the listener needs, and numbers that matter, such as counts, versions, and times. Leave out markdown, tables, code, links, file names and paths, line numbers, commit hashes, and other identifiers; where one matters, describe it briefly in plain words. Never say that something was left out, or why, and never mention the reply itself, reading aloud, or where a link is. Use short spoken sentences. Do not greet, comment, or add anything that is not in the reply. Answer with the rewritten text only.\n\nReply:\n";

pub(crate) fn validate_rewrite(rewrite: &RewriteSettings) -> Result<()> {
    ensure!(
        rewrite.provider.is_none() || rewrite.command.is_empty(),
        "Set either a rewrite provider or a rewrite command"
    );
    if let Some(provider) = &rewrite.provider {
        ensure!(
            vendetta_protocol::ProviderId::valid(provider),
            "Invalid rewrite provider {provider:?}"
        );
    }
    ensure!(
        rewrite.command.is_empty()
            || (!rewrite.command[0].is_empty()
                && rewrite
                    .command
                    .iter()
                    .all(|argument| !argument.contains('\0'))),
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

/// What rewrites a reply: a configured command, or the command a harness
/// gives for each one through the worker.
enum Rewriter {
    Command(Vec<String>),
    Harness {
        control: PathBuf,
        id: String,
        effort: String,
        model: Option<String>,
    },
}

/// Turns a reply into text made for listening with a small model, read out
/// as the model writes it.
struct Rewrite {
    rewriter: Rewriter,
    timeout: Duration,
    directory: PathBuf,
}

/// A harness's `complete_command` answer: the command that rewrites, as
/// plain text on its standard output.
#[derive(Deserialize)]
struct CompleteCommand {
    argv: Vec<String>,
    #[serde(default)]
    env: Vec<String>,
    #[serde(default)]
    stdin: Option<String>,
}

/// A rewrite to start: its argv, environment, and standard input.
type Started = (Vec<String>, Vec<(String, String)>, String);

/// How long the worker may take to give a harness's command.
/// A harness plugin that is starting is waited for 10 s.
const COMMAND_TIME: Duration = Duration::from_secs(15);

impl Rewrite {
    fn new(settings: &RewriteSettings, rewriter: Rewriter, directory: PathBuf) -> Self {
        Self {
            rewriter,
            timeout: Duration::from_secs(settings.timeout_seconds),
            directory,
        }
    }

    /// The command for `input`: its argv, environment, and standard input.
    fn command(&self, input: String) -> Result<Started> {
        let Rewriter::Harness {
            control,
            id,
            effort,
            model,
        } = &self.rewriter
        else {
            let Rewriter::Command(argv) = &self.rewriter else {
                unreachable!()
            };
            return Ok((argv.clone(), Vec::new(), input));
        };
        let client = vendetta_protocol::Client::connect(control, "messaging")?;
        let answer = client.call_timeout(
            "harness_call",
            serde_json::json!({"harness": id, "request": {"method": "complete_command",
                "params": {"prompt": input, "effort": effort, "model": model}}}),
            COMMAND_TIME,
        );
        client.close();
        let command: CompleteCommand = serde_json::from_value(answer?)?;
        ensure!(!command.argv.is_empty(), "{id} gave no rewrite command");
        let env = command
            .env
            .iter()
            .filter_map(|assignment| assignment.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        Ok((command.argv, env, command.stdin.unwrap_or_default()))
    }

    fn start(&self, text: &str) -> Result<Stream> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        std::fs::create_dir_all(&self.directory)?;
        let (argv, env, input) =
            self.command(format!("{REWRITE_PROMPT}{}", without_links(text)))?;
        let mut command = Command::new(&argv[0]);
        command
            .args(&argv[1..])
            // An empty private folder: no project files or instructions to pick up.
            .current_dir(&self.directory)
            // Never an agent: discovery skips processes carrying this marker.
            .env(vendetta_protocol::INTERNAL_ENV, "1")
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command
            .spawn()
            .map_err(|_| anyhow!("The rewrite command could not start"))?;
        let mut stdin = child.stdin.take().expect("piped");
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
        let stdout = child.stdout.take().expect("piped");
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || read_rewrite(stdout, &sender));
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

fn read_rewrite(stdout: ChildStdout, sender: &mpsc::Sender<Output>) {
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
        if !line.is_empty() {
            let text = line;
            written += text.len();
            if written > MAX_TEXT || sender.send(Output::Text(text)).is_err() {
                return;
            }
        }
    }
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

/// Reads replies aloud with the configured voice, after the listening rewrite
/// when there is one, and keeps recent readings by the reply they read, so
/// neither runs twice for it.
pub(crate) struct Narrator {
    voice: Box<dyn Voice>,
    rewrite: Option<Rewrite>,
    /// The longest piece the voice reads, as the speech service declares it.
    piece_chars: usize,
    recent: Mutex<VecDeque<(String, Arc<Vec<Audio>>)>>,
    /// The voice's seconds per character, learned from earlier readings.
    pace: Mutex<f64>,
}

/// How long the speech service may take to say what it offers: for a
/// person, the worker waits a little for its link to the admin.
const OFFER_TIME: Duration = Duration::from_secs(20);
/// A reading's start and each piece: the voice's own request time and the link's.
const PIECE_TIME: Duration = Duration::from_secs(330);

/// A service call through the worker.
fn speech(
    client: &vendetta_protocol::Client,
    method: &str,
    args: serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value> {
    client.call_timeout(
        "service_call",
        serde_json::json!({"service": SPEECH, "method": method, "args": args}),
        timeout,
    )
}

/// The longest piece the speech service's voice reads, its declared
/// `narrate_piece` `max_chars`, while it offers a voice; none while no speech
/// plugin runs.
pub(crate) fn offered(control: &std::path::Path) -> Option<usize> {
    let client = vendetta_protocol::Client::connect(control, "messaging").ok()?;
    let offered = offered_by(&client);
    client.close();
    offered
}

/// [`offered`] on a connection already open.
pub(crate) fn offered_by(client: &vendetta_protocol::Client) -> Option<usize> {
    let offer = speech(client, "offer", serde_json::json!({}), OFFER_TIME).ok();
    let offer = offer.filter(|offer| offer["narration"] == true)?;
    offer["piece_chars"]
        .as_u64()
        .and_then(|chars| usize::try_from(chars).ok())
        .filter(|chars| *chars >= FIRST_PIECE_CHARS)
}

/// A narrator with the speech service's voice, after the rewrite when one is set.
pub(crate) fn narrator(
    control: &std::path::Path,
    directory: &std::path::Path,
    rewrite: Option<&RewriteSettings>,
    piece_chars: usize,
) -> Narrator {
    let rewrite = rewrite.and_then(|settings| {
        rewriter(control, settings)
            .map(|rewriter| Rewrite::new(settings, rewriter, directory.join("narration-rewrite")))
    });
    Narrator::new(
        Box::new(ServiceVoice {
            control: control.to_owned(),
        }),
        rewrite,
        piece_chars,
    )
}

/// What rewrites for `settings`: its command, else its harness, or the
/// worker's default, while the worker lists it as one that answers a prompt
/// headless (`completes`). Without one, replies are read as they are, said
/// once in the log.
fn rewriter(control: &std::path::Path, settings: &RewriteSettings) -> Option<Rewriter> {
    if !settings.command.is_empty() {
        return Some(Rewriter::Command(settings.command.clone()));
    }
    let known = vendetta_protocol::Client::connect(control, "messaging").and_then(|client| {
        let default = client.call("launch_options", serde_json::json!({}))?["default_provider"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let harnesses = client.harnesses()?;
        client.close();
        Ok((default, harnesses))
    });
    let chosen = match known {
        Ok((default, harnesses)) => choose(settings, &default, &harnesses),
        Err(error) => Err(format!(
            "the worker could not say which harness rewrites ({error:#})"
        )),
    };
    match chosen {
        Ok(id) => Some(Rewriter::Harness {
            control: control.to_owned(),
            id,
            effort: settings.effort.clone(),
            model: settings.model.clone(),
        }),
        Err(why) => {
            eprintln!("Narration reads replies as they are: {why}");
            None
        }
    }
}

/// The harness that rewrites for `settings`, `default` when it names none,
/// or why there is none.
fn choose(
    settings: &RewriteSettings,
    default: &str,
    harnesses: &vendetta_protocol::Harnesses,
) -> std::result::Result<String, String> {
    let id = settings.provider.as_deref().unwrap_or(default);
    match harnesses.get(id) {
        _ if id.is_empty() => Err("no harness is the default".into()),
        None => Err(format!("{id} is no harness the worker knows")),
        Some(harness) if !harness.has(Capability::Completes) => {
            Err(format!("{} answers no rewrite", harness.name))
        }
        Some(_) => Ok(id.to_owned()),
    }
}

/// Whether a narrator rewrites replies for listening.
impl Narrator {
    pub(crate) fn rewrites(&self) -> bool {
        self.rewrite.is_some()
    }
}

/// The speech service's voice: each reading on a connection of its own.
struct ServiceVoice {
    control: PathBuf,
}

impl Voice for ServiceVoice {
    fn start(&self, _stop: &AtomicBool) -> Result<Box<dyn Reading + '_>> {
        let client = vendetta_protocol::Client::connect(&self.control, "messaging")?;
        let started = speech(&client, "narrate_start", serde_json::json!({}), PIECE_TIME)?;
        let id = started["reading"]
            .as_str()
            .ok_or_else(|| anyhow!("The speech service started no reading"))?
            .to_owned();
        Ok(Box::new(ServiceReading { client, id }))
    }
}

struct ServiceReading {
    client: vendetta_protocol::Client,
    id: String,
}

impl Reading for ServiceReading {
    fn read(&mut self, piece: &str, stop: &AtomicBool) -> Result<Audio> {
        ensure!(!stop.load(Ordering::Acquire), "Reading aloud was cancelled");
        let read = speech(
            &self.client,
            "narrate_piece",
            serde_json::json!({"reading": self.id, "text": piece}),
            PIECE_TIME,
        )?;
        ensure!(
            read["mime"] == "audio/mpeg",
            "The voice returned audio of another kind"
        );
        use base64::Engine;
        let encoded = read["audio"].as_str().unwrap_or_default();
        ensure!(
            encoded.len() as u64 <= MAX_AUDIO_BYTES.div_ceil(3) * 4,
            "The voice returned too much audio"
        );
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| anyhow!("The voice returned audio that is not base64"))?;
        ensure!(!bytes.is_empty(), "The voice returned no audio");
        Ok(Audio {
            mime: "audio/mpeg",
            seconds: read["seconds"].as_f64().unwrap_or(0.0),
            bytes,
        })
    }
}

impl Drop for ServiceReading {
    fn drop(&mut self) {
        // The service forgets an idle reading on its own; this ends it sooner.
        let _ = speech(
            &self.client,
            "narrate_end",
            serde_json::json!({"reading": self.id}),
            Duration::from_secs(5),
        );
        self.client.close();
    }
}

impl Narrator {
    fn new(voice: Box<dyn Voice>, rewrite: Option<Rewrite>, piece_chars: usize) -> Self {
        Self {
            voice,
            rewrite,
            piece_chars,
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
        let mut script = Script::new(stream, prose, self.piece_chars);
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
    fn new(rewrite: Option<Stream>, prose: String, piece_chars: usize) -> Self {
        let mut script = Self {
            expected: (prose.chars().count() as f64 * REWRITE_RATIO) as usize,
            rewrite,
            pieces: Pieces::new(piece_chars),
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
        self.pieces = Pieces::new(self.pieces.most);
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
struct Pieces {
    /// The longest piece the voice reads.
    most: usize,
    /// Finished sentences not yet handed out.
    ready: String,
    ready_chars: usize,
    /// The sentence still being written.
    partial: String,
    given: u32,
}

impl Pieces {
    fn new(most: usize) -> Self {
        Self {
            most,
            ready: String::new(),
            ready_chars: 0,
            partial: String::new(),
            given: 0,
        }
    }

    fn target(&self) -> usize {
        FIRST_PIECE_CHARS
            .saturating_mul(4usize.saturating_pow(self.given))
            .min(self.most)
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
        if sentence.chars().count() > self.most {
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
        if self.ready_chars + length > self.most {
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

/// What a reply sounds like read aloud, as both apps read it.
pub(crate) use vendetta_kit::speakable::speakable;

#[cfg(test)]
mod tests;
