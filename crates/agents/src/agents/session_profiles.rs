//! Launch profiles: provider-tagged launch flags kept for a process across restore.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(super) const MARKER: &str = "VENDETTA_SESSION_PROFILE";
/// The variable an agent carries the id of the chat it was started for in.
pub(super) const CHAT: &str = "VENDETTA_CHAT";
const LIMIT: usize = 4096;
const MAX_BYTES: u64 = 16 * 1024 * 1024;

use vendetta_base::harnesses::{self as registry, Harness};
pub use vendetta_protocol::Profile;

/// `profile`, checked as text and against its harness's declaration: a
/// harness with session profiles, only the tools it declares when it
/// declares them, and its own rules.
pub fn validate(profile: &Profile) -> Result<&'static Harness> {
    profile.validate()?;
    let harness = registry::get(profile.provider.as_str())
        .filter(|harness| harness.capabilities.session_profiles)
        .with_context(|| format!("{} takes no session profiles", profile.provider))?;
    let declared = &harness.declaration.profile_tools;
    if let Some(tools) = &profile.tools
        && !declared.is_empty()
    {
        ensure!(
            tools.iter().all(|tool| declared.contains(tool)),
            "{} tools must be documented native built-in names, not unknown tools, permission rules, patterns or MCP tools",
            harness.declaration.name
        );
    }
    crate::agents::harness_link::held(profile.provider.as_str())?
        .get()
        .check_profile(profile)?;
    Ok(harness)
}

pub(super) fn arguments(profile: &Profile) -> Result<Vec<String>> {
    let harness = validate(profile)?;
    crate::agents::harnesses::profile_arguments(harness.plugin.id(), profile)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    token: String,
    provider: String,
    profile: Profile,
    sessions: Vec<String>,
}

pub(super) fn token_valid(token: &str) -> bool {
    token.len() == 36
        && token.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// What a launch left in a process's environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Carried {
    /// Its session profile's token.
    pub profile: Option<String>,
    /// The id of the chat it was started for.
    pub chat: Option<String>,
}

impl Carried {
    fn read(environment: &[u8]) -> Self {
        let value = |name: &str| {
            environment.split(|byte| *byte == 0).find_map(|entry| {
                let value = entry.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
                Some(String::from_utf8_lossy(value).into_owned())
            })
        };
        Self {
            profile: value(MARKER),
            chat: value(CHAT).filter(|id| token_valid(id)),
        }
    }
}

/// The session profile's token process `pid` was started with.
pub fn process_marker(pid: u32, start: &str) -> Option<String> {
    carried(pid, start)?.profile
}

/// Read only what a launch carries; never retain credentials or other environment values.
pub fn carried(pid: u32, start: &str) -> Option<Carried> {
    if start.is_empty() || crate::agents::discovery::process_start(pid) != start {
        return None;
    }
    // A process's environment is the one it started with: read once per
    // lifetime, not on every listing.
    type Markers = HashMap<(u32, String), Carried>;
    vendetta_instance::instance_local! {
        static MARKERS: std::sync::Mutex<Option<Markers>> = std::sync::Mutex::new(None);
    }
    let key = (pid, start.to_owned());
    if let Some(carried) = MARKERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(|markers| markers.get(&key))
    {
        return Some(carried.clone());
    }
    let raw = vendetta_protocol_rt::process::environment(pid)?;
    if crate::agents::discovery::process_start(pid) != start {
        return None;
    }
    let carried = Carried::read(&raw);
    let mut markers = MARKERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let markers = markers.get_or_insert_with(HashMap::new);
    // Bounded: lifetimes that ended are forgotten all at once.
    if markers.len() >= LIMIT {
        markers.clear();
    }
    markers.insert(key, carried.clone());
    Some(carried)
}

