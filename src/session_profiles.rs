use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(crate) const MARKER: &str = "MUXSCOPE_SESSION_PROFILE";
const LIMIT: usize = 4096;
const MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub profiles: Vec<Profile>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Omp,
    Claude,
}

impl Provider {
    /// The configured launch default when it supports profiles, otherwise OMP.
    pub fn preferred() -> Self {
        match crate::harnesses::default_provider() {
            muxscope_protocol::Provider::Claude => Self::Claude,
            _ => Self::Omp,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Omp => "omp",
            Self::Claude => "claude",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub description: String,
    pub provider: Provider,
    pub skills: Option<Vec<String>>,
    pub tools: Option<Vec<String>>,
    pub model: Option<String>,
}

fn text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.profiles.len() <= 100, "Too many session profiles");
        let mut names = HashSet::new();
        for profile in &self.profiles {
            profile.validate()?;
            ensure!(
                names.insert(&profile.name),
                "Duplicate session profile name"
            );
        }
        Ok(())
    }
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        ensure!(text(&self.name, 128), "Invalid session profile name");
        if self.provider == Provider::Claude {
            ensure!(
                self.skills.as_ref().is_none_or(Vec::is_empty),
                "Claude skills support inheritance or [] (disable all skills and commands), not an allowlist"
            );
            if let Some(tools) = &self.tools {
                ensure!(
                    tools.iter().all(|tool| matches!(
                        tool.as_str(),
                        "Agent"
                            | "Artifact"
                            | "AskUserQuestion"
                            | "Bash"
                            | "CronCreate"
                            | "CronDelete"
                            | "CronList"
                            | "Edit"
                            | "EndConversation"
                            | "EnterPlanMode"
                            | "EnterWorktree"
                            | "ExitPlanMode"
                            | "ExitWorktree"
                            | "Glob"
                            | "Grep"
                            | "ListAgents"
                            | "ListMcpResourcesTool"
                            | "LSP"
                            | "Monitor"
                            | "NotebookEdit"
                            | "PowerShell"
                            | "PushNotification"
                            | "Read"
                            | "ReadMcpResourceTool"
                            | "RemoteTrigger"
                            | "ReportFindings"
                            | "ScheduleWakeup"
                            | "SendFeedback"
                            | "SendMessage"
                            | "SendUserFile"
                            | "ShareOnboardingGuide"
                            | "Skill"
                            | "SubagentHandback"
                            | "TaskCreate"
                            | "TaskGet"
                            | "TaskList"
                            | "TaskOutput"
                            | "TaskStop"
                            | "TaskUpdate"
                            | "TodoWrite"
                            | "ToolSearch"
                            | "WaitForMcpServers"
                            | "WebFetch"
                            | "WebSearch"
                            | "Workflow"
                            | "Write"
                    )),
                    "Claude tools must be documented native built-in names, not unknown tools, permission rules, patterns or MCP tools"
                );
            }
        }
        ensure!(
            self.description.len() <= 1024 && !self.description.chars().any(char::is_control),
            "Invalid session profile description"
        );
        for values in [&self.skills, &self.tools].into_iter().flatten() {
            ensure!(values.len() <= 128, "Too many profile capabilities");
            let mut seen = HashSet::new();
            for value in values {
                ensure!(
                    text(value, 256)
                        && !value.contains(',')
                        && !value.starts_with('-')
                        && seen.insert(value),
                    "Invalid or duplicate profile capability"
                );
            }
        }
        if let Some(model) = &self.model {
            ensure!(
                text(model, 256) && !model.starts_with('-'),
                "Invalid profile model"
            );
        }
        Ok(())
    }

    pub(crate) fn arguments(&self) -> Result<Vec<String>> {
        self.validate()?;
        let mut args = Vec::new();
        if self.provider == Provider::Claude {
            if self.skills.is_some() {
                args.push("--disable-slash-commands".into());
            }
            if let Some(tools) = &self.tools {
                args.push(format!("--tools={}", tools.join(",")));
            }
        } else {
            for (values, flag, disabled) in [
                (&self.skills, "--skills", "--no-skills"),
                (&self.tools, "--tools", "--no-tools"),
            ] {
                if let Some(values) = values {
                    if values.is_empty() {
                        args.push(disabled.into());
                    } else {
                        args.push(format!("{flag}={}", values.join(",")));
                    }
                }
            }
        }
        if let Some(model) = &self.model {
            args.push(format!("--model={model}"));
        }
        Ok(args)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    token: String,
    socket: String,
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
    if start.is_empty() || crate::codex::process_start(pid) != start {
        return None;
    }
    let raw = fs::read(format!("/proc/{pid}/environ")).ok()?;
    if crate::codex::process_start(pid) != start {
        return None;
    }
    let prefix = format!("{MARKER}=");
    raw.split(|b| *b == 0).find_map(|part| {
        part.strip_prefix(prefix.as_bytes())
            .map(|value| String::from_utf8_lossy(value).into_owned())
    })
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
        let uid = fs::metadata("/proc/self")?.uid();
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
            .custom_flags(0x20000 | 0x800)
            .open(dir.join("lock"))?;
        private_file(&lock, uid)?;
        lock.lock()?;
        let snapshots: Vec<Snapshot> = match OpenOptions::new()
            .read(true)
            .custom_flags(0x20000 | 0x800)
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
                    && snapshot.provider == snapshot.profile.provider.as_str()
                    && Path::new(&snapshot.socket).is_absolute(),
                "Invalid session profile snapshot identity"
            );
            snapshot.profile.validate()?;
            for session in &snapshot.sessions {
                ensure!(
                    crate::providers::safe_session_id(session)
                        && sessions.insert((&snapshot.socket, &snapshot.provider, session)),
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
        let nonce = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
        let temporary = self.dir.join(format!("{}.tmp", nonce.trim()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(0x20000)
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

    fn prepare(&mut self, socket: &str, profile: &Profile) -> Result<String> {
        profile.validate()?;
        ensure!(
            Path::new(socket).is_absolute(),
            "Profile launch requires an absolute socket identity"
        );
        ensure!(
            self.snapshots.len() < LIMIT,
            "Session profile snapshot capacity reached; refusing an untracked launch"
        );
        let token = fs::read_to_string("/proc/sys/kernel/random/uuid")?
            .trim()
            .to_owned();
        ensure!(token_valid(&token), "Invalid snapshot token");
        self.snapshots.push(Snapshot {
            token: token.clone(),
            socket: socket.into(),
            provider: profile.provider.as_str().into(),
            profile: profile.clone(),
            sessions: Vec::new(),
        });
        self.save()?;
        Ok(token)
    }

    fn bind(
        &mut self,
        socket: &str,
        provider: &str,
        session: &str,
        token: &str,
        expected: Option<&Profile>,
    ) -> Result<Profile> {
        ensure!(
            muxscope_protocol::Provider::parse(provider)
                .is_some_and(crate::providers::supports_session_profiles)
                && token_valid(token)
                && crate::providers::safe_session_id(session),
            "Invalid session profile binding identity"
        );
        let index = self
            .snapshots
            .iter()
            .position(|s| s.token == token && s.socket == socket && s.provider == provider)
            .context("Required launch profile snapshot is missing; refusing default restore")?;
        let snapshot = &self.snapshots[index];
        ensure!(
            expected.is_none_or(|profile| *profile == snapshot.profile),
            "Session profiles are immutable after launch"
        );
        ensure!(
            !self.snapshots.iter().any(|s| s.socket == socket
                && s.provider == provider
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
    crate::hooks::directory().join("session-profiles")
}

pub(crate) fn prepare(socket: &Path, profile: &Profile) -> Result<String> {
    Store::open(&directory())?.prepare(socket.to_str().context("Non-UTF8 tmux socket")?, profile)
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
        crate::history::server_parts(expected_server).is_some_and(|(_, _, _, boot)| boot.is_some())
            && server == expected_server,
        "Agent server does not match the expected launch"
    );
    Ok(())
}

pub(crate) fn bind(
    server: &str,
    provider: &str,
    session: &str,
    token: &str,
    expected: Option<&Profile>,
) -> Result<Profile> {
    Store::open(&directory())?.bind(
        crate::history::server_namespace(server),
        provider,
        session,
        token,
        expected,
    )
}

pub(crate) fn restore(entry: &crate::history::Entry) -> Result<Option<(String, Profile)>> {
    lookup(
        entry.namespace(),
        &entry.provider,
        &entry.session_id,
        entry.session_profile_id.as_deref(),
    )
}

pub(crate) fn lookup(
    server: &str,
    provider: &str,
    session: &str,
    marker: Option<&str>,
) -> Result<Option<(String, Profile)>> {
    let saved_marker = marker
        .is_none()
        .then(|| crate::history::session_profile_marker(server, provider, session))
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
    let socket = crate::history::server_namespace(server);
    let token = marker.map(str::to_owned).or_else(|| {
        store
            .snapshots
            .iter()
            .find(|s| {
                s.socket == socket
                    && s.provider == provider
                    && s.sessions.iter().any(|id| id == session)
            })
            .map(|s| s.token.clone())
    });
    token
        .map(|token| {
            let profile = store.bind(socket, provider, session, &token, None)?;
            Ok((token, profile))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        Profile {
            name: "limited".into(),
            ..Profile::default()
        }
    }

    #[test]
    fn claude_native_flags_and_unsupported_capabilities_fail_closed() {
        let mut p = Profile {
            provider: Provider::Claude,
            ..profile()
        };
        assert!(p.arguments().unwrap().is_empty());
        p.skills = Some(vec![]);
        p.tools = Some(vec![]);
        p.model = Some("sonnet".into());
        assert_eq!(
            p.arguments().unwrap(),
            ["--disable-slash-commands", "--tools=", "--model=sonnet"]
        );
        p.tools = Some(vec!["Read".into(), "Bash".into()]);
        assert_eq!(p.arguments().unwrap()[1], "--tools=Read,Bash");
        p.skills = Some(vec!["git-*".into()]);
        assert!(p.arguments().is_err());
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
            assert!(p.arguments().is_err(), "{tool}");
        }
        for field in ["plugins", "mcp_config", "allowedTools", "permission_mode"] {
            let mut value = serde_json::json!({"name":"native","provider":"claude"});
            value[field] = serde_json::json!([]);
            assert!(serde_json::from_value::<Profile>(value).is_err());
        }
        let legacy: Profile = serde_json::from_str(r#"{"name":"legacy"}"#).unwrap();
        assert_eq!(legacy.provider, Provider::Omp);
    }

    #[test]
    fn claude_snapshot_preserves_flags_and_rejects_provider_and_capability_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("private");
        let p = Profile {
            provider: Provider::Claude,
            skills: Some(vec![]),
            tools: Some(vec!["Read".into()]),
            model: Some("sonnet".into()),
            ..profile()
        };
        let token = {
            let mut store = Store::open(&root).unwrap();
            let token = store.prepare("/tmp/socket", &p).unwrap();
            assert!(
                store
                    .bind("/tmp/socket", "omp", "session", &token, Some(&p))
                    .is_err()
            );
            let changed = Profile {
                model: Some("opus".into()),
                ..p.clone()
            };
            assert!(
                store
                    .bind("/tmp/socket", "claude", "session", &token, Some(&changed))
                    .is_err()
            );
            assert!(store.snapshots[0].sessions.is_empty());
            store
                .bind("/tmp/socket", "claude", "session", &token, Some(&p))
                .unwrap();
            token
        };
        let mut store = Store::open(&root).unwrap();
        assert_eq!(
            store
                .bind("/tmp/socket", "claude", "session", &token, None)
                .unwrap()
                .arguments()
                .unwrap(),
            p.arguments().unwrap()
        );
    }

    #[test]
    fn inheritance_empty_and_explicit_capabilities_are_distinct() {
        let mut p = profile();
        assert_eq!(p.arguments().unwrap(), Vec::<String>::new());
        p.skills = Some(vec![]);
        p.tools = Some(vec![]);
        assert_eq!(p.arguments().unwrap(), ["--no-skills", "--no-tools"]);
        p.skills = Some(vec!["git-*".into(), "rust".into()]);
        p.tools = Some(vec!["read".into(), "bash".into()]);
        p.model = Some("openai/model".into());
        assert_eq!(
            p.arguments().unwrap(),
            [
                "--skills=git-*,rust",
                "--tools=read,bash",
                "--model=openai/model"
            ]
        );
        p.tools = Some(vec!["read,bash".into()]);
        assert!(p.arguments().is_err());
        assert!(
            serde_json::from_str::<Profile>(r#"{"name":"x","args":["--auto-approve"]}"#).is_err()
        );
    }

    #[test]
    fn snapshot_binding_is_exact_immutable_and_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("private");
        let p = profile();
        let token = {
            let mut store = Store::open(&root).unwrap();
            let token = store.prepare("/tmp/socket", &p).unwrap();
            assert!(
                store
                    .bind("/tmp/other", "omp", "session", &token, None)
                    .is_err()
            );
            assert!(
                store
                    .bind("/tmp/socket", "codex", "session", &token, None)
                    .is_err()
            );
            let mut changed = p.clone();
            changed.tools = Some(vec![]);
            assert!(
                store
                    .bind("/tmp/socket", "omp", "session", &token, Some(&changed))
                    .is_err()
            );
            assert!(store.snapshots[0].sessions.is_empty());
            assert_eq!(
                store
                    .bind("/tmp/socket", "omp", "session", &token, Some(&p))
                    .unwrap(),
                p
            );
            token
        };
        let mut store = Store::open(&root).unwrap();
        assert_eq!(
            store
                .bind("/tmp/socket", "omp", "session", &token, None)
                .unwrap(),
            p
        );
        let other = store.prepare("/tmp/socket", &p).unwrap();
        assert!(
            store
                .bind("/tmp/socket", "omp", "session", &other, None)
                .is_err()
        );
        assert!(store.snapshots[1].sessions.is_empty());
        assert!(
            store
                .bind("/tmp/socket", "omp", "session", "missing", None)
                .is_err()
        );
    }

    #[test]
    fn launch_guard_rejects_replacements_before_binding() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("private");
        let mut store = Store::open(&root).unwrap();
        let p = profile();
        let token = store.prepare("/tmp/socket", &p).unwrap();
        let replacement = store.prepare("/tmp/socket", &p).unwrap();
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
                .and_then(|()| store.bind("/tmp/socket", "omp", "session", live_token, Some(&p)));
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
            store
                .bind("/tmp/socket", "omp", "session", &token, Some(&p))
                .unwrap(),
            p
        );
    }

    #[test]
    fn corrupt_or_public_metadata_never_becomes_default() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("private");
        {
            Store::open(&root)
                .unwrap()
                .prepare("/tmp/socket", &profile())
                .unwrap();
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
