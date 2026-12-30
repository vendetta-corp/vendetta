//! Harnesses: the agent programs Vendetta observes and launches, as data. A
//! harness declares itself ([`Declaration`]); clients read what the worker
//! made of the declarations ([`HarnessInfo`], kept in a [`Harnesses`] table)
//! and know no harness by name.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{borrow::Borrow, collections::BTreeMap, fmt, str::FromStr, sync::Arc};

/// A harness's id: `[a-z0-9-]{1,32}`. Cheap to clone; serde as a plain
/// string, refusing an invalid one.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProviderId(Arc<str>);

impl schemars::JsonSchema for ProviderId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ProviderId".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "string", "pattern": "^[a-z0-9-]{1,32}$"})
    }
}

impl ProviderId {
    pub const MAX_LEN: usize = 32;

    pub fn new(id: &str) -> Result<Self> {
        ensure!(
            Self::valid(id),
            "A harness id is 1 to 32 of a-z, 0-9, and -, not {id:?}"
        );
        Ok(Self(Arc::from(id)))
    }

    pub fn valid(id: &str) -> bool {
        (1..=Self::MAX_LEN).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProviderId {
    type Err = anyhow::Error;

    fn from_str(id: &str) -> Result<Self> {
        Self::new(id)
    }
}

impl std::ops::Deref for ProviderId {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for ProviderId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for ProviderId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq<str> for ProviderId {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ProviderId {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for ProviderId {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<ProviderId> for str {
    fn eq(&self, other: &ProviderId) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<ProviderId> for &str {
    fn eq(&self, other: &ProviderId) -> bool {
        *self == other.as_str()
    }
}

impl PartialEq<ProviderId> for String {
    fn eq(&self, other: &ProviderId) -> bool {
        self == other.as_str()
    }
}

impl Serialize for ProviderId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ProviderId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        Self::new(&id).map_err(serde::de::Error::custom)
    }
}

/// What a harness can do. Strings on the wire; a client keeps one it does
/// not know as `Other` and ignores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// Vendetta starts agents of it.
    Launch,
    /// Transcripts Vendetta can read, resolve, and resume exactly.
    Transcripts,
    /// The guarded native bridge accepts image input.
    NativeImages,
    /// A native extension or Mod answers questions and delivers images.
    NativeInteraction,
    /// A Mod runs inside it: it reports usage, subagent tool calls,
    /// approvals, and the fates of the prompts it took, and its helper is the
    /// native peer.
    ModBridge,
    /// The native bridge reports the agent's todos and slash commands.
    NativeReports,
    /// Takes a conversation's display name as a launch argument.
    NamesAtLaunch,
    /// Takes the id of its new conversation, a UUID, as a launch argument.
    SessionAtLaunch,
    /// Resumes an exact conversation from its transcript file.
    ResumesFromFile,
    /// `/new` from a chat resets its idle conversation in the same process.
    ResetsFromChat,
    /// `/queue` from a chat queues a prompt behind the running turn.
    QueuesPrompts,
    /// Interrupting its running turn sends the prompts waiting for it at
    /// once, as its next turn: the apps' Send now.
    DeliversNow,
    /// Its native questions take a free-text note beside the chosen options.
    QuestionNotes,
    /// A running agent's model and effort change through its own commands.
    ChangesModelLive,
    /// Launches with and resumes under a session capability profile.
    SessionProfiles,
    /// It reports its plan's usage limits.
    UsageLimits,
    /// It runs inside project sandboxes.
    Sandboxes,
    /// It answers one prompt headless, with no session: the app's listening
    /// rewrite runs it.
    Completes,
    /// It runs a voice call's model process: `talk_command` runs for
    /// the whole call and answers each turn as it comes.
    Talks,
    // What the worker reads; on the wire too, and clients ignore them.
    /// It runs as the Master: `master_command` gives the launcher.
    Master,
    /// Creates the transcript only after the first input.
    DefersBaseline,
    /// Its replies read from a time: `read_agent_messages` `since_start`
    /// reads on from the first owner input after the agent's process started.
    ReadsSinceStart,
    /// Atomically rewrites earlier transcript records during a live turn.
    RewritesTranscripts,
    /// Its conversations' titles come from their own metadata; a pane's comes
    /// first where the harness declares `titles_pane`.
    ConversationTitles,
    /// Those titles are kept in a title index, apart from the transcript.
    IndexTitles,
    /// It titles its pane with the conversation's name.
    TitlesPane,
    /// Its extension or Mod adds the owner's workflows (`agent_instructions`)
    /// to each root session's system prompt; otherwise the first prompt
    /// carries them.
    SystemInstructions,
    /// It takes the owner's workflows as a launch argument, at start and at
    /// each resume, rather than ahead of its first prompt.
    LaunchInstructions,
    /// The transcript header holds the working directory a conversation resumes in.
    TranscriptCwd,
    /// A conversation of its goes on in another folder, and at another of the owner's workers
    /// from the files `session_files` names.
    Moves,
    /// It may write a final answer again; the record's identity dedupes it.
    RepeatsFinals,
    /// Idle, it appends untimed bookkeeping records that are not activity.
    IdleBookkeeping,
    /// Its agents' status comes from the transcript each holds open, which
    /// the worker finds by `open_transcript_prefix` and the harness watches.
    TranscriptStatus,
    /// Its permission prompts and interrupts show only on its screen: a quiet
    /// running agent's pane is read, and reads as input while a prompt
    /// shows, or idle while the harness reads it waiting at its prompt.
    ScreenPrompts,
    /// Its first status record comes with its first prompt: until one, its
    /// process reads idle, ready for a prompt.
    IdleUntilRecorded,
    /// It reads off its terminal's cells what has the keys there.
    TerminalHolds,
    /// A message goes to it under the id the message log has it by, and its bridge or its own
    /// record says which record that became.
    NamesMessages,
    /// A message is typed to it, and its record names none: the message log ties the two by their
    /// words, order and time, and leaves both where more than one could be meant.
    MatchesMessages,
    /// Its bridge answers a send with the id it holds the message by, says by that what became of
    /// it, gives it back, and runs one given again under one id once: messages are saved before
    /// they are given. Needs `names_messages`.
    SavesMessages,
    /// Vendetta's plugin in it writes the transcripts, as its own store is private to it: a
    /// conversation the plugin never saw has none and goes on all the same, a process without the
    /// plugin has no conversation, and no copy of them goes to the coordinator.
    PluginTranscripts,
    /// One whose state stays unknown, though its bridge had reported, is restarted once nothing
    /// is open: its records name its background work, and its prompt is read off the screen.
    RestartsUnknown,
    /// It also runs without a terminal: its plugin's program keeps such an agent
    /// (`vendetta-harness-ID keep -- COMMAND`), which `placement: "headless"` starts.
    Headless,
    /// One this build does not know.
    #[serde(other)]
    Other,
}

impl Capability {
    /// Whether an agent without a terminal has it whatever its harness does in one: all goes
    /// through its keeper, and there is no screen to read. `None`: as its harness says.
    pub fn kept(self) -> Option<bool> {
        match self {
            Self::NativeInteraction
            | Self::ModBridge
            | Self::NativeReports
            | Self::DeliversNow
            | Self::ChangesModelLive
            | Self::NamesMessages
            | Self::SavesMessages => Some(true),
            // A picture is a file its prompt names, which its keeper may send as the picture.
            Self::NativeImages
            | Self::TranscriptStatus
            | Self::ScreenPrompts
            | Self::IdleUntilRecorded
            | Self::TerminalHolds
            | Self::MatchesMessages => Some(false),
            _ => None,
        }
    }
}

/// How a harness looks: the terminal form, and its logo for the apps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HarnessIcon {
    /// A Nerd Font glyph for terminals.
    pub glyph: String,
    /// What terminals without Nerd Fonts show.
    pub fallback: String,
    /// `#rrggbb`, the terminal tint.
    pub color: String,
    /// The glyph reads better two columns wide, where a terminal draws images.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub large_glyph: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<Logo>,
}

/// A harness's logo as SVG text: a square, static mark of at most
/// [`Logo::MAX_BYTES`] a variant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Logo {
    /// The mark on a light background.
    pub svg: String,
    /// The mark on a dark background, when the brand has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_dark: Option<String>,
}

impl Logo {
    pub const MAX_BYTES: usize = 32 * 1024;
}

/// What a harness says of itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Declaration {
    pub id: ProviderId,
    /// The one label every surface shows.
    pub name: String,
    pub icon: HarnessIcon,
    pub capabilities: Vec<Capability>,
    pub detect: Detect,
    /// The efforts a launch takes, lowest first; empty for none.
    #[serde(default)]
    pub efforts: Vec<String>,
    /// The one-letter names of the flags a launch gives a model or an effort
    /// with, each by its long one: `{"--model": "-m"}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub short_flags: BTreeMap<String, String>,
    /// The tools a session profile may name, when it checks them; empty
    /// takes any.
    #[serde(default)]
    pub profile_tools: Vec<String>,
    #[serde(default)]
    pub refusals: Refusals,
    /// What an agent's status reads as coming from once its own records
    /// speak: one word, such as `hook`, `extension`, or `plugin`.
    #[serde(default = "hook")]
    pub status_source: String,
    /// How its live transcript is named among an agent's open files: the
    /// start of its name, or `FOLDER/START` for one in a folder `FOLDER`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_transcript_prefix: Option<String>,
    /// How its pane's title reads as the agent's.
    #[serde(default)]
    pub pane_title: PaneTitle,
    /// The providers whose logins it runs on, each its own or the
    /// coordinator's (#370).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logins: Vec<LoginProvider>,
}

pub use vendetta_app_wire::LoginProvider;

fn hook() -> String {
    "hook".into()
}

/// How a pane's terminal title becomes an agent's title: the steps that
/// take off what the harness adds, in order, each trimming after it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PaneTitle {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<TitleStep>,
    /// Titles that are no title, besides an empty one, the project, and the
    /// working directory's name: the conversation's own title replaces them.
    /// None: a pane title never gives way to the conversation's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generic: Option<Vec<String>>,
    /// A title the steps leave empty stays the terminal's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub empty_keeps_terminal: bool,
    /// What the title says in place of its spinner while a question waits
    /// for the owner; a permission is answered once it goes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asking: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum TitleStep {
    /// The first of these the title starts with, taken off once.
    Prefix { any: Vec<String> },
    /// A leading character of `chars`, followed by a space when `space`;
    /// again and again when `repeat`.
    Leading {
        chars: String,
        space: bool,
        repeat: bool,
    },
    /// Whitespace and braille spinner frames (U+2800–U+28FF) at the start.
    Spinner,
}

