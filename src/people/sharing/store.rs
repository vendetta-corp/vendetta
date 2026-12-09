//! `sharing.json`: what the admin gives people and projects, one entry per
//! grant (docs/dev/plans/sharing.md, "The sharing store"). Written only here,
//! under `sharing.lock`, through a temporary and a rename; read without the
//! lock, cached by modification time and size.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

const FILE: &str = "sharing.json";
const LOCK: &str = "sharing.lock";
/// The most entries the store keeps.
pub(crate) const MAX_ENTRIES: usize = 4096;
/// How long a change waits for another to finish.
const WAIT: Duration = Duration::from_secs(3);

/// Who gets an entry.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum To {
    Everyone,
    /// The agents this worker starts on its own host: skills and tools
    /// only, never Everyone's (owner, 2026-12-01).
    Host,
    Person(String),
    /// A sandbox project: the admin's (`owner` none) or a person's.
    Project {
        owner: Option<String>,
        name: String,
    },
}

impl To {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        if text == "everyone" {
            return Ok(Self::Everyone);
        }
        if text == "host" {
            return Ok(Self::Host);
        }
        if let Some(name) = text.strip_prefix("person:") {
            ensure!(
                crate::people::members::valid_name(name),
                "sharing_unknown: {name:?} is not a person's name"
            );
            return Ok(Self::Person(name.to_owned()));
        }
        if let Some(project) = text.strip_prefix("project:") {
            let (owner, name) = match project.split_once('/') {
                Some((owner, name)) => {
                    ensure!(
                        crate::people::members::valid_name(owner),
                        "sharing_unknown: {owner:?} is not a person's name"
                    );
                    (Some(owner.to_owned()), name)
                }
                None => (None, project),
            };
            ensure!(
                vendetta_protocol::valid_sandbox_name(name),
                "sharing_unknown: {name:?} is not a project's name"
            );
            return Ok(Self::Project {
                owner,
                name: name.to_owned(),
            });
        }
        bail!(
            "sharing_unknown: to is everyone, host, person:NAME, project:NAME, or project:PERSON/NAME"
        )
    }

    /// The person whose project it is, or who it is.
    pub(crate) fn person(&self) -> Option<&str> {
        match self {
            Self::Everyone | Self::Host => None,
            Self::Person(name) => Some(name),
            Self::Project { owner, .. } => owner.as_deref(),
        }
    }
}

impl fmt::Display for To {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Everyone => f.write_str("everyone"),
            Self::Host => f.write_str("host"),
            Self::Person(name) => write!(f, "person:{name}"),
            Self::Project { owner: None, name } => write!(f, "project:{name}"),
            Self::Project {
                owner: Some(owner),
                name,
            } => write!(f, "project:{owner}/{name}"),
        }
    }
}

/// Where a target's Claude login comes from: this worker's own proxy (or,
/// for its own agents, their own login), or the coordinator's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Login {
    Own,
    Coordinator,
}

impl Login {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        match text {
            "own" => Ok(Self::Own),
            "coordinator" => Ok(Self::Coordinator),
            _ => bail!("sharing_unknown: Claude's source is own or coordinator, not {text:?}"),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Coordinator => "coordinator",
        }
    }
}

/// What an entry gives.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum What {
    /// The Claude login, from the source named (`claude@own`,
    /// `claude@coordinator`), else the worker's `[claude] login`.
    Claude(Option<Login>),
    /// The Codex (ChatGPT) login, from the target's Claude source (#341).
    Codex,
    /// The Antigravity (Google) login, likewise.
    Agy,
    Git,
    Voice,
    Skill(String),
    /// Every tool an MCP server lists, those it adds later too.
    Mcp(String),
    /// One tool of an MCP server.
    Tool {
        server: String,
        tool: String,
    },
    /// A whole vault: `SCHEME://VAULT_ID`.
    Vault {
        scheme: String,
        vault: String,
    },
    /// One item: `SCHEME://VAULT_ID/ITEM_ID`.
    Item {
        scheme: String,
        vault: String,
        item: String,
    },
}

/// A skill's or server's name as the Claude proxy reports it.
fn valid_tool_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !name.contains(|c: char| c.is_control() || c == '/')
}

