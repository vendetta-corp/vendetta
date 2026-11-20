//! Launch profiles: provider-tagged launch flags kept for a process across restore.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(super) const MARKER: &str = "VENDETTA_SESSION_PROFILE";
const LIMIT: usize = 4096;
const MAX_BYTES: u64 = 16 * 1024 * 1024;

use crate::agents::providers::registry::{self, Harness};
pub(crate) use vendetta_protocol::Profile;

/// `profile`, checked as text and against its harness's declaration: a
/// harness with session profiles, only the tools it declares when it
/// declares them, and its own rules.
pub(crate) fn validate(profile: &Profile) -> Result<&'static Harness> {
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
    harness.plugin.check_profile(profile)?;
    Ok(harness)
}

pub(super) fn arguments(profile: &Profile) -> Result<Vec<String>> {
    let harness = validate(profile)?;
    let mut args = harness
        .plugin
        .profile_arguments(profile.skills.as_deref(), profile.tools.as_deref());
    if let Some(model) = &profile.model {
        args.push(format!("--model={model}"));
    }
    Ok(args)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    token: String,
    provider: String,
    profile: Profile,
    sessions: Vec<String>,
}

fn token_valid(token: &str) -> bool {
    token.len() == 36
        && token.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// Read only the capability marker; never retain credentials or other environment values.
pub(crate) fn process_marker(pid: u32, start: &str) -> Option<String> {
    if start.is_empty() || crate::agents::discovery::process_start(pid) != start {
        return None;
    }
    // A process's environment is the one it started with: read once per
    // lifetime, not on every listing.
    type Markers = HashMap<(u32, String), Option<String>>;
    static MARKERS: std::sync::Mutex<Option<Markers>> = std::sync::Mutex::new(None);
    let key = (pid, start.to_owned());
    if let Some(marker) = MARKERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(|markers| markers.get(&key))
    {
        return marker.clone();
    }
    let raw = vendetta_protocol::process::environment(pid)?;
    if crate::agents::discovery::process_start(pid) != start {
        return None;
    }
    let prefix = format!("{MARKER}=");
    let marker = raw.split(|b| *b == 0).find_map(|part| {
        part.strip_prefix(prefix.as_bytes())
            .map(|value| String::from_utf8_lossy(value).into_owned())
    });
    let mut markers = MARKERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let markers = markers.get_or_insert_with(HashMap::new);
    // Bounded: lifetimes that ended are forgotten all at once.
    if markers.len() >= LIMIT {
        markers.clear();
    }
    markers.insert(key, marker.clone());
    marker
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
        let uid = vendetta_protocol::process::uid();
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
                    crate::agents::providers::safe_session_id(session)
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
        let nonce = vendetta_protocol::process::uuid()?;
        let temporary = self.dir.join(format!("{nonce}.tmp"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temporary)?;
        let result = (|| -> Result<()> {
            file.write_all(&raw)?;
            file.sync_all()?;
            fs::rename(&temporary, self.dir.join("snapshots.json"))?;
            File::open(&self.dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    fn prepare(&mut self, profile: &Profile) -> Result<String> {
        validate(profile)?;
        ensure!(
            self.snapshots.len() < LIMIT,
            "Session profile snapshot capacity reached; refusing an untracked launch"
        );
        let token = vendetta_protocol::process::uuid()?;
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
                && crate::agents::providers::safe_session_id(session),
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
pub(crate) fn verify_launch(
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
        crate::chooser::history::server_parts(expected_server)
            .is_some_and(|(_, _, _, boot)| boot.is_some())
            && server == expected_server,
        "Agent server does not match the expected launch"
    );
    Ok(())
}

pub(crate) fn bind(
    provider: &str,
    session: &str,
    token: &str,
    expected: Option<&Profile>,
) -> Result<Profile> {
    Store::open(&directory())?.bind(provider, session, token, expected)
}

pub(super) fn restore(entry: &crate::chooser::history::Entry) -> Result<Option<(String, Profile)>> {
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
        .then(|| crate::chooser::history::session_profile_marker(provider, session))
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
            provider: id("omp"),
            skills: None,
            tools: None,
            model: None,
        }
    }

    fn id(id: &str) -> vendetta_protocol::ProviderId {
        vendetta_protocol::ProviderId::new(id).unwrap()
    }

    #[test]
    fn claude_native_flags_and_unsupported_capabilities_fail_closed() {
        let mut p = Profile {
            provider: id("claude"),
            ..profile()
        };
        assert!(arguments(&p).unwrap().is_empty());
        p.skills = Some(vec![]);
        p.tools = Some(vec![]);
        p.model = Some("sonnet".into());
        assert_eq!(
            arguments(&p).unwrap(),
            ["--disable-slash-commands", "--tools=", "--model=sonnet"]
        );
        p.tools = Some(vec!["Read".into(), "Bash".into()]);
        assert_eq!(arguments(&p).unwrap()[1], "--tools=Read,Bash");
        p.skills = Some(vec!["git-*".into()]);
        assert!(arguments(&p).is_err());
        p.skills = None;
        for tool in [
            "read",
            "Bash(*)",
            "mcp__server__tool",
            "*",
            "UnknownTool",
            "default",
        ] {
            p.tools = Some(vec![tool.into()]);
            assert!(arguments(&p).is_err(), "{tool}");
        }
        for field in ["plugins", "mcp_config", "allowedTools", "permission_mode"] {
            let mut value = serde_json::json!({"name":"native","provider":"claude"});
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
    fn claude_snapshot_preserves_flags_and_rejects_provider_and_capability_changes() {
        let dir = crate::test_support::tempdir().unwrap();
        let root = dir.path().join("private");
        let p = Profile {
            provider: id("claude"),
            skills: Some(vec![]),
            tools: Some(vec!["Read".into()]),
            model: Some("sonnet".into()),
            ..profile()
        };
        let token = {
            let mut store = Store::open(&root).unwrap();
            let token = store.prepare(&p).unwrap();
            assert!(store.bind("omp", "session", &token, Some(&p)).is_err());
            let changed = Profile {
                model: Some("opus".into()),
                ..p.clone()
            };
            assert!(
                store
                    .bind("claude", "session", &token, Some(&changed))
                    .is_err()
            );
            assert!(store.snapshots[0].sessions.is_empty());
            store.bind("claude", "session", &token, Some(&p)).unwrap();
            token
        };
        let mut store = Store::open(&root).unwrap();
        assert_eq!(
            arguments(&store.bind("claude", "session", &token, None).unwrap()).unwrap(),
            arguments(&p).unwrap()
        );
    }

    #[test]
    fn inheritance_empty_and_explicit_capabilities_are_distinct() {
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
        let dir = crate::test_support::tempdir().unwrap();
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
                    .bind("omp", "session", &token, Some(&changed))
                    .is_err()
            );
            assert!(store.snapshots[0].sessions.is_empty());
            assert_eq!(store.bind("omp", "session", &token, Some(&p)).unwrap(), p);
            token
        };
        let mut store = Store::open(&root).unwrap();
        assert_eq!(store.bind("omp", "session", &token, None).unwrap(), p);
        let other = store.prepare(&p).unwrap();
        assert!(store.bind("omp", "session", &other, None).is_err());
        assert!(store.snapshots[1].sessions.is_empty());
        assert!(store.bind("omp", "session", "missing", None).is_err());
    }

    #[test]
    fn launch_guard_rejects_replacements_before_binding() {
        let dir = crate::test_support::tempdir().unwrap();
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
                .and_then(|()| store.bind("omp", "session", live_token, Some(&p)));
            assert!(result.is_err());
            assert!(
                store
                    .snapshots
                    .iter()
                    .all(|snapshot| snapshot.sessions.is_empty())
            );
        }
        verify_launch(server, &token, server, &token).unwrap();
        assert_eq!(store.bind("omp", "session", &token, Some(&p)).unwrap(), p);
    }

    #[test]
    fn corrupt_or_public_metadata_never_becomes_default() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_support::tempdir().unwrap();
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