impl TitleStep {
    fn apply<'t>(&self, title: &'t str) -> &'t str {
        match self {
            Self::Prefix { any } => any
                .iter()
                .find_map(|prefix| title.strip_prefix(prefix.as_str()))
                .unwrap_or(title),
            Self::Leading {
                chars,
                space,
                repeat,
            } => {
                let mut title = title;
                while let Some(rest) =
                    title
                        .strip_prefix(|c: char| chars.contains(c))
                        .and_then(|rest| {
                            if *space {
                                rest.strip_prefix(' ')
                            } else {
                                Some(rest)
                            }
                        })
                {
                    title = rest.trim_start();
                    if !repeat {
                        break;
                    }
                }
                title
            }
            Self::Spinner => title.trim_start_matches(|c: char| {
                c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c)
            }),
        }
    }
}

impl PaneTitle {
    /// `terminal`, a pane's title, without what the harness adds.
    pub fn stripped<'t>(&self, terminal: &'t str) -> &'t str {
        self.steps
            .iter()
            .fold(terminal.trim(), |title, step| step.apply(title).trim())
    }

    /// Whether `terminal` says a turn works and asks nothing.
    pub fn working(&self, terminal: &str) -> bool {
        let frame = |c: char| ('\u{2800}'..='\u{28ff}').contains(&c);
        !self.asking.is_empty() && terminal.trim_start().starts_with(frame)
    }

    /// Whether `terminal` says a question waits for the owner.
    pub fn asks(&self, terminal: &str) -> bool {
        self.asking.iter().any(|asking| terminal.contains(asking))
    }

    /// The agent's title from its pane's `terminal` title, the
    /// conversation's own title, and the pane's project and working directory.
    pub fn apply(
        &self,
        terminal: &str,
        conversation: Option<&str>,
        project: &str,
        cwd: &str,
    ) -> String {
        let title = self.stripped(terminal);
        if title.is_empty() && self.empty_keeps_terminal {
            return terminal.trim().to_owned();
        }
        if let Some(generic) = &self.generic {
            let directory = std::path::Path::new(cwd)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let no_title = title.is_empty()
                || [project, directory]
                    .into_iter()
                    .chain(generic.iter().map(String::as_str))
                    .any(|name| title.eq_ignore_ascii_case(name));
            if no_title {
                return conversation
                    .filter(|conversation| !conversation.is_empty())
                    .unwrap_or(title)
                    .to_owned();
            }
        }
        title.to_owned()
    }
}