/// A provider's scheme: `pass`, lowercase letters, digits, and `-`.
fn valid_scheme(scheme: &str) -> bool {
    !scheme.is_empty()
        && scheme.len() <= 32
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// A provider's id, or a name `sharing_set` resolves to one: no `/`,
/// nothing that names every vault.
fn valid_reference(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 256
        && text != "*"
        && !text.contains(|c: char| c.is_control() || c == '/')
}

impl What {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "claude" => Self::Claude(None),
            "git" => Self::Git,
            "codex" => Self::Codex,
            "agy" => Self::Agy,
            _ if text.starts_with("claude@") => Self::Claude(Some(Login::parse(&text[7..])?)),
            "voice" => Self::Voice,
            _ => {
                let (kind, rest) = text.split_once(':').with_context(|| {
                    format!("sharing_unknown: {text:?} is not something to share")
                })?;
                match kind {
                    "skill" | "mcp" => {
                        ensure!(
                            valid_tool_name(rest),
                            "sharing_unknown: {rest:?} is not a skill's or server's name"
                        );
                        if kind == "skill" {
                            Self::Skill(rest.to_owned())
                        } else {
                            Self::Mcp(rest.to_owned())
                        }
                    }
                    "tool" => {
                        let (server, tool) = rest.split_once('/').with_context(|| {
                            "sharing_unknown: a tool is tool:SERVER/TOOL".to_owned()
                        })?;
                        ensure!(
                            valid_tool_name(server),
                            "sharing_unknown: {server:?} is not a server's name"
                        );
                        ensure!(
                            !tool.is_empty()
                                && tool.len() <= 256
                                && !tool.contains(|c: char| c.is_control()),
                            "sharing_unknown: {tool:?} is not a tool's name"
                        );
                        Self::Tool {
                            server: server.to_owned(),
                            tool: tool.to_owned(),
                        }
                    }
                    "vault" | "item" => {
                        let (scheme, path) = rest.split_once("://").with_context(|| {
                            format!("sharing_unknown: {kind} takes SCHEME://VAULT")
                        })?;
                        ensure!(
                            valid_scheme(scheme),
                            "sharing_unknown: {scheme:?} is not a password provider"
                        );
                        let parts: Vec<&str> = path.split('/').collect();
                        match (kind, parts.as_slice()) {
                            ("vault", [vault]) if valid_reference(vault) => Self::Vault {
                                scheme: scheme.to_owned(),
                                vault: (*vault).to_owned(),
                            },
                            ("item", [vault, item])
                                if valid_reference(vault) && valid_reference(item) =>
                            {
                                Self::Item {
                                    scheme: scheme.to_owned(),
                                    vault: (*vault).to_owned(),
                                    item: (*item).to_owned(),
                                }
                            }
                            ("vault", _) => bail!(
                                "sharing_unknown: a vault is SCHEME://VAULT, one vault, never every one"
                            ),
                            _ => bail!("sharing_unknown: an item is SCHEME://VAULT/ITEM"),
                        }
                    }
                    _ => bail!("sharing_unknown: {text:?} is not something to share"),
                }
            }
        })
    }

    /// Its kind's name, as the apps' items carry it.
    pub(crate) fn kind(&self) -> vendetta_protocol::rpc::people::SharingKind {
        use vendetta_protocol::rpc::people::SharingKind;
        match self {
            Self::Claude(_) => SharingKind::Claude,
            Self::Codex => SharingKind::Codex,
            Self::Agy => SharingKind::Agy,
            Self::Git => SharingKind::Git,
            Self::Voice => SharingKind::Voice,
            Self::Skill(_) => SharingKind::Skill,
            Self::Mcp(_) => SharingKind::Mcp,
            Self::Tool { .. } => SharingKind::Tool,
            Self::Vault { .. } => SharingKind::Vault,
            Self::Item { .. } => SharingKind::Item,
        }
    }

    /// Whether it is the same grant as `other`: Claude from any source is one.
    pub(crate) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Claude(_), Self::Claude(_)) => true,
            _ => self == other,
        }
    }

    /// Lists' order: Claude, Codex, Antigravity, Git, Voice, skills,
    /// servers, tools, vaults, items.
    pub(crate) fn rank(&self) -> u8 {
        match self {
            Self::Claude(_) => 0,
            Self::Codex => 1,
            Self::Agy => 2,
            Self::Git => 3,
            Self::Voice => 4,
            Self::Skill(_) => 5,
            Self::Mcp(_) => 6,
            Self::Tool { .. } => 7,
            Self::Vault { .. } => 8,
            Self::Item { .. } => 9,
        }
    }
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Claude(None) => f.write_str("claude"),
            Self::Claude(Some(login)) => write!(f, "claude@{}", login.name()),
            Self::Codex => f.write_str("codex"),
            Self::Agy => f.write_str("agy"),
            Self::Git => f.write_str("git"),
            Self::Voice => f.write_str("voice"),
            Self::Skill(name) => write!(f, "skill:{name}"),
            Self::Mcp(name) => write!(f, "mcp:{name}"),
            Self::Tool { server, tool } => write!(f, "tool:{server}/{tool}"),
            Self::Vault { scheme, vault } => write!(f, "vault:{scheme}://{vault}"),
            Self::Item {
                scheme,
                vault,
                item,
            } => write!(f, "item:{scheme}://{vault}/{item}"),
        }
    }
}