thread_local! {
    static STARTED_FOR: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `launch` with the agent it starts carrying `chat`, the id of the chat it is for.
pub fn for_chat<T>(chat: Option<String>, launch: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Reset(Option<String>);
    impl Drop for Reset {
        fn drop(&mut self) {
            STARTED_FOR.with(|chat| *chat.borrow_mut() = self.0.take());
        }
    }
    let _reset = Reset(STARTED_FOR.with(|current| current.replace(chat)));
    launch()
}

/// The assignment a launch on this thread carries its chat in.
pub(super) fn chat_marker() -> Option<String> {
    Some(format!("{CHAT}={}", started_for()?))
}

/// The chat the agent a launch on this thread starts is for.
pub(super) fn started_for() -> Option<String> {
    STARTED_FOR.with(|chat| chat.borrow().clone())
}

/// Whether `chat` is an id a launch takes.
pub fn check_chat(chat: &str) -> Result<()> {
    ensure!(token_valid(chat), "A chat's id is a UUID");
    Ok(())
}

struct Store {
    dir: PathBuf,
    _lock: File,
    snapshots: Vec<Snapshot>,
}

impl Store {
    fn open(dir: &Path) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let metadata = fs::symlink_metadata(dir)?;
        let uid = vendetta_protocol_rt::process::uid();
        ensure!(
            metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0,
            "Session profile metadata directory is not private"
        );
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join("lock"))?;
        private_file(&lock, uid)?;
        lock.lock()?;
        let snapshots: Vec<Snapshot> = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join("snapshots.json"))
        {
            Ok(file) => {
                private_file(&file, uid)?;
                ensure!(
                    file.metadata()?.len() <= MAX_BYTES,
                    "Session profile metadata exceeds size limit"
                );
                let mut raw = Vec::new();
                file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
                ensure!(
                    raw.len() as u64 <= MAX_BYTES,
                    "Session profile metadata exceeds size limit"
                );
                serde_json::from_slice(&raw)
                    .context("Invalid session profile metadata; refusing default restore")?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            snapshots.len() <= LIMIT
                && snapshots.iter().map(|s| s.sessions.len()).sum::<usize>() <= LIMIT,
            "Session profile metadata exceeds record limit"
        );
        let mut tokens = HashSet::new();
        let mut sessions = HashSet::new();
        for snapshot in &snapshots {
            ensure!(
                token_valid(&snapshot.token)
                    && tokens.insert(&snapshot.token)
                    && snapshot.provider == snapshot.profile.provider.as_str(),
                "Invalid session profile snapshot identity"
            );
            validate(&snapshot.profile)?;
            for session in &snapshot.sessions {
                ensure!(
                    crate::agents::harness::safe_session_id(session)
                        && sessions.insert((&snapshot.provider, session)),
                    "Invalid session profile binding"
                );
            }
        }
        Ok(Self {
            dir: dir.into(),
            _lock: lock,
            snapshots,
        })
    }

    fn save(&self) -> Result<()> {
        let raw = serde_json::to_vec(&self.snapshots)?;
        ensure!(
            raw.len() as u64 <= MAX_BYTES,
            "Session profile metadata capacity reached"
        );
        let temporary = format!("{}.tmp", vendetta_protocol_rt::process::uuid()?);
        vendetta_protocol_rt::write_state(&self.dir, "snapshots.json", &temporary, &raw)
    }

    fn prepare(&mut self, profile: &Profile) -> Result<String> {
        validate(profile)?;
        ensure!(
            self.snapshots.len() < LIMIT,
            "Session profile snapshot capacity reached; refusing an untracked launch"
        );
        let token = vendetta_protocol_rt::process::uuid()?;
        ensure!(token_valid(&token), "Invalid snapshot token");
        self.snapshots.push(Snapshot {
            token: token.clone(),
            provider: profile.provider.as_str().into(),
            profile: profile.clone(),
            sessions: Vec::new(),
        });
        self.save()?;
        Ok(token)
    }

    fn bind(
        &mut self,
        provider: &str,
        session: &str,
        token: &str,
        expected: Option<&Profile>,
    ) -> Result<Profile> {
        ensure!(
            registry::capabilities(provider).session_profiles
                && token_valid(token)
                && crate::agents::harness::safe_session_id(session),
            "Invalid session profile binding identity"
        );
        let index = self
            .snapshots
            .iter()
            .position(|s| s.token == token && s.provider == provider)
            .context("Required launch profile snapshot is missing; refusing default restore")?;
        let snapshot = &self.snapshots[index];
        ensure!(
            expected.is_none_or(|profile| *profile == snapshot.profile),
            "Session profiles are immutable after launch"
        );
        ensure!(
            !self.snapshots.iter().any(|s| s.provider == provider
                && s.token != token
                && s.sessions.iter().any(|id| id == session)),
            "Conversation already has a different launch profile"
        );
        if !snapshot.sessions.iter().any(|id| id == session) {
            ensure!(
                self.snapshots
                    .iter()
                    .map(|s| s.sessions.len())
                    .sum::<usize>()
                    < LIMIT,
                "Session profile binding capacity reached"
            );
            self.snapshots[index].sessions.push(session.into());
            self.save()?;
        }
        Ok(self.snapshots[index].profile.clone())
    }
}