impl Declaration {
    pub fn has(&self, capability: Capability) -> bool {
        self.capabilities.contains(&capability)
    }
}

/// How the worker tells a harness's processes from the rest, on every scan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Detect {
    /// Executable names (`/proc/PID/comm`) that are this harness.
    #[serde(default)]
    pub names: Vec<String>,
    /// Those of `names` another program has too, each with a folder: only a
    /// process started by a path through a folder so named is this harness.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folders: BTreeMap<String, String>,
    /// Scripts a runtime runs that are this harness.
    #[serde(default)]
    pub scripts: Vec<Script>,
    /// Modules `python -m` runs that are this harness.
    #[serde(default)]
    pub python_modules: Vec<String>,
    /// Its executable's processes that are services, not agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub services: Option<Services>,
    /// Its services run its agents' conversations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_server: Option<SharedServer>,
}

/// A harness whose terminals may be clients of one of its `services`, which
/// runs their conversations, hooks and tools; it says which each shows
/// (`clients`), unless each terminal records its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharedServer {
    /// The environment variable a conversation's tools run with, its id.
    pub session_variable: String,
    /// Each terminal says which conversation it shows in its own process's
    /// status record: the harness is never asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recorded: bool,
}

/// A script a runtime runs: the runtime's family, the script's file name,
/// and when given, the end of its path, so a common name like `cli.js` is
/// only this harness's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Script {
    pub runtime: Runtime,
    pub basename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
}

/// A family of script runtimes, by executable name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    /// `node`, `nodejs`, `bun`, or a Node worker thread (`MainThread`): the
    /// script is the first argument.
    Node,
    /// `python` or `pythonN[.N]`: the script is the first argument after
    /// interpreter switches.
    Python,
}

impl Runtime {
    /// The family an executable named `name` belongs to.
    pub fn of(name: &str) -> Option<Self> {
        if matches!(name, "node" | "nodejs" | "bun" | "MainThread") {
            return Some(Self::Node);
        }
        let version = name.strip_prefix("python")?;
        (version.is_empty() || version.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .then_some(Self::Python)
    }
}

/// Service processes that share an agent's executable, told apart by the
/// command line's first positional argument; later arguments, which may be a
/// prompt, are never searched.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Services {
    /// First positional arguments that start a service.
    #[serde(default)]
    pub commands: Vec<String>,
    /// A first argument starting with one of these is a service.
    #[serde(default)]
    pub prefixes: Vec<String>,
    /// Arguments after which nothing is a service, such as `--` or `--help`.
    #[serde(default)]
    pub ends: Vec<String>,
    /// Options whose value is always the next argument.
    #[serde(default)]
    pub value_options: Vec<String>,
    /// Long options that take no value. Any other long option, and each of
    /// `optional_values`, takes the next argument as its value unless it
    /// starts with `-`; `--name=value` takes none.
    #[serde(default)]
    pub switches: Vec<String>,
    /// Short options that take the next argument unless it starts with `-`.
    #[serde(default)]
    pub optional_values: Vec<String>,
}

/// What a harness refuses, worded for the owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Refusals {
    /// Why a chat's `/new` cannot start a new conversation of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<String>,
    /// Why a launch cannot name a model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// A harness's look as clients get it: the logo by hash, which
/// `harness_logo` serves.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct IconRef {
    pub glyph: String,
    pub fallback: String,
    pub color: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub large_glyph: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<LogoRef>,
}

/// A logo's variants, each the hex SHA-256 of its SVG text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogoRef {
    pub hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark: Option<String>,
}

/// A logo variant's form: the SVG itself, or a 96×96 PNG of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LogoFormat {
    Svg,
    Png,
}

/// A harness as clients know it: `harnesses {}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HarnessInfo {
    pub id: ProviderId,
    pub name: String,
    pub icon: IconRef,
    pub capabilities: Vec<Capability>,
    #[serde(default)]
    pub efforts: Vec<String>,
    /// It has `launch`, and the worker's config launches it.
    #[serde(default)]
    pub launchable: bool,
    /// Its harness is up.
    #[serde(default)]
    pub running: bool,
    /// Why a chat's `/new` cannot start a new conversation of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_refusal: Option<String>,
}

impl HarnessInfo {
    pub fn has(&self, capability: Capability) -> bool {
        self.capabilities.contains(&capability)
    }

    /// It as the apps and their kit read it: capabilities as strings, those
    /// of another build left out, and no logo.
    pub fn wire(&self) -> vendetta_app_wire::Harness {
        vendetta_app_wire::Harness {
            id: self.id.to_string(),
            name: self.name.clone(),
            logo: None,
            capabilities: self
                .capabilities
                .iter()
                .filter_map(|capability| {
                    serde_json::to_value(capability)
                        .ok()?
                        .as_str()
                        .map(str::to_owned)
                })
                .filter(|capability| capability != "other")
                .collect(),
            efforts: self.efforts.clone(),
            launchable: self.launchable,
            running: self.running,
        }
    }
}

/// The harnesses a client knows, in the worker's order. An id it does not
/// know has no capability and shows as itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct Harnesses(Vec<HarnessInfo>);

impl Harnesses {
    pub fn new(harnesses: Vec<HarnessInfo>) -> Self {
        Self(harnesses)
    }

    pub fn get(&self, id: &str) -> Option<&HarnessInfo> {
        self.0.iter().find(|harness| harness.id == id)
    }

    /// `false` for an id it does not know.
    pub fn has(&self, id: &str, capability: Capability) -> bool {
        self.get(id).is_some_and(|harness| harness.has(capability))
    }

    /// The same of one agent, which may do more or less without a terminal.
    pub fn can(&self, id: &str, headless: bool, capability: Capability) -> bool {
        let kept = capability.kept().filter(|_| headless);
        kept.unwrap_or_else(|| self.has(id, capability))
    }