/// One grant: `to` gets `what`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Entry {
    pub(crate) to: To,
    pub(crate) what: What,
}

impl Entry {
    pub(crate) fn parse(to: &str, what: &str) -> Result<Self> {
        Ok(Self {
            to: To::parse(to)?,
            what: What::parse(what)?,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct RawEntry {
    to: String,
    what: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Raw {
    #[serde(default)]
    entries: Vec<RawEntry>,
}

/// The store as read: every entry, each once, in the order kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Store {
    pub(crate) entries: Vec<Entry>,
}

impl Store {
    fn from_raw(raw: Raw) -> Self {
        let mut store = Self::default();
        for entry in raw.entries {
            // An entry this build cannot read is left out, never fatal.
            match Entry::parse(&entry.to, &entry.what) {
                Ok(entry) => {
                    store.add(entry);
                }
                Err(error) => eprintln!(
                    "sharing.json: left out {} {}: {error:#}",
                    entry.to, entry.what
                ),
            }
        }
        store
    }

    fn to_raw(&self) -> Raw {
        Raw {
            entries: self
                .entries
                .iter()
                .map(|entry| RawEntry {
                    to: entry.to.to_string(),
                    what: entry.what.to_string(),
                })
                .collect(),
        }
    }

    pub(crate) fn has(&self, entry: &Entry) -> bool {
        self.entries.contains(entry)
    }

    /// Adds `entry` unless it is there; a target's Claude is one entry, its
    /// source the latest. Returns whether the store changed.
    pub(crate) fn add(&mut self, entry: Entry) -> bool {
        if self.has(&entry) {
            return false;
        }
        match self
            .entries
            .iter_mut()
            .find(|kept| kept.to == entry.to && kept.what.same(&entry.what))
        {
            Some(kept) => *kept = entry,
            None => self.entries.push(entry),
        }
        true
    }

    /// Removes `entry`, Claude from whichever source. Returns whether it was there.
    pub(crate) fn remove(&mut self, entry: &Entry) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|kept| !(kept.to == entry.to && kept.what.same(&entry.what)));
        self.entries.len() != before
    }

    /// Turns one entry on or off. Returns whether the store changed. Your
    /// own agents and projects always have Claude: plain `claude` on them
    /// clears the source chosen, leaving the worker's default.
    pub(crate) fn set(&mut self, entry: Entry, on: bool) -> Result<bool> {
        if !on
            || (entry.what == What::Claude(None) && !super::resolve::takes(&entry.to, &entry.what))
        {
            return Ok(self.remove(&entry));
        }
        if self.has(&entry) {
            return Ok(false);
        }
        if self
            .entries
            .iter()
            .any(|kept| kept.to == entry.to && kept.what.same(&entry.what))
        {
            return Ok(self.add(entry));
        }
        ensure!(
            self.entries.len() < MAX_ENTRIES,
            "sharing_busy: sharing holds at most {MAX_ENTRIES} entries"
        );
        Ok(self.add(entry))
    }

    /// A removed person's entries: theirs and their projects'.
    pub(crate) fn forget_person(&mut self, person: &str) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|entry| entry.to.person() != Some(person));
        self.entries.len() != before
    }

    /// A removed sandbox project's entries.
    pub(crate) fn forget_project(&mut self, owner: Option<&str>, name: &str) -> bool {
        let project = To::Project {
            owner: owner.map(str::to_owned),
            name: name.to_owned(),
        };
        let before = self.entries.len();
        self.entries.retain(|entry| entry.to != project);
        self.entries.len() != before
    }

