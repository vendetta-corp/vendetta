//! Reading agent replies aloud for the app through a configured voice service.
//! Each provider is an adapter behind [`Narrator`]; ElevenLabs is the first.
//! Credentials come from their source on every request and are never stored.
use anyhow::{Result, anyhow, ensure};
use muxscope_credentials::TokenSource;
use serde::Deserialize;
use std::{
    collections::VecDeque,
    io::Read,
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

/// The most text one request may narrate.
pub(crate) const MAX_TEXT_CHARS: usize = 20_000;
/// ElevenLabs accepts up to 5,000 characters per request with its multilingual model.
const CHUNK_CHARS: usize = 4_500;
const MAX_AUDIO_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOKEN_BYTES: usize = 4 * 1024;
const CACHE_ENTRIES: usize = 24;
const ENDPOINT: &str = "https://api.elevenlabs.io/v1/text-to-speech";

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
            _ => anyhow::bail!("Set either a rewrite provider or a rewrite command"),
        }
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

/// Turns a reply into text made for listening with a small model. Any failure
/// leaves the reply as it was, so reading aloud still works.
pub(crate) struct Rewritten<N> {
    inner: N,
    argv: Vec<String>,
    env: Environment,
    timeout: Duration,
    directory: std::path::PathBuf,
}

impl<N: Narrator> Rewritten<N> {
    fn new(inner: N, settings: &RewriteSettings, directory: std::path::PathBuf) -> Result<Self> {
        let (argv, env) = settings.argv()?;
        Ok(Self {
            inner,
            argv,
            env,
            timeout: Duration::from_secs(settings.timeout_seconds),
            directory,
        })
    }