fn private_file(file: &File, uid: u32) -> Result<()> {
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == uid
            && metadata.mode() & 0o077 == 0
            && metadata.nlink() == 1,
        "Session profile metadata file is not private"
    );
    Ok(())
}

fn directory() -> PathBuf {
    crate::agents::hooks::directory().join("session-profiles")
}

pub(super) fn prepare(profile: &Profile) -> Result<String> {
    Store::open(&directory())?.prepare(profile)
}

/// A profile is reusable; its token and lifetime-specific server are not.
/// Validate the launch receipt before allowing any durable binding mutation.
pub fn verify_launch(
    server: &str,
    token: &str,
    expected_server: &str,
    expected_token: &str,
) -> Result<()> {
    ensure!(
        token_valid(expected_token) && token == expected_token,
        "Agent launch token does not match the expected launch"
    );
    ensure!(
        crate::agents::history::server_parts(expected_server)
            .is_some_and(|(_, _, _, boot)| boot.is_some())
            && server == expected_server,
        "Agent server does not match the expected launch"
    );
    Ok(())
}

pub fn bind(
    provider: &str,
    session: &str,
    token: &str,
    expected: Option<&Profile>,
) -> Result<Profile> {
    Store::open(&directory())?.bind(provider, session, token, expected)
}

pub(super) fn restore(entry: &crate::agents::history::Entry) -> Result<Option<(String, Profile)>> {
    lookup(
        &entry.provider,
        &entry.session_id,
        entry.session_profile_id.as_deref(),
    )
}