    /// The entries set on `to` itself.
    pub(crate) fn on<'a>(&'a self, to: &'a To) -> impl Iterator<Item = &'a What> + 'a {
        self.entries
            .iter()
            .filter(move |entry| &entry.to == to)
            .map(|entry| &entry.what)
    }
}

/// The admin's store file.
pub(crate) fn path(state: &Path) -> PathBuf {
    state.join(FILE)
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
}

fn cache() -> &'static Mutex<Option<(Stamp, Store)>> {
    static CACHE: OnceLock<Mutex<Option<(Stamp, Store)>>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

/// The store in `state`, read again only when the file changed. None there
/// is an empty store.
pub(crate) fn read(state: &Path) -> Result<Store> {
    let file = path(state);
    let metadata = match std::fs::metadata(&file) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Store::default()),
        Err(error) => return Err(error).context("Read sharing.json"),
    };
    let stamp = Stamp {
        path: file.clone(),
        modified: metadata.modified()?,
        len: metadata.len(),
    };
    if let Some((cached, store)) = cache().lock().unwrap().as_ref()
        && *cached == stamp
    {
        return Ok(store.clone());
    }
    let store = read_file(&file)?;
    *cache().lock().unwrap() = Some((stamp, store.clone()));
    Ok(store)
}

fn read_file(file: &Path) -> Result<Store> {
    match std::fs::read(file) {
        Ok(raw) => Ok(Store::from_raw(
            serde_json::from_slice(&raw).context("Read sharing.json")?,
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
        Err(error) => Err(error).context("Read sharing.json"),
    }
}

/// Changes the store under its lock: waits at most [`WAIT`] for another
/// change, else `sharing_busy`. `edit` sees the store as it is now; what it
/// returns is returned, and the store written only when it changed.
pub(crate) fn change<T>(state: &Path, edit: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
    vendetta_protocol::private_state_directory(state)?;
    let deadline = Instant::now() + wait();
    let _lock = loop {
        if let Some(lock) = vendetta_protocol::lock_state_file(state, LOCK)? {
            break lock;
        }
        ensure!(
            Instant::now() < deadline,
            "sharing_busy: sharing is being changed elsewhere; nothing was changed. Try again."
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let file = path(state);
    let mut store = read_file(&file)?;
    let before = store.clone();
    let result = edit(&mut store)?;
    if store != before {
        let text = format!("{}\n", serde_json::to_string_pretty(&store.to_raw())?);
        crate::people::members::setup::write_replacing(&file, &text, 0o600)?;
    }
    Ok(result)
}

/// A new person's entries: Claude, Git, and Voice.
pub(crate) fn defaults(state: &Path, person: &str) -> Result<()> {
    change(state, |store| {
        for what in [What::Claude(None), What::Git, What::Voice] {
            store.set(
                Entry {
                    to: To::Person(person.to_owned()),
                    what,
                },
                true,
            )?;
        }
        Ok(())
    })
}

/// For tests: how long a change waits for the lock, in milliseconds.
const WAIT_TEST_ENV: &str = "VENDETTA_TEST_SHARING_LOCK_MS";

fn wait() -> Duration {
    std::env::var(WAIT_TEST_ENV)
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(WAIT, Duration::from_millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_and_items_read_back_as_written() {
        for to in [
            "everyone",
            "person:ana",
            "project:vendetta",
            "project:ana/pinebox",
        ] {
            assert_eq!(To::parse(to).unwrap().to_string(), to);
        }
        for what in [
            "claude",
            "git",
            "voice",
            "skill:writing-plans",
            "mcp:gateway",
            "vault:pass://k9Hq2",
            "item:pass://k9Hq2/Zx81",
        ] {
            assert_eq!(What::parse(what).unwrap().to_string(), what);
        }
    }

    #[test]
    fn what_names_nothing_it_should_not() {
        for bad in [
            "vault:pass://*",
            "vault:pass://a/b",
            "item:pass://a",
            "item:pass://a/b/c",
            "vault:Pass://a",
            "vault:a",
            "skill:",
            "skill:a/b",
            "tool:x",
            "everything",
        ] {
            let error = What::parse(bad).unwrap_err().to_string();
            assert!(error.starts_with("sharing_unknown: "), "{bad}: {error}");
        }
        for bad in [
            "people:ana",
            "person:Ana",
            "project:",
            "project:ana/",
            "project:a/b/c",
        ] {
            assert!(To::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_entry_is_kept_once_and_off_always_works() {
        let mut store = Store::default();
        let entry = Entry::parse("person:ana", "claude").unwrap();
        assert!(store.set(entry.clone(), true).unwrap());
        assert!(!store.set(entry.clone(), true).unwrap());
        assert_eq!(store.entries.len(), 1);
        assert!(store.set(entry.clone(), false).unwrap());
        assert!(!store.set(entry, false).unwrap());
    }

    #[test]
    fn the_store_is_bounded() {
        let mut store = Store::default();
        for index in 0..MAX_ENTRIES {
            store
                .set(
                    Entry::parse("everyone", &format!("skill:s{index}")).unwrap(),
                    true,
                )
                .unwrap();
        }
        let full = store.set(Entry::parse("everyone", "skill:one-more").unwrap(), true);
        assert!(full.unwrap_err().to_string().starts_with("sharing_busy: "));
        // Turning off still works when full.
        assert!(
            store
                .set(Entry::parse("everyone", "skill:s0").unwrap(), false)
                .unwrap()
        );
    }

    #[test]
    fn removing_a_person_takes_their_entries_and_their_projects_only() {
        let mut store = Store::default();
        for (to, what) in [
            ("everyone", "skill:a"),
            ("person:ana", "claude"),
            ("project:ana/pinebox", "mcp:gateway"),
            ("project:anabel", "mcp:gateway"),
            ("person:bo", "git"),
        ] {
            store.add(Entry::parse(to, what).unwrap());
        }
        assert!(store.forget_person("ana"));
        let left: Vec<String> = store.entries.iter().map(|e| e.to.to_string()).collect();
        assert_eq!(left, ["everyone", "project:anabel", "person:bo"]);
        assert!(store.forget_project(None, "anabel"));
        assert!(!store.forget_project(Some("bo"), "anabel"));
    }

    #[test]
    fn changes_go_through_the_file_and_wait_for_the_lock() {
        let state = tempfile::tempdir().unwrap();
        let state = state.path().join("state");
        let entry = Entry::parse("person:ana", "voice").unwrap();
        change(&state, |store| store.set(entry.clone(), true)).unwrap();
        assert!(read(&state).unwrap().has(&entry));
        let mode = std::fs::metadata(path(&state)).unwrap();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode.permissions()) & 0o777,
            0o600
        );
        // Unchanged writes nothing.
        let before = std::fs::metadata(path(&state)).unwrap().modified().unwrap();
        change(&state, |store| store.set(entry.clone(), true)).unwrap();
        assert_eq!(
            std::fs::metadata(path(&state)).unwrap().modified().unwrap(),
            before
        );
        // Another holder of the lock: busy after the wait, nothing changed.
        let held = vendetta_protocol::lock_state_file(&state, LOCK)
            .unwrap()
            .unwrap();
        let started = Instant::now();
        let busy = change(&state, |store| store.set(entry.clone(), false)).unwrap_err();
        assert!(busy.to_string().starts_with("sharing_busy: "), "{busy}");
        assert!(started.elapsed() >= Duration::from_millis(2900));
        assert!(read(&state).unwrap().has(&entry));
        drop(held);
        change(&state, |store| store.set(entry.clone(), false)).unwrap();
        assert!(!read(&state).unwrap().has(&entry));
    }

    #[test]
    fn a_targets_claude_is_one_entry_its_source_the_latest() {
        let mut store = Store::default();
        let entry = |what: &str| Entry::parse("person:ana", what).unwrap();
        assert!(store.set(entry("claude"), true).unwrap());
        assert!(store.set(entry("claude@coordinator"), true).unwrap());
        assert_eq!(store.entries, [entry("claude@coordinator")]);
        assert!(!store.set(entry("claude@coordinator"), true).unwrap());
        // Off takes Claude from whichever source.
        assert!(store.set(entry("claude@own"), false).unwrap());
        assert!(store.entries.is_empty());
        // Your own agents always have Claude: plain `claude` clears the source.
        let host = |what: &str| Entry::parse("host", what).unwrap();
        assert!(store.set(host("claude@own"), true).unwrap());
        assert!(store.set(host("claude"), true).unwrap());
        assert!(store.entries.is_empty());
        assert_eq!(What::parse("claude@own").unwrap().to_string(), "claude@own");
        assert!(What::parse("claude@worker2").is_err());
    }
}