    fn rewrite(&self, text: &str, stop: &AtomicBool) -> Result<String> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        const MAX_OUTPUT: u64 = 64 * 1024;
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
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
        let stdout = child.stdout.take().expect("piped");
        let reader = std::thread::spawn(move || {
            let mut output = String::new();
            let _ = stdout.take(MAX_OUTPUT).read_to_string(&mut output);
            output
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline || stop.load(std::sync::atomic::Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("The rewrite took too long");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let _ = writer.join();
        let output = reader.join().unwrap_or_default();
        ensure!(status.success(), "The rewrite command failed");
        let output = output.trim();
        ensure!(!output.is_empty(), "The rewrite was empty");
        Ok(output.to_owned())
    }
}

impl<N: Narrator> Narrator for Rewritten<N> {
    fn narrate(&self, text: &str, stop: &AtomicBool) -> Result<Audio> {
        let spoken = match self.rewrite(text, stop) {
            Ok(spoken) => spoken,
            Err(error) => {
                eprintln!("Listening rewrite skipped: {error}");
                text.to_owned()
            }
        };
        self.inner.narrate(&spoken, stop)
    }
}

#[derive(Debug)]
pub(crate) struct Audio {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// A voice service adapter.
pub(crate) trait Narrator: Send + Sync {
    fn narrate(&self, text: &str, stop: &AtomicBool) -> Result<Audio>;
}

/// The configured voice, behind the listening rewrite when there is one, and
/// a cache keyed by the original reply so neither runs twice for it.
pub(crate) fn create(
    settings: &Settings,
    directory: &std::path::Path,
) -> Result<Box<dyn Narrator>> {
    validate(settings)?;
    let voice = match settings.provider {
        Provider::ElevenLabs => ElevenLabs::new(settings, ENDPOINT),
    };
    Ok(match &settings.rewrite {
        Some(rewrite) => Box::new(Cached::new(Rewritten::new(
            voice,
            rewrite,
            directory.join("narration-rewrite"),
        )?)),
        None => Box::new(Cached::new(voice)),
    })
}

/// A narrated text, its audio type, and the audio.
type Recent = (String, &'static str, std::sync::Arc<Vec<u8>>);

/// Recent narrations by text, so replaying a reply costs nothing.
struct Cached<N> {
    inner: N,
    recent: Mutex<VecDeque<Recent>>,
}

impl<N: Narrator> Cached<N> {
    fn new(inner: N) -> Self {
        Self {
            inner,
            recent: Mutex::new(VecDeque::new()),
        }
    }
}

impl<N: Narrator> Narrator for Cached<N> {
    fn narrate(&self, text: &str, stop: &AtomicBool) -> Result<Audio> {
        let hit = self
            .recent
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|(cached, _, _)| cached == text)
            .map(|(_, mime, bytes)| (*mime, bytes.clone()));
        if let Some((mime, bytes)) = hit {
            return Ok(Audio {
                mime,
                bytes: bytes.to_vec(),
            });
        }
        let audio = self.inner.narrate(text, stop)?;
        let mut recent = self.recent.lock().unwrap_or_else(|p| p.into_inner());
        recent.push_back((
            text.to_owned(),
            audio.mime,
            std::sync::Arc::new(audio.bytes.clone()),
        ));
        while recent.len() > CACHE_ENTRIES {
            recent.pop_front();
        }
        Ok(audio)
    }
}

/// Splits text into request-sized pieces at sentence or line ends.
pub(crate) fn chunks(text: &str, limit: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    for sentence in text.split_inclusive(['.', '!', '?', '\n']) {
        if current.chars().count() + sentence.chars().count() > limit && !current.trim().is_empty()
        {
            pieces.push(std::mem::take(&mut current).trim().to_owned());
        }
        if sentence.chars().count() > limit {
            // One overlong sentence splits at spaces.
            for word in sentence.split_inclusive(' ') {
                if current.chars().count() + word.chars().count() > limit && !current.is_empty() {
                    pieces.push(std::mem::take(&mut current).trim().to_owned());
                }
                current.push_str(word);
            }
        } else {
            current.push_str(sentence);
        }
    }
    if !current.trim().is_empty() {
        pieces.push(current.trim().to_owned());
    }
    pieces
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

impl Narrator for ElevenLabs {
    fn narrate(&self, text: &str, stop: &AtomicBool) -> Result<Audio> {
        let text = text.trim();
        ensure!(!text.is_empty(), "Nothing to read aloud");
        ensure!(
            text.chars().count() <= MAX_TEXT_CHARS,
            "This reply is too long to read aloud"
        );
        let deadline = Instant::now() + Duration::from_secs(self.settings.timeout_seconds);
        let key = self
            .settings
            .token
            .load_with_limits(stop, deadline, MAX_TOKEN_BYTES)?;
        let mut key = ureq::http::HeaderValue::from_str(key.trim())
            .map_err(|_| anyhow!("The narration key is invalid"))?;
        key.set_sensitive(true);
        let url = format!(
            "{}/{}?output_format=mp3_44100_128",
            self.endpoint, self.settings.voice
        );
        let mut audio = Vec::new();
        // MP3 frames concatenate, so pieces play back as one recording.
        for piece in chunks(text, CHUNK_CHARS) {
            ensure!(Instant::now() < deadline, "Reading aloud took too long");
            let body = serde_json::json!({"text": piece, "model_id": self.settings.model});
            let mut response = self
                .agent
                .post(&url)
                .header("xi-api-key", key.clone())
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
            response
                .body_mut()
                .with_config()
                .limit(MAX_AUDIO_BYTES)
                .reader()
                .read_to_end(&mut audio)
                .map_err(|_| {
                    anyhow!("The voice service's audio could not be read within limits")
                })?;
            ensure!(
                audio.len() as u64 <= MAX_AUDIO_BYTES,
                "The narration is too large"
            );
        }
        Ok(Audio {
            mime: "audio/mpeg",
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

    /// Hands back what it was asked to read, to show what reached the voice.
    struct Echo;

    impl Narrator for Echo {
        fn narrate(&self, text: &str, _: &AtomicBool) -> Result<Audio> {
            Ok(Audio {
                mime: "text/plain",
                bytes: text.as_bytes().to_vec(),
            })
        }
    }

    fn rewriter(script: &str, timeout: u64) -> (tempfile::TempDir, Rewritten<Echo>) {
        let directory = tempfile::tempdir().unwrap();
        let settings = RewriteSettings {
            provider: None,
            model: None,
            effort: default_effort(),
            command: vec!["/bin/sh".into(), "-c".into(), script.into()],
            timeout_seconds: timeout,
        };
        let rewritten = Rewritten::new(Echo, &settings, directory.path().join("rewrite")).unwrap();
        (directory, rewritten)
    }

    #[test]
    fn replies_are_rewritten_for_listening_in_a_private_folder_never_as_agents() {
        let (directory, rewritten) = rewriter(
            "input=$(cat); case \"$input\" in *'Reply:'*'**Done**'*) ;; *) exit 3;; esac; \
             printf '%s' \"$MUXSCOPE_INTERNAL\" > marker; echo '  Done, spoken.  '",
            10,
        );
        let audio = rewritten
            .narrate("**Done**", &AtomicBool::new(false))
            .unwrap();
        assert_eq!(audio.bytes, b"Done, spoken.");
        let marker = directory.path().join("rewrite/marker");
        assert_eq!(std::fs::read_to_string(marker).unwrap(), "1");
    }

    #[test]
    fn a_failed_or_slow_rewrite_reads_the_reply_as_it_was() {
        let (_failed, failing) = rewriter("cat >/dev/null; exit 1", 10);
        assert_eq!(
            failing
                .narrate("As is.", &AtomicBool::new(false))
                .unwrap()
                .bytes,
            b"As is."
        );
        let (_slow, slow) = rewriter("sleep 30", 5);
        let started = Instant::now();
        let mut slow = slow;
        slow.timeout = Duration::from_millis(200);
        assert_eq!(
            slow.narrate("As is.", &AtomicBool::new(false))
                .unwrap()
                .bytes,
            b"As is."
        );
        assert!(started.elapsed() < Duration::from_secs(5));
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
        let mut both = preset(RewriteProvider::Claude, None);
        both.command = vec!["x".into()];
        assert!(both.argv().is_err());
    }

    #[test]
    fn long_text_splits_at_sentences_and_overlong_ones_at_words() {
        let text = "One. Two is longer! Three?";
        assert_eq!(chunks(text, 15), ["One.", "Two is longer!", "Three?"]);
        assert_eq!(chunks("a b c d e f", 4), ["a b", "c d", "e f"]);
        assert_eq!(chunks("Short.", 100), ["Short."]);
        assert!(chunks("  ", 10).is_empty());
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
    /// body, counts requests, and answers with fake MP3 bytes.
    fn service(status: u16) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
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
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let audio = format!("MP3[{}]", body["text"].as_str().unwrap());
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{audio}",
                    audio.len()
                )
                .unwrap();
            }
        });
        (format!("http://{address}/v1/text-to-speech"), count)
    }

    #[test]
    fn elevenlabs_narrates_each_piece_and_replays_from_cache() {
        let (endpoint, count) = service(200);
        let narrator = Cached::new(ElevenLabs::new(&settings("printf secret-key"), &endpoint));
        let stop = AtomicBool::new(false);
        let audio = narrator.narrate("Hello there.", &stop).unwrap();
        assert_eq!(audio.mime, "audio/mpeg");
        assert_eq!(audio.bytes, b"MP3[Hello there.]");
        narrator.narrate("Hello there.", &stop).unwrap();
        assert_eq!(
            count.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a replay is cached"
        );
        let long = format!("{}. {}.", "a".repeat(4_000), "b".repeat(4_000));
        let audio = ElevenLabs::new(&settings("printf secret-key"), &endpoint)
            .narrate(&long, &stop)
            .unwrap();
        assert!(audio.bytes.starts_with(b"MP3[aaa") && audio.bytes.ends_with(b"bb.]"));
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    #[test]
    fn refusals_report_status_without_the_key() {
        let (endpoint, _) = service(401);
        let error = ElevenLabs::new(&settings("printf secret-key"), &endpoint)
            .narrate("Hi.", &AtomicBool::new(false))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("401") && !error.contains("secret-key"),
            "{error}"
        );
    }
}