    /// The declared name; else the id itself; "Agent" for none.
    pub fn name(&self, id: &str) -> String {
        match self.get(id) {
            Some(harness) => harness.name.clone(),
            None if id.is_empty() => "Agent".to_owned(),
            None => id.to_owned(),
        }
    }

    /// The harnesses new agents can run, in order.
    pub fn launchable(&self) -> impl Iterator<Item = &HarnessInfo> {
        self.0.iter().filter(|harness| harness.launchable)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, HarnessInfo> {
        self.0.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

impl<'a> IntoIterator for &'a Harnesses {
    type Item = &'a HarnessInfo;
    type IntoIter = std::slice::Iter<'a, HarnessInfo>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// A client reads each harness leniently: one it cannot read, from a worker
/// of another build, is left out.
impl<'de> Deserialize<'de> for Harnesses {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries = Vec::<serde_json::Value>::deserialize(deserializer)?;
        Ok(Self(
            entries
                .into_iter()
                .filter_map(|entry| serde_json::from_value(entry).ok())
                .collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn info(id: &str, name: &str, capabilities: &[Capability], launchable: bool) -> HarnessInfo {
        HarnessInfo {
            id: ProviderId::new(id).unwrap(),
            name: name.into(),
            icon: IconRef {
                glyph: "\u{f121}".into(),
                fallback: name.into(),
                color: "#89b4fa".into(),
                large_glyph: false,
                logo: None,
            },
            capabilities: capabilities.to_vec(),
            efforts: Vec::new(),
            launchable,
            running: true,
            reset_refusal: None,
        }
    }

    #[test]
    fn ids_are_short_lowercase_words() {
        for id in ["a", "harness-1", &"x".repeat(32)] {
            let parsed = ProviderId::new(id).unwrap();
            assert_eq!(parsed, id);
            assert_eq!(serde_json::to_value(&parsed).unwrap(), json!(id));
            assert_eq!(
                serde_json::from_value::<ProviderId>(json!(id)).unwrap(),
                parsed
            );
        }
        for id in ["", "Upper", "under_score", "space d", &"x".repeat(33), "ü"] {
            assert!(ProviderId::new(id).is_err(), "{id:?}");
            assert!(serde_json::from_value::<ProviderId>(json!(id)).is_err());
        }
    }

    #[test]
    fn unknown_capabilities_are_kept_as_other() {
        let read: Vec<Capability> =
            serde_json::from_value(json!(["launch", "teleports", "usage_limits"])).unwrap();
        assert_eq!(
            read,
            [
                Capability::Launch,
                Capability::Other,
                Capability::UsageLimits
            ]
        );
        assert_eq!(
            serde_json::to_value(Capability::ModBridge).unwrap(),
            json!("mod_bridge")
        );
    }

    #[test]
    fn an_unknown_id_has_nothing_and_shows_as_itself() {
        let harnesses = Harnesses::new(vec![
            info("alpha", "Alpha", &[Capability::Launch], true),
            info("beta", "Beta", &[Capability::Transcripts], false),
        ]);
        assert_eq!(harnesses.name("alpha"), "Alpha");
        assert_eq!(harnesses.name("zeta"), "zeta");
        assert_eq!(harnesses.name(""), "Agent");
        assert!(harnesses.has("alpha", Capability::Launch));
        assert!(!harnesses.has("beta", Capability::Launch));
        assert!(!harnesses.has("zeta", Capability::Launch));
        assert!(harnesses.get("zeta").is_none());
        let launchable: Vec<_> = harnesses.launchable().map(|h| h.id.as_str()).collect();
        assert_eq!(launchable, ["alpha"]);
    }

    #[test]
    fn a_list_drops_entries_it_cannot_read() {
        let harnesses: Harnesses = serde_json::from_value(json!([
            {"id": "alpha", "name": "Alpha",
             "icon": {"glyph": "A", "fallback": "Alpha", "color": "#000000",
                      "logo": {"hash": "ab"}},
             "capabilities": ["launch", "future"], "efforts": ["low"],
             "launchable": true, "running": true, "reset_refusal": "No"},
            {"id": "Not An Id", "name": "Bad", "icon": {"glyph": "", "fallback": "", "color": ""},
             "capabilities": []},
            {"id": "gamma"}
        ]))
        .unwrap();
        assert_eq!(harnesses.len(), 1);
        let alpha = harnesses.get("alpha").unwrap();
        assert_eq!(alpha.capabilities, [Capability::Launch, Capability::Other]);
        assert_eq!(alpha.reset_refusal.as_deref(), Some("No"));
        assert_eq!(alpha.icon.logo.as_ref().unwrap().hash, "ab");
    }

    #[test]
    fn harness_info_round_trips() {
        let mut harness = info("alpha", "Alpha", &[Capability::Launch], true);
        harness.icon.logo = Some(LogoRef {
            hash: "00".into(),
            dark: Some("11".into()),
        });
        let value = serde_json::to_value(&harness).unwrap();
        assert_eq!(
            value,
            json!({"id": "alpha", "name": "Alpha",
                   "icon": {"glyph": "\u{f121}", "fallback": "Alpha", "color": "#89b4fa",
                            "logo": {"hash": "00", "dark": "11"}},
                   "capabilities": ["launch"], "efforts": [], "launchable": true,
                   "running": true})
        );
        assert_eq!(
            serde_json::from_value::<HarnessInfo>(value).unwrap(),
            harness
        );
    }

    #[test]
    fn a_large_glyph_is_sent_only_when_declared() {
        let mut icon = info("x", "X", &[], false).icon;
        assert!(
            serde_json::to_value(&icon)
                .unwrap()
                .get("large_glyph")
                .is_none()
        );
        icon.large_glyph = true;
        let sent = serde_json::to_value(&icon).unwrap();
        assert_eq!(sent["large_glyph"], true);
        assert_eq!(serde_json::from_value::<IconRef>(sent).unwrap(), icon);
        let plain: IconRef =
            serde_json::from_value(json!({"glyph": "g", "fallback": "G", "color": "#000000"}))
                .unwrap();
        assert!(!plain.large_glyph);
    }
}

/// A dialog open in the harness's terminal that its bridge did not raise
/// (its own confirmations, an MCP server's request), as the bridge read it:
/// what it asks, the choices it offers when it can tell, and how its terminal
/// takes an answer, when the owner can give one from an app.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Dialog {
    pub id: String,
    #[serde(default)]
    pub header: Option<String>,
    #[serde(default)]
    pub question: Option<String>,
    #[serde(default)]
    pub options: Vec<DialogOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<DialogAnswer>,
    /// The harness said it asks, though the bridge read no question or
    /// header: without it such a dialog is only known to hold the prompt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asks: bool,
}

/// How a dialog's terminal takes an answer, as keys typed into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DialogAnswer {
    /// A digit picks the option it numbers: Claude's own confirmations.
    Pick,
    /// An MCP server's form with no fields: Accept, then Decline.
    Confirm,
    /// An MCP server's form of one choice field: its values, then Decline.
    Choice { values: usize },
    /// An MCP server's form of one text field: Decline, or the text typed.
    Text,
    /// An MCP server's form of one checkbox: Accept, which ticks it first
    /// unless it shows `ticked`, then Decline.
    Check { ticked: bool },
    /// Read off the terminal's screen, the bridge having told only that a
    /// dialog holds the keys: its `picks` numbered options, each its digit,
    /// then Esc, then leaving it open, which types nothing. `panel`: a view
    /// that only shows, which the owner's next message closes with Esc.
    /// `words`: it takes an answer in the owner's own words too, one line.
    Screen {
        picks: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        panel: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        words: bool,
    },
}

/// One key typed into a dialog's terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogKey {
    /// One character, a digit.
    Char(char),
    Enter,
    Down,
    Right,
    Space,
    /// Text typed into a field, one line.
    Text(String),
    Escape,
}

/// What the owner answered: an option by its index, or the text a field takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogChoice {
    Option(usize),
    Text(String),
}

/// The most text a dialog's field takes from an app.
pub const MAX_DIALOG_TEXT: usize = 2000;
/// The most options read off a screen that an app offers: each has a digit.
pub const MAX_DIALOG_PICKS: usize = 9;
/// The most a label read off a screen says, in characters, as a question's.
const MAX_SCREEN_LABEL: usize = 128;
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct DialogOption {
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
}
impl Dialog {
    pub fn validate(&self) -> Result<()> {
        let text = |text: &str, chars: usize| {
            text.chars().count() <= chars && !text.chars().any(|c| c.is_control() && c != '\n')
        };
        ensure!(
            self.id.len() == 32
                && self
                    .id
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "Invalid dialog id"
        );
        ensure!(
            self.header
                .as_deref()
                .is_none_or(|h| text(h, 128) && !h.contains('\n'))
                && self.question.as_deref().is_none_or(|q| text(q, 2000))
                && self.options.len() <= MAX_DIALOG_PICKS + 2
                && self.options.iter().all(|option| {
                    !option.label.is_empty()
                        && text(&option.label, 200)
                        && !option.label.contains('\n')
                        && option.description.as_deref().is_none_or(|d| text(d, 500))
                }),
            "Invalid dialog"
        );
        let options = self.options.len();
        ensure!(
            match self.answer {
                None => true,
                Some(DialogAnswer::Pick) => (1..=8).contains(&options),
                Some(DialogAnswer::Confirm | DialogAnswer::Check { .. }) => options == 2,
                Some(DialogAnswer::Choice { values }) =>
                    (1..=7).contains(&values) && options == values + 1,
                Some(DialogAnswer::Text) => options == 1,
                Some(DialogAnswer::Screen { picks, .. }) =>
                    picks <= MAX_DIALOG_PICKS && options == picks + 2,
            },
            "Invalid dialog answer"
        );
        Ok(())
    }
    /// Whether the dialog's field takes typed text.
    pub fn takes_text(&self) -> bool {
        matches!(
            self.answer,
            Some(DialogAnswer::Text | DialogAnswer::Screen { words: true, .. })
        )
    }
    /// The keys that give `choice` as this dialog's answer in its terminal,
    /// as Claude Code draws it; an error for one it does not take. None for
    /// a screen's last option, leaving it open.
    pub fn keys(&self, choice: &DialogChoice) -> Result<Vec<DialogKey>> {
        use DialogKey::*;
        let answer = self
            .answer
            .context("This dialog is answered only in its terminal")?;
        let decline = vec![Down, Down, Enter];
        let keys = match (answer, choice) {
            (DialogAnswer::Pick, DialogChoice::Option(index)) if *index < self.options.len() => {
                vec![Char(char::from(b'1' + *index as u8))]
            }
            (DialogAnswer::Confirm, DialogChoice::Option(0)) => vec![Enter],
            (DialogAnswer::Confirm, DialogChoice::Option(1)) => vec![Down, Enter],
            (DialogAnswer::Choice { values }, DialogChoice::Option(index)) if *index < values => {
                let mut keys = vec![Right];
                keys.extend(std::iter::repeat_n(Down, *index));
                keys.extend([Enter, Enter]);
                keys
            }
            (DialogAnswer::Choice { values }, DialogChoice::Option(index)) if *index == values => {
                decline
            }
            (DialogAnswer::Text, DialogChoice::Option(0)) => decline,
            (DialogAnswer::Check { ticked }, DialogChoice::Option(0)) => {
                let tick = if ticked { None } else { Some(Space) };
                tick.into_iter().chain([Enter, Enter]).collect()
            }
            (DialogAnswer::Check { .. }, DialogChoice::Option(1)) => decline,
            (DialogAnswer::Screen { picks, .. }, DialogChoice::Option(index)) if *index < picks => {
                vec![Char(char::from(b'1' + *index as u8))]
            }
            (DialogAnswer::Screen { picks, .. }, DialogChoice::Option(index))
                if *index == picks =>
            {
                vec![Escape]
            }
            (DialogAnswer::Screen { picks, .. }, DialogChoice::Option(index))
                if *index == picks + 1 =>
            {
                Vec::new()
            }
            (DialogAnswer::Text, DialogChoice::Text(text)) => {
                ensure!(
                    !text.trim().is_empty()
                        && text.chars().count() <= MAX_DIALOG_TEXT
                        && !text.chars().any(char::is_control),
                    "This field takes one line of text"
                );
                // Claude's form moves to its Accept first.
                vec![Text(text.clone()), Enter, Enter]
            }
            (DialogAnswer::Screen { words: true, .. }, DialogChoice::Text(text)) => {
                ensure!(
                    !text.trim().is_empty()
                        && text.len() <= crate::questions::MAX_ANSWER_TEXT
                        && !text.chars().any(|c| c.is_control() && !"\n\t".contains(c)),
                    "This field takes text of up to 16 KiB"
                );
                vec![Text(text.clone()), Enter]
            }
            _ => bail!("This dialog does not take that answer"),
        };
        Ok(keys)
    }
    /// The dialog as the owner reads it in a chat: what the harness `name`
    /// asks in its terminal, and each choice. One only known to hold the
    /// prompt, as a panel someone opened does too, is never said to ask.
    pub fn text(&self, name: &str) -> String {
        let mut text = match (&self.question, &self.header) {
            (Some(question), _) => format!("{name} is asking in its terminal: {question}"),
            (None, Some(header)) => format!("{name} is asking in its terminal ({header})."),
            (None, None) if self.asks => format!("{name} is asking in its terminal."),
            (None, None) => {
                return format!(
                    "Something open in {name}'s terminal holds its prompt.\nClose it there; the chat takes messages again once it is closed."
                );
            }
        };
        for option in &self.options {
            text.push_str(&format!("\n• {}", option.label));
            if let Some(description) = option.description.as_deref().filter(|d| !d.is_empty()) {
                text.push_str(&format!(": {description}"));
            }
        }
        text.push_str("\nAnswer it there; the chat takes messages again once it is answered.");
        text
    }
    /// What the chat reads in place of `text` once the dialog has closed.
    pub fn closed_text(name: &str) -> String {
        format!("What was open in {name}'s terminal has closed.")
    }
    /// What the chat reads in place of `text` once a later message, a card or
    /// a notice, tells what the terminal shows.
    pub fn moved_text(name: &str) -> String {
        format!("See the newer message below for what {name}'s terminal shows.")
    }
    /// What the chat reads in place of `text` once the screen shows a view
    /// that only shows (`is_panel`), which gets no card.
    pub fn panel_text(name: &str) -> String {
        format!("{name}'s terminal showed a view that asks nothing. Your next message closes it.")
    }
    /// Whether it is a view that only shows, which the owner's next message
    /// closes: no card, no notice.
    pub fn is_panel(&self) -> bool {
        matches!(self.answer, Some(DialogAnswer::Screen { panel: true, .. }))
    }
    /// Whether `choice` closes the dialog, answering nothing.
    pub fn cancels(&self, choice: &DialogChoice) -> bool {
        matches!((self.answer, choice), (Some(DialogAnswer::Screen { picks, .. }), DialogChoice::Option(index)) if *index == picks)
    }
    /// Whether `choice` leaves the dialog open, typing nothing.
    pub fn leaves(&self, choice: &DialogChoice) -> bool {
        matches!((self.answer, choice), (Some(DialogAnswer::Screen { picks, .. }), DialogChoice::Option(index)) if *index == picks + 1)
    }
}

/// The labels of a dialog read off the screen after its numbered options.
pub const DIALOG_ESCAPE: &str = "Dismiss (Esc)";
pub const DIALOG_CANCEL: &str = "Cancel (Esc)";
pub const DIALOG_LEAVE: &str = "Leave it";

/// What holds a harness's terminal instead of its prompt, read off its
/// screen: the bridge can tell only that something does.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Blocker {
    /// A view that only shows (MCP servers, settings, help): Esc closes it,
    /// changing nothing. `name` is the command that opens it (`/mcp`), or
    /// its title.
    Panel { name: String },
    /// A dialog of numbered options, each picked by its digit.
    Choice {
        #[serde(default)]
        question: Option<String>,
        options: Vec<DialogOption>,
        /// The option its keys act on, where its harness can tell: a digit
        /// may only move there, for Enter to pick it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<usize>,
        /// The one that takes the owner's own words: Enter there opens a
        /// field for them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        words: Option<usize>,
    },
    /// A field that takes one line, or, under options, the owner's own words.
    Field {
        #[serde(default)]
        question: Option<String>,
        text: FieldText,
        /// Why its harness did not take what it holds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Anything else: the text the screen shows.
    Unknown { text: String },
    /// The same, which `key` closes: Esc does something else there.
    Pager { text: String, key: char },
}

/// What a dialog's field holds, against the text asked about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldText {
    Empty,
    /// All of that text, and nothing else.
    Same,
    Other,
}

/// A panel as a sentence names it: `/mcp's panel`, `the Settings panel`.
fn panel(name: &str) -> String {
    if name.starts_with('/') {
        format!("{name}'s panel")
    } else {
        format!("the {name} panel")
    }
}

impl Blocker {
    /// The one line a chat reads once the panel is closed for its message.
    pub fn closed_line(name: &str) -> String {
        format!("Closed {} in the terminal.", panel(name))
    }
    /// The dialog `dialog` as the owner answers it from a chat, filled in from
    /// what the screen shows: its numbered options, then Esc and leaving it.
    pub fn fill(&self, mut dialog: Dialog) -> Dialog {
        let clip = |text: &str, limit: usize| -> String {
            let chars: Vec<char> = text.chars().collect();
            if chars.len() <= limit {
                text.to_owned()
            } else {
                chars[..limit - 1].iter().collect::<String>() + "\u{2026}"
            }
        };
        let (question, mut options, escape) = match self {
            Blocker::Choice {
                question, options, ..
            } if (1..=MAX_DIALOG_PICKS).contains(&options.len()) => (
                question.clone().or(dialog.question.take()),
                options.clone(),
                DIALOG_CANCEL.to_owned(),
            ),
            Blocker::Choice { .. } => return dialog,
            Blocker::Field {
                question, error, ..
            } => {
                let asks = question.clone().or(dialog.question.take());
                let lines: Vec<String> = asks.into_iter().chain(error.clone()).collect();
                (
                    (!lines.is_empty()).then(|| lines.join("\n")),
                    Vec::new(),
                    DIALOG_CANCEL.to_owned(),
                )
            }
            Blocker::Panel { name } => (
                Some(format!("Its terminal shows {}.", panel(name))),
                Vec::new(),
                DIALOG_ESCAPE.to_owned(),
            ),
            Blocker::Unknown { text } | Blocker::Pager { text, .. } => (
                Some(format!("Its terminal shows:\n{text}")),
                Vec::new(),
                match self {
                    Blocker::Pager { key, .. } => format!("Dismiss ({key})"),
                    _ => DIALOG_ESCAPE.to_owned(),
                },
            ),
        };
        let picks = options.len();
        for label in [escape, DIALOG_LEAVE.to_owned()] {
            options.push(DialogOption {
                label,
                description: None,
            });
        }
        // A card tells its options by their labels.
        for at in 0..options.len() {
            let mut label = clip(&options[at].label, MAX_SCREEN_LABEL);
            if options[..at].iter().any(|other| other.label == label) {
                label = format!("{} ({})", clip(&label, MAX_SCREEN_LABEL - 5), at + 1);
            }
            options[at].label = label;
        }
        dialog.question = question.map(|question| clip(&question, 2000));
        dialog.options = options;
        dialog.answer = Some(DialogAnswer::Screen {
            picks,
            panel: matches!(self, Blocker::Panel { .. }),
            words: matches!(
                self,
                Blocker::Field { .. } | Blocker::Choice { words: Some(_), .. }
            ),
        });
        dialog
    }
}

#[cfg(test)]
mod dialog_tests {
    use super::*;

