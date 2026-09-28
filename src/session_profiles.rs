use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(crate) const MARKER: &str = "MUXSCOPE_AGENT_LAUNCH";
const LIMIT: usize = 4096;
const MAX_BYTES: u64 = 16 * 1024 * 1024;

pub const PROVIDERS: &[&str] = &["omp", "codex", "claude", "opencode"];

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub provider: String,
    pub name: Option<String>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            provider: "omp".into(),
            name: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProfileInfo {
    pub name: Option<String>,
    pub label: String,
    pub description: String,
    pub source: String,
}

fn text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        Self::validate_identity(&self.provider, self.name.as_deref())
    }

    fn validate_identity(provider: &str, name: Option<&str>) -> Result<()> {
        ensure!(PROVIDERS.contains(&provider), "Unknown native provider");
        if let Some(name) = name {
            ensure!(text(name, 128), "Invalid native agent name");
            ensure!(
                provider == "omp",
                "This provider supports only its native default"
            );
        }
        Ok(())
    }

    pub(crate) fn metadata_provider(value: &serde_json::Value) -> Option<&str> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Identity<'a> {
            provider: &'a str,
            #[serde(borrow)]
            name: Option<&'a str>,
        }
        let identity = Identity::deserialize(value).ok()?;
        Self::validate_identity(identity.provider, identity.name).ok()?;
        Some(identity.provider)
    }

    pub(crate) fn arguments(&self) -> Result<Vec<String>> {
        self.validate()?;
        Ok(self
            .name
            .iter()
            .map(|name| format!("--agent={name}"))
            .collect())
    }

    pub(crate) fn available(
        &self,
        cwd: &Path,
        executable: &Path,
        policy: crate::harnesses::LaunchPolicy<'_>,
        environment: &std::collections::BTreeMap<String, String>,
    ) -> Result<()> {
        self.validate()?;
        if self.name.is_some() {
            ensure!(
                omp_catalog(executable, cwd, policy, environment)?
                    .iter()
                    .any(|item| item.name == self.name),
                "Selected native agent is unavailable in this working directory"
            );
        }
        Ok(())
    }
}

pub fn discover(
    provider: &str,
    cwd: &Path,
    tmux: &crate::tmux::Tmux,
    session: Option<&str>,
) -> Result<Vec<ProfileInfo>> {
    ensure!(PROVIDERS.contains(&provider), "Unknown native provider");
    ensure!(
        cwd.is_absolute() && cwd.is_dir(),
        "Discovery requires an existing absolute directory"
    );
    let mut profiles = vec![ProfileInfo {
        name: None,
        label: "default".into(),
        description: "Native harness defaults".into(),
        source: provider.into(),
    }];
    if provider == "omp" {
        let policy = crate::harnesses::policy(provider)?;
        let environment = tmux.launch_environment(session)?;
        let executable = crate::tmux::provider_executable(provider, cwd, &environment)?;
        profiles.extend(omp_catalog(&executable, cwd, policy, &environment)?);
    }
    Ok(profiles)
}

#[derive(Deserialize)]
struct Catalog {
    version: u32,
    agents: Vec<NativeAgent>,
}

#[derive(Deserialize)]
struct NativeAgent {
    name: String,
    description: String,
    source: String,
    disabled: bool,
}