pub(super) fn lookup(
    provider: &str,
    session: &str,
    marker: Option<&str>,
) -> Result<Option<(String, Profile)>> {
    let saved_marker = marker
        .is_none()
        .then(|| crate::agents::history::session_profile_marker(provider, session))
        .flatten();
    let marker = marker.or(saved_marker.as_deref());
    let dir = directory();
    // Existing, unprofiled launches do not create metadata as a side effect.
    if marker.is_none() && !dir.exists() {
        return Ok(None);
    }
    ensure!(
        marker.is_some() || dir.join("snapshots.json").is_file(),
        "Session profile metadata is missing; refusing default restore"
    );
    let mut store = Store::open(&dir)?;
    let token = marker.map(str::to_owned).or_else(|| {
        store
            .snapshots
            .iter()
            .find(|s| s.provider == provider && s.sessions.iter().any(|id| id == session))
            .map(|s| s.token.clone())
    });
    token
        .map(|token| {
            let profile = store.bind(provider, session, &token, None)?;
            Ok((token, profile))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::SessionSettings as Settings;

    fn profile() -> Profile {
        Profile {
            name: "limited".into(),
            description: String::new(),
            provider: id("fixture"),
            skills: None,
            tools: None,
            model: None,
        }
    }

    fn id(id: &str) -> vendetta_protocol::ProviderId {
        vendetta_protocol::ProviderId::new(id).unwrap()
    }

    #[test]
    fn unknown_profile_fields_and_unsupported_harnesses_fail_closed() {
        for field in ["plugins", "mcp_config", "allowedTools", "permission_mode"] {
            let mut value = serde_json::json!({"name":"native","provider":"fixture"});
            value[field] = serde_json::json!([]);
            assert!(serde_json::from_value::<Profile>(value).is_err());
        }
        assert!(serde_json::from_str::<Profile>(r#"{"name":"unnamed harness"}"#).is_err());
        for provider in ["codex", "unknown"] {
            let p = Profile {
                provider: id(provider),
                ..profile()
            };
            assert!(arguments(&p).is_err(), "{provider}");
        }
    }

    #[test]
    fn a_snapshot_preserves_flags_and_rejects_provider_and_capability_changes() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let root = dir.path().join("private");
        let p = Profile {
            skills: Some(vec![]),
            tools: Some(vec!["read".into()]),
            ..profile()
        };
        let token = {
            let mut store = Store::open(&root).unwrap();
            let token = store.prepare(&p).unwrap();
            assert!(store.bind("codex", "session", &token, Some(&p)).is_err());
            let changed = Profile {
                tools: Some(vec!["bash".into()]),
                ..p.clone()
            };
            assert!(
                store
                    .bind("fixture", "session", &token, Some(&changed))
                    .is_err()
            );
            assert!(store.snapshots[0].sessions.is_empty());
            store.bind("fixture", "session", &token, Some(&p)).unwrap();
            token
        };
        let mut store = Store::open(&root).unwrap();
        assert_eq!(
            arguments(&store.bind("fixture", "session", &token, None).unwrap()).unwrap(),
            arguments(&p).unwrap()
        );
    }

    #[test]
    fn inheritance_empty_and_explicit_capabilities_are_distinct() {
        vendetta_layers_testing::serve();
        let mut p = profile();
        assert_eq!(arguments(&p).unwrap(), Vec::<String>::new());
        p.skills = Some(vec![]);
        p.tools = Some(vec![]);
        assert_eq!(arguments(&p).unwrap(), ["--no-skills", "--no-tools"]);
        p.skills = Some(vec!["git-*".into(), "rust".into()]);
        p.tools = Some(vec!["read".into(), "bash".into()]);
        p.model = Some("openai/model".into());
        assert_eq!(
            arguments(&p).unwrap(),
            [
                "--skills=git-*,rust",
                "--tools=read,bash",
                "--model=openai/model"
            ]
        );
        p.tools = Some(vec!["read,bash".into()]);
        assert!(arguments(&p).is_err());
        assert!(
            serde_json::from_str::<Profile>(r#"{"name":"x","args":["--auto-approve"]}"#).is_err()
        );
    }

    #[test]
    fn snapshot_binding_is_exact_immutable_and_survives_reopen() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let root = dir.path().join("private");
        let p = profile();
        let token = {
            let mut store = Store::open(&root).unwrap();
            let token = store.prepare(&p).unwrap();
            assert!(store.bind("codex", "session", &token, None).is_err());
            let mut changed = p.clone();
            changed.tools = Some(vec![]);
            assert!(
                store
                    .bind("fixture", "session", &token, Some(&changed))
                    .is_err()
            );
            assert!(store.snapshots[0].sessions.is_empty());
            assert_eq!(
                store.bind("fixture", "session", &token, Some(&p)).unwrap(),
                p
            );
            token
        };
        let mut store = Store::open(&root).unwrap();
        assert_eq!(store.bind("fixture", "session", &token, None).unwrap(), p);
        let other = store.prepare(&p).unwrap();
        assert!(store.bind("fixture", "session", &other, None).is_err());
        assert!(store.snapshots[1].sessions.is_empty());
        assert!(store.bind("fixture", "session", "missing", None).is_err());
    }

    #[test]
    fn launch_guard_rejects_replacements_before_binding() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let root = dir.path().join("private");
        let mut store = Store::open(&root).unwrap();
        let p = profile();
        let token = store.prepare(&p).unwrap();
        let replacement = store.prepare(&p).unwrap();
        let server = "/tmp/socket,123,456,aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
        for (live_server, live_token, expected_server, expected_token) in [
            (server, replacement.as_str(), server, token.as_str()),
            (
                "/tmp/other,123,456,aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                token.as_str(),
                server,
                token.as_str(),
            ),
            (
                "/tmp/socket,123,457,aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                token.as_str(),
                server,
                token.as_str(),
            ),
            (
                "/tmp/socket,123,456,bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
                token.as_str(),
                server,
                token.as_str(),
            ),
            ("/tmp/socket", token.as_str(), "/tmp/socket", token.as_str()),
            (server, "", server, ""),
        ] {
            let result = verify_launch(live_server, live_token, expected_server, expected_token)
                .and_then(|()| store.bind("fixture", "session", live_token, Some(&p)));
            assert!(result.is_err());
            assert!(
                store
                    .snapshots
                    .iter()
                    .all(|snapshot| snapshot.sessions.is_empty())
            );
        }
        verify_launch(server, &token, server, &token).unwrap();
        assert_eq!(
            store.bind("fixture", "session", &token, Some(&p)).unwrap(),
            p
        );
    }

    #[test]
    fn corrupt_or_public_metadata_never_becomes_default() {
        vendetta_layers_testing::serve();
        use std::os::unix::fs::PermissionsExt;
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let root = dir.path().join("private");
        {
            Store::open(&root).unwrap().prepare(&profile()).unwrap();
        }
        fs::write(root.join("snapshots.json"), b"{").unwrap();
        assert!(Store::open(&root).is_err());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Store::open(&root).is_err());
    }

    #[test]
    fn profile_settings_reject_duplicate_names() {
        let mut settings = Settings {
            profiles: vec![profile()],
        };
        settings.validate().unwrap();
        settings.profiles.push(profile());
        assert!(settings.validate().is_err());
    }
}