    #[test]
    fn a_dialog_reads_as_its_question_and_choices_and_bounds_what_it_carries() {
        let dialog = Dialog {
            id: "0".repeat(32),
            header: Some("Model switch".into()),
            question: Some(
                "Fable 5.2's safeguards flagged this message. Switch to Opus 5.5?".into(),
            ),
            options: vec![
                DialogOption {
                    label: "Switch automatically".into(),
                    description: Some("Continue on Opus 5.5 now".into()),
                },
                DialogOption {
                    label: "Stay on Fable 5.2".into(),
                    description: None,
                },
            ],
            answer: None,
            asks: false,
        };
        dialog.validate().unwrap();
        assert_eq!(
            dialog.text("Claude"),
            "Claude is asking in its terminal: Fable 5.2's safeguards flagged this message. Switch to Opus 5.5?\n\
             • Switch automatically: Continue on Opus 5.5 now\n• Stay on Fable 5.2\n\
             Answer it there; the chat takes messages again once it is answered."
        );
        let unknown = Dialog {
            header: None,
            question: None,
            options: Vec::new(),
            ..dialog.clone()
        };
        // Known only to hold the prompt, it is never said to ask.
        assert_eq!(
            unknown.text("Claude"),
            "Something open in Claude's terminal holds its prompt.\n\
             Close it there; the chat takes messages again once it is closed."
        );
        assert_eq!(
            Dialog {
                asks: true,
                ..unknown
            }
            .text("Claude"),
            "Claude is asking in its terminal.\n\
             Answer it there; the chat takes messages again once it is answered."
        );
        for bad in [
            Dialog {
                id: "x".into(),
                ..dialog.clone()
            },
            Dialog {
                header: Some("two\nlines".into()),
                ..dialog.clone()
            },
            Dialog {
                question: Some("q".repeat(2001)),
                ..dialog.clone()
            },
            Dialog {
                options: vec![DialogOption {
                    label: String::new(),
                    description: None,
                }],
                ..dialog.clone()
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }

    fn form(answer: DialogAnswer, labels: &[&str]) -> Dialog {
        Dialog {
            id: "0".repeat(32),
            header: Some("elicit".into()),
            question: Some("Pick one".into()),
            options: labels
                .iter()
                .map(|label| DialogOption {
                    label: (*label).into(),
                    description: None,
                })
                .collect(),
            answer: Some(answer),
            asks: false,
        }
    }

    #[test]
    fn each_answer_is_the_keys_its_terminal_takes() {
        use DialogKey::*;
        let pick = form(
            DialogAnswer::Pick,
            &["How does this work?", "Turn them on", "Not now"],
        );
        pick.validate().unwrap();
        assert_eq!(
            pick.keys(&DialogChoice::Option(2)).unwrap(),
            vec![Char('3')]
        );
        assert!(pick.keys(&DialogChoice::Option(3)).is_err());
        assert!(pick.keys(&DialogChoice::Text("Not now".into())).is_err());

        let screen = Blocker::Choice {
            question: Some("Select model".into()),
            options: ["Opus", "Haiku"]
                .map(|label| DialogOption {
                    label: label.into(),
                    description: None,
                })
                .into(),
            cursor: None,
            words: None,
        }
        .fill(form(DialogAnswer::Pick, &["x"]));
        screen.validate().unwrap();
        let labels: Vec<_> = screen.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["Opus", "Haiku", DIALOG_CANCEL, DIALOG_LEAVE]);
        assert_eq!(screen.question.as_deref(), Some("Select model"));
        assert_eq!(
            screen.keys(&DialogChoice::Option(1)).unwrap(),
            vec![Char('2')]
        );
        assert_eq!(screen.keys(&DialogChoice::Option(2)).unwrap(), vec![Escape]);
        assert!(screen.keys(&DialogChoice::Option(3)).unwrap().is_empty());
        assert!(
            screen.leaves(&DialogChoice::Option(3)) && !screen.leaves(&DialogChoice::Option(2))
        );
        assert!(screen.keys(&DialogChoice::Option(4)).is_err());
        let shown = Blocker::Unknown {
            text: "Resume session".into(),
        }
        .fill(form(DialogAnswer::Pick, &["x"]));
        shown.validate().unwrap();
        assert_eq!(
            shown.question.as_deref(),
            Some("Its terminal shows:\nResume session")
        );
        assert_eq!(shown.keys(&DialogChoice::Option(0)).unwrap(), vec![Escape]);
        assert_eq!(shown.options[0].label, DIALOG_ESCAPE);
        let pager = Blocker::Pager {
            text: "DIFF".into(),
            key: 'q',
        }
        .fill(form(DialogAnswer::Pick, &["x"]));
        pager.validate().unwrap();
        assert_eq!(pager.options[0].label, "Dismiss (q)");
        assert!(pager.cancels(&DialogChoice::Option(0)) && !pager.is_panel());
        let panel = Blocker::Panel {
            name: "/mcp".into(),
        }
        .fill(form(DialogAnswer::Pick, &["x"]));
        assert_eq!(
            panel.question.as_deref(),
            Some("Its terminal shows /mcp's panel.")
        );
        assert!(panel.is_panel() && !shown.is_panel() && !screen.is_panel());
        assert_eq!(
            Blocker::closed_line("Settings"),
            "Closed the Settings panel in the terminal."
        );

        let named = |labels: &[&str], words| {
            Blocker::Choice {
                question: None,
                options: form(DialogAnswer::Pick, labels).options,
                cursor: Some(0),
                words,
            }
            .fill(form(DialogAnswer::Pick, &["x"]))
        };
        let own = DialogChoice::Text("teal".into());
        let nine = named(&["1", "2", "3", "4", "5", "6", "7", "8", "9"], Some(8));
        nine.validate().unwrap();
        assert!(nine.takes_text() && !screen.takes_text());
        assert_eq!(
            nine.keys(&DialogChoice::Option(8)).unwrap(),
            vec![Char('9')]
        );
        assert_eq!(nine.keys(&own).unwrap(), vec![Text("teal".into()), Enter]);
        assert!(screen.keys(&own).is_err());
        let long = "a line\n".repeat(500);
        let long = DialogChoice::Text(long.trim_end().into());
        assert_eq!(nine.keys(&long).unwrap().len(), 2);
        for bad in ["", " \n", "\u{1b}[A", &"x".repeat(16 * 1024 + 1)] {
            let bad = DialogChoice::Text(bad.to_owned());
            assert!(nine.keys(&bad).is_err());
        }
        let field = Blocker::Field {
            question: Some("Name?".into()),
            text: FieldText::Other,
            error: Some("Enter a number.".into()),
        }
        .fill(form(DialogAnswer::Pick, &["x"]));
        field.validate().unwrap();
        assert_eq!(field.question.as_deref(), Some("Name?\nEnter a number."));
        assert_eq!(field.options[0].label, DIALOG_CANCEL);
        assert_eq!(field.keys(&own).unwrap(), vec![Text("teal".into()), Enter]);
        // A card tells its options by their labels, so each has its own.
        let long = "x".repeat(200);
        let alike = named(&[&long, &long, DIALOG_LEAVE], None);
        alike.validate().unwrap();
        let labels: std::collections::HashSet<_> =
            alike.options.iter().map(|option| &option.label).collect();
        assert_eq!(labels.len(), 5);
        assert!(labels.iter().all(|label| label.chars().count() <= 128));

        let confirm = form(DialogAnswer::Confirm, &["Accept", "Decline"]);
        confirm.validate().unwrap();
        assert_eq!(confirm.keys(&DialogChoice::Option(0)).unwrap(), vec![Enter]);
        assert_eq!(
            confirm.keys(&DialogChoice::Option(1)).unwrap(),
            vec![Down, Enter]
        );

        let choice = form(
            DialogAnswer::Choice { values: 3 },
            &["red", "green", "blue", "Decline"],
        );
        choice.validate().unwrap();
        assert_eq!(
            choice.keys(&DialogChoice::Option(0)).unwrap(),
            vec![Right, Enter, Enter]
        );
        assert_eq!(
            choice.keys(&DialogChoice::Option(2)).unwrap(),
            vec![Right, Down, Down, Enter, Enter]
        );
        assert_eq!(
            choice.keys(&DialogChoice::Option(3)).unwrap(),
            vec![Down, Down, Enter]
        );

        let text = form(DialogAnswer::Text, &["Decline"]);
        text.validate().unwrap();
        assert!(text.takes_text() && !choice.takes_text());
        assert_eq!(
            text.keys(&DialogChoice::Text("Ada Lovelace".into()))
                .unwrap(),
            vec![Text("Ada Lovelace".into()), Enter, Enter]
        );
        assert_eq!(
            text.keys(&DialogChoice::Option(0)).unwrap(),
            vec![Down, Down, Enter]
        );
        for bad in ["", "  ", "two\nlines", "tab\there"] {
            assert!(
                text.keys(&DialogChoice::Text(bad.into())).is_err(),
                "{bad:?}"
            );
        }
        assert!(
            text.keys(&DialogChoice::Text("x".repeat(MAX_DIALOG_TEXT + 1)))
                .is_err()
        );

        // A checkbox is ticked with Space unless it shows ticked; Enter moves to
        // Accept, which a second Enter presses.
        let check = form(
            DialogAnswer::Check { ticked: false },
            &["Accept", "Decline"],
        );
        check.validate().unwrap();
        assert_eq!(
            check.keys(&DialogChoice::Option(0)).unwrap(),
            vec![Space, Enter, Enter]
        );
        assert_eq!(
            check.keys(&DialogChoice::Option(1)).unwrap(),
            vec![Down, Down, Enter]
        );
        assert!(check.keys(&DialogChoice::Option(2)).is_err());
        assert!(check.keys(&DialogChoice::Text("yes".into())).is_err());
        let ticked = form(DialogAnswer::Check { ticked: true }, &["Accept", "Decline"]);
        assert_eq!(
            ticked.keys(&DialogChoice::Option(0)).unwrap(),
            vec![Enter, Enter]
        );

        let unanswerable = Dialog {
            answer: None,
            asks: false,
            ..pick.clone()
        };
        assert!(unanswerable.keys(&DialogChoice::Option(0)).is_err());
        // An answer that does not fit the options shown is refused whole.
        for bad in [
            form(DialogAnswer::Pick, &[]),
            form(DialogAnswer::Confirm, &["Accept"]),
            form(DialogAnswer::Choice { values: 3 }, &["red", "Decline"]),
            form(DialogAnswer::Text, &["Decline", "Other"]),
            form(DialogAnswer::Check { ticked: false }, &["Accept"]),
        ] {
            assert!(bad.validate().is_err());
        }
        let wire: Dialog = serde_json::from_value(serde_json::json!({
            "id": "0".repeat(32), "options": [{"label": "a"}, {"label": "b"}, {"label": "Decline"}],
            "answer": {"kind": "choice", "values": 2}}))
        .unwrap();
        assert_eq!(wire.answer, Some(DialogAnswer::Choice { values: 2 }));
        let wire: Dialog = serde_json::from_value(serde_json::json!({
            "id": "0".repeat(32), "options": [{"label": "Accept"}, {"label": "Decline"}],
            "answer": {"kind": "check", "ticked": true}}))
        .unwrap();
        assert_eq!(wire.answer, Some(DialogAnswer::Check { ticked: true }));
    }
}