fn parse_catalog(raw: &[u8]) -> Result<Vec<ProfileInfo>> {
    let catalog: Catalog =
        serde_json::from_slice(raw).context("Invalid native OMP agent catalog")?;
    ensure!(
        catalog.version == 1,
        "Unsupported native OMP catalog version"
    );
    ensure!(
        catalog.agents.len() <= LIMIT,
        "Native OMP catalog exceeds record limit"
    );
    let mut names = HashSet::new();
    let mut profiles = Vec::new();
    for agent in catalog.agents {
        ensure!(
            text(&agent.name, 128)
                && text(&agent.source, 1024)
                && agent.description.len() <= 4096
                && names.insert(agent.name.clone()),
            "Invalid or duplicate native OMP agent metadata"
        );
        if !agent.disabled {
            profiles.push(ProfileInfo {
                label: agent.name.clone(),
                name: Some(agent.name),
                description: agent.description,
                source: agent.source,
            });
        }
    }
    Ok(profiles)
}
/// Profile bootstrap flags must precede the native subcommand.
fn catalog_arguments(arguments: &[String]) -> Result<(Vec<&str>, Vec<&str>)> {
    let mut bootstrap = Vec::new();
    let mut discovery = Vec::new();
    let mut args = arguments.iter().map(String::as_str).peekable();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        let flag = arg.split_once('=').map_or(arg, |(flag, _)| flag);
        let target = match flag {
            "--profile" => &mut bootstrap,
            "--config"
            | "--extension"
            | "-e"
            | "--hook"
            | "--cwd"
            | "--plugin-dir"
            | "--trusted-extension" => &mut discovery,
            "--no-extensions" => {
                discovery.push(arg);
                continue;
            }
            "--alias" => anyhow::bail!("Native agent discovery cannot use a launch alias"),
            // Native string flags consume even flag-looking values. Do not
            // mistake a literal prompt or model value for a discovery input.
            "--add-dir"
            | "--mode"
            | "--fork"
            | "--provider"
            | "--model"
            | "--smol"
            | "--slow"
            | "--prewalk-into"
            | "--plan-yolo-into"
            | "--max-time"
            | "--service-tier"
            | "--api-key"
            | "--system-prompt"
            | "--system-prompt-template"
            | "--append-system-prompt"
            | "--provider-session-id"
            | "--prompt-cache-key"
            | "--session-dir"
            | "--models"
            | "--tools"
            | "--thinking"
            | "--export"
            | "--skills"
            | "--approval-mode"
            | "--agent" => {
                if !arg.contains('=') {
                    args.next().context("Native launch flag requires a value")?;
                }
                continue;
            }
            _ => {
                if !arg.contains('=') && args.peek().is_some_and(|next| !next.starts_with('-')) {
                    args.next();
                }
                continue;
            }
        };
        if let Some(value) = arg.strip_prefix("-e=") {
            target.extend(["--extension", value]);
        } else if arg.contains('=') {
            target.push(arg);
        } else {
            target.push(if arg == "-e" { "--extension" } else { arg });
            target.push(
                args.next()
                    .context("Native discovery flag requires a value")?,
            );
        }
    }
    Ok((bootstrap, discovery))
}

fn omp_catalog(
    executable: &Path,
    cwd: &Path,
    policy: crate::harnesses::LaunchPolicy<'_>,
    environment: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<ProfileInfo>> {
    use std::{
        os::{fd::OwnedFd, unix::net::UnixStream},
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    const OUTPUT_LIMIT: usize = 1024 * 1024;
    let (mut reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    let mut command = Command::new(executable);
    let (bootstrap, discovery) = catalog_arguments(policy.arguments)?;
    command.args(bootstrap).args(["agents", "list", "--json"]);
    command.args(discovery).arg("--cwd").arg(cwd);
    command.env_clear().envs(environment);
    for assignment in policy.environment {
        let (key, value) = assignment
            .split_once('=')
            .context("Invalid harness environment")?;
        command.env(key, value);
    }
    command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(OwnedFd::from(writer)))
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .context("Cannot run native OMP agent discovery")?;
    // Drop the parent's writer before waiting for EOF.
    drop(command);
    let result = (|| -> Result<Vec<ProfileInfo>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut raw = Vec::new();
        let mut buffer = [0u8; 8192];
        let mut eof = false;
        loop {
            ensure!(
                Instant::now() < deadline,
                "Native OMP agent discovery timed out"
            );
            match reader.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(count) => {
                    ensure!(
                        raw.len() + count <= OUTPUT_LIMIT,
                        "Native OMP catalog exceeds output limit"
                    );
                    raw.extend_from_slice(&buffer[..count]);
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
            if let Some(status) = child.try_wait()? {
                ensure!(
                    status.success(),
                    "Native OMP discovery failed ({status}); native agents list support is required"
                );
                if eof {
                    return parse_catalog(&raw);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    result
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

/// Read only the native selection marker; never retain credentials or other environment values.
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
                    && PROVIDERS.contains(&snapshot.provider.as_str())
                    && snapshot.provider == snapshot.profile.provider
                    && Path::new(&snapshot.socket).is_absolute(),
                "Invalid session profile snapshot identity"
            );
            snapshot.profile.validate()?;
            for session in &snapshot.sessions {
                ensure!(
                    crate::tmux::safe_session_id(session)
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
            provider: profile.provider.clone(),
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
            PROVIDERS.contains(&provider)
                && token_valid(token)
                && crate::tmux::safe_session_id(session),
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
    crate::hooks::directory().join("native-launches")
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
        &entry.server,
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
            name: Some("limited".into()),
            ..Profile::default()
        }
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
            changed.name = None;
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
    fn every_provider_binding_is_isolated_and_durable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("private");
        let mut tokens = Vec::new();
        {
            let mut store = Store::open(&root).unwrap();
            for provider in PROVIDERS {
                let profile = Profile {
                    provider: (*provider).into(),
                    name: None,
                };
                let token = store.prepare("/tmp/socket", &profile).unwrap();
                for wrong in PROVIDERS.iter().filter(|wrong| *wrong != provider) {
                    assert!(
                        store
                            .bind("/tmp/socket", wrong, "same-id", &token, None)
                            .is_err()
                    );
                }
                assert_eq!(
                    store
                        .bind("/tmp/socket", provider, "same-id", &token, None)
                        .unwrap(),
                    profile
                );
                tokens.push(token);
            }
        }
        let mut store = Store::open(&root).unwrap();
        for (provider, token) in PROVIDERS.iter().zip(tokens) {
            assert_eq!(
                store
                    .bind("/tmp/socket", provider, "same-id", &token, None)
                    .unwrap(),
                Profile {
                    provider: (*provider).into(),
                    name: None
                }
            );
        }
    }

    #[test]
    fn catalog_filters_disabled_and_rejects_ambiguous_or_invalid_results() {
        let raw = br#"{"version":1,"agents":[
            {"name":"local","description":"Project agent","source":"project","filePath":"/tmp/agent.md","disabled":false},
            {"name":"hidden","description":"","source":"user","disabled":true}
        ]}"#;
        let profiles = parse_catalog(raw).unwrap();
        assert_eq!(
            profiles
                .iter()
                .map(|p| p.name.as_deref())
                .collect::<Vec<_>>(),
            [Some("local")]
        );
        assert_eq!(profiles[0].description, "Project agent");
        assert_eq!(profiles[0].source, "project");
        for invalid in [
            r#"{"version":2,"agents":[]}"#,
            r#"{"version":1,"agents":[{"name":"x","description":"","source":"project"}]}"#,
            r#"{"version":1,"agents":[{"name":"x","description":"","source":"project","disabled":false},{"name":"x","description":"","source":"user","disabled":false}]}"#,
            r#"{"version":1,"agents":[{"name":"","description":"","source":"user","disabled":false}]}"#,
        ] {
            assert!(parse_catalog(invalid.as_bytes()).is_err());
        }
    }

    #[test]
    fn default_only_providers_do_not_translate_omp_agents() {
        let dir = tempfile::tempdir().unwrap();
        let tmux = crate::tmux::Tmux {
            socket: dir.path().join("absent.socket"),
        };
        for provider in ["codex", "claude", "opencode"] {
            let profiles = discover(provider, dir.path(), &tmux, None).unwrap();
            assert_eq!(
                profiles
                    .iter()
                    .map(|p| p.name.as_deref())
                    .collect::<Vec<_>>(),
                [None]
            );
            assert!(
                Profile {
                    provider: provider.into(),
                    name: Some("limited".into())
                }
                .validate()
                .is_err()
            );
        }
        assert!(discover("unknown", dir.path(), &tmux, None).is_err());
        assert!(discover("omp", Path::new("relative"), &tmux, None).is_err());
    }

    fn catalog_fixture(body: &str) -> (tempfile::TempDir, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("omp");
        fs::write(&executable, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        (directory, executable)
    }

    #[test]
    fn discovery_accepts_complete_success_only_and_bounds_output() {
        let policy = crate::harnesses::LaunchPolicy {
            arguments: &[],
            environment: &[],
        };
        let (directory, executable) = catalog_fixture(
            r#"printf '%s\n' '{"version":1,"agents":[{"name":"native","description":"fixture","source":"project","disabled":false}]}'"#,
        );
        let profiles =
            omp_catalog(&executable, directory.path(), policy, &Default::default()).unwrap();
        assert_eq!(profiles[0].name.as_deref(), Some("native"));
        for body in [
            r#"printf '%s\n' '{"version":1,"agents":[]}'; exit 1"#,
            r#"printf '%s\n' '{"version":1,"agents":['"#,
            "while :; do printf '%8192s' x; done",
        ] {
            let (directory, executable) = catalog_fixture(body);
            assert!(
                omp_catalog(&executable, directory.path(), policy, &Default::default()).is_err()
            );
        }
    }

    #[test]
    fn discovery_deadline_terminates_a_silent_native_process() {
        let (directory, executable) = catalog_fixture("exec /bin/sleep 30");
        let start = std::time::Instant::now();
        assert!(
            omp_catalog(
                &executable,
                directory.path(),
                crate::harnesses::LaunchPolicy {
                    arguments: &[],
                    environment: &[]
                },
                &Default::default(),
            )
            .is_err()
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(15));
    }

    #[test]
    fn native_catalog_uses_global_or_selected_session_environment_not_master_profile() {
        struct Server(crate::tmux::Tmux);
        impl Drop for Server {
            fn drop(&mut self) {
                let _ = self.0.command().arg("kill-server").output();
            }
        }
        let (directory, executable) =
            catalog_fixture(r#"exec /bin/cat "$PI_CODING_AGENT_DIR/$OMP_PROFILE.json""#);
        for name in ["global", "muxscope-master", "project", "override"] {
            fs::write(directory.path().join(format!("{name}.json")),
                serde_json::to_vec(&serde_json::json!({
                    "version": 1,
                    "agents": [{"name": name, "description": "", "source": "fixture", "disabled": false}]
                })).unwrap()).unwrap();
        }
        let server = Server(crate::tmux::Tmux {
            socket: directory.path().join("tmux.socket"),
        });
        let started = server
            .0
            .command()
            .args([
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-P",
                "-F",
                "#{session_id}",
                "-s",
                "master",
                "--",
                "/bin/sleep",
                "60",
            ])
            .env("OMP_PROFILE", "global")
            .env("PI_CODING_AGENT_DIR", directory.path())
            .env("PI_CONFIG_FILES", "/global/config.yml")
            .output()
            .unwrap();
        assert!(started.status.success());
        let master = String::from_utf8(started.stdout).unwrap();
        let master = master.trim();
        server
            .0
            .call(&[
                "set-environment",
                "-t",
                master,
                "OMP_PROFILE",
                "muxscope-master",
            ])
            .unwrap();
        let project = server
            .0
            .call(&[
                "new-session",
                "-d",
                "-P",
                "-F",
                "#{session_id}",
                "-s",
                "project",
                "--",
                "/bin/sleep",
                "60",
            ])
            .unwrap();
        let project = project.trim();
        server
            .0
            .call(&["set-environment", "-t", project, "OMP_PROFILE", "project"])
            .unwrap();
        server
            .0
            .call(&["set-environment", "-r", "-t", project, "PI_CONFIG_FILES"])
            .unwrap();
        let policy = crate::harnesses::LaunchPolicy {
            arguments: &[],
            environment: &[],
        };
        for (session, expected) in [
            (None, "global"),
            (Some(master), "muxscope-master"),
            (Some(project), "project"),
        ] {
            let environment = server.0.launch_environment(session).unwrap();
            if session == Some(project) {
                assert!(!environment.contains_key("PI_CONFIG_FILES"));
            } else {
                assert_eq!(environment["PI_CONFIG_FILES"], "/global/config.yml");
            }
            let profiles =
                omp_catalog(&executable, directory.path(), policy, &environment).unwrap();
            assert_eq!(profiles[0].name.as_deref(), Some(expected));
        }
        let environment = server.0.launch_environment(Some(master)).unwrap();
        let overrides = ["OMP_PROFILE=override".to_owned()];
        let profiles = omp_catalog(
            &executable,
            directory.path(),
            crate::harnesses::LaunchPolicy {
                arguments: &[],
                environment: &overrides,
            },
            &environment,
        )
        .unwrap();
        assert_eq!(profiles[0].name.as_deref(), Some("override"));
        assert!(server.0.launch_environment(Some("$999999")).is_err());
    }
}
