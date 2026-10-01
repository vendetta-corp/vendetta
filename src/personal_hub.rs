//! JSON-only local vault adapter. No shell, credentials, or independent daemon.
use crate::config::Config;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::fd::AsRawFd,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub executable: PathBuf,
    pub vault: PathBuf,
    pub poll_seconds: u64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            executable: "personal-hub".into(),
            vault: PathBuf::new(),
            poll_seconds: 3,
        }
    }
}
pub fn configured(config: &Config) -> bool {
    config.personal_hub.enabled
}
pub(crate) fn load_config() -> Result<Config> {
    Config::load(crate::master_start::config_path().map(ToOwned::to_owned))
}

pub(crate) fn ensure_socket(config: &Config, socket: &std::path::Path) -> Result<()> {
    let configured = config
        .messaging
        .socket
        .as_deref()
        .context("Missing configured hub socket")?;
    let resolve =
        |path: &std::path::Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    ensure!(
        resolve(configured) == resolve(socket),
        "Personal hub is scoped to its configured messaging socket"
    );
    Ok(())
}

pub(crate) fn unique_master<'a>(agents: &'a [Value], project: &str) -> Result<Option<&'a Value>> {
    ensure!(!project.is_empty(), "No configured master project");
    let mut found = None;
    for agent in agents
        .iter()
        .filter(|agent| agent["project"].as_str() == Some(project))
    {
        ensure!(
            ["process_key", "pane"]
                .iter()
                .all(|key| agent[*key].as_str().is_some_and(|s| !s.is_empty())),
            "Master lacks exact process/pane identity"
        );
        if let Some(previous) = found {
            let previous: &Value = previous;
            if previous["process_key"] == agent["process_key"]
                && previous["pane"] == agent["pane"]
                && previous["session_id"] == agent["session_id"]
                && previous["provider"] == agent["provider"]
            {
                continue;
            }
            bail!("Multiple configured master agents; refusing ambiguous hub dispatch");
        }
        ensure!(
            agent["session_id"].as_str().is_some_and(|s| !s.is_empty()),
            "Master lacks durable conversation identity"
        );
        found = Some(agent);
    }
    Ok(found)
}

pub fn reminder_status(
    config: &Config,
    socket: &std::path::Path,
    provider: &str,
    session_id: &str,
    key: &str,
) -> Result<Option<String>> {
    ensure_socket(config, socket)?;
    let snapshot = crate::scheduling::snapshot(socket)?;
    Ok(snapshot.records.into_iter().find_map(|record| {
        let hub = record.schedule.hub?;
        if hub.vault == config.personal_hub.vault
            && hub.kind == "reminder"
            && hub.key == key
            && record.schedule.provider == provider
            && record.schedule.session_id.as_deref() == Some(session_id)
        {
            hub.delivery
        } else {
            None
        }
    }))
}

pub fn mark_reminders(socket: &std::path::Path, keys: &[String], status: &str) -> Result<()> {
    let config = load_config()?;
    ensure_socket(&config, socket)?;
    crate::scheduling::hub_mark(&config, socket, keys, status)
}
pub(crate) fn validate(config: &Config) -> Result<()> {
    let settings = &config.personal_hub;
    ensure!(
        (1..=3600).contains(&settings.poll_seconds),
        "personal_hub.poll_seconds must be 1..3600"
    );
    if settings.enabled {
        ensure!(
            settings.vault.is_absolute(),
            "personal_hub.vault must be absolute"
        );
        ensure!(
            !settings.executable.as_os_str().is_empty(),
            "personal_hub.executable is empty"
        );
        ensure!(
            !config.messaging.master_project.trim().is_empty(),
            "personal_hub requires messaging.master_project"
        );
        ensure!(
            config.messaging.socket.is_some(),
            "personal_hub requires messaging.socket"
        );
    }
    Ok(())
}
pub fn snapshot(config: &Config) -> Result<Value> {
    call(config, "snapshot", &json!({}))
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn nonblocking(pipe: &impl AsRawFd) -> Result<()> {
    unsafe extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let fd = pipe.as_raw_fd();
    let flags = unsafe { fcntl(fd, 3) };
    ensure!(
        flags >= 0 && unsafe { fcntl(fd, 4, flags | 0x800) } >= 0,
        "Could not bound personal hub pipe"
    );
    Ok(())
}
fn drain(pipe: &mut impl Read, output: &mut Vec<u8>) -> Result<bool> {
    let mut bytes = [0; 8192];
    // A bounded batch prevents a continuously writing child starving the deadline.
    for _ in 0..32 {
        match pipe.read(&mut bytes) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                ensure!(
                    output.len() + count <= MAX_BYTES,
                    "Personal hub response exceeds 8 MiB"
                );
                output.extend_from_slice(&bytes[..count]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}
pub fn call(config: &Config, operation: &str, request: &Value) -> Result<Value> {
    ensure!(configured(config), "Personal hub is disabled");
    validate(config)?;
    ensure!(
        request.is_object(),
        "Personal hub request must be an object"
    );
    ensure!(
        matches!(
            operation,
            "snapshot"
                | "scan"
                | "mutate"
                | "resolve"
                | "context"
                | "record-change"
                | "reminders"
                | "validate-reminder"
                | "acknowledge-reminder"
        ),
        "Unknown personal hub operation"
    );
    let input = serde_json::to_vec(request)?;
    ensure!(
        input.len() <= MAX_BYTES,
        "Personal hub request exceeds 8 MiB"
    );
    let mut child = Process(
        Command::new(&config.personal_hub.executable)
            .arg("--vault")
            .arg(&config.personal_hub.vault)
            .arg(operation)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Start personal hub adapter")?,
    );
    let stdin = child.0.stdin.take().context("Missing hub stdin")?;
    let mut stdout = child.0.stdout.take().context("Missing hub stdout")?;
    let mut stderr = child.0.stderr.take().context("Missing hub stderr")?;
    nonblocking(&stdin)?;
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    let mut stdin = Some(stdin);
    let mut written = 0;
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        ensure!(
            Instant::now() < deadline,
            "Personal hub operation timed out; mutation outcome may be uncertain"
        );
        if let Some(pipe) = stdin.as_mut() {
            match pipe.write(&input[written..]) {
                Ok(count) => written += count,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error).context("Write personal hub request"),
            }
            if written == input.len() {
                stdin = None;
            }
        }
        let out_done = drain(&mut stdout, &mut output)?;
        let err_done = drain(&mut stderr, &mut errors)?;
        if out_done
            && err_done
            && let Some(status) = child.0.try_wait()?
        {
            if !status.success() {
                bail!(
                    "Personal hub {operation} failed: {}",
                    String::from_utf8_lossy(if output.is_empty() { &errors } else { &output })
                );
            }
            let value: Value =
                serde_json::from_slice(&output).context("Invalid personal hub JSON response")?;
            ensure!(value.is_object(), "Personal hub response must be an object");
            ensure!(value.get("error").is_none(), "Personal hub error: {value}");
            return Ok(value);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn executable_fixture(body: &str) -> (tempfile::TempDir, Config) {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("hub adapter");
        std::fs::write(
            &executable,
            format!("#!/usr/bin/python3\nimport json, sys\n{body}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = Config::default();
        config.personal_hub.enabled = true;
        config.personal_hub.executable = executable;
        config.personal_hub.vault = directory.path().join("vault with spaces;literal");
        config.messaging.master_project = "exact-master".into();
        config.messaging.socket = Some(directory.path().join("owned.sock"));
        (directory, config)
    }

    #[test]
    fn adapter_uses_literal_arguments_and_reports_mutation_failure_without_retry() {
        let (directory, config) = executable_fixture(
            "request = json.load(sys.stdin)\nassert sys.argv[1] == '--vault'\nassert sys.argv[3] == 'mutate'\nassert request['patch']['title'] == 'literal; $(not executed)'\nwith open(sys.argv[2] + '.calls', 'a') as log: log.write('once\\n')\nprint(json.dumps({'error': {'code':'conflict','message':'source changed'}}))\nsys.exit(2)",
        );
        let error = call(
            &config,
            "mutate",
            &json!({"mutation_id":"owned","patch":{"title":"literal; $(not executed)"}}),
        )
        .unwrap_err();
        assert!(error.to_string().contains("conflict"));
        let calls = directory.path().join("vault with spaces;literal.calls");
        assert_eq!(std::fs::read_to_string(calls).unwrap(), "once\n");
    }

    #[test]
    fn malformed_or_non_object_adapter_response_is_not_empty_success() {
        for body in [
            "json.load(sys.stdin)\nprint('not-json')",
            "json.load(sys.stdin)\nprint('[]')",
        ] {
            let (_directory, config) = executable_fixture(body);
            assert!(snapshot(&config).is_err());
        }
    }

    #[test]
    fn exact_master_selection_rejects_ambiguity_and_missing_session_identity() {
        let first = json!({"project":"master","process_key":"p1","pane":"%1","session_id":"one"});
        let second = json!({"project":"master","process_key":"p2","pane":"%2","session_id":"two"});
        assert!(unique_master(&[first.clone(), second], "master").is_err());
        assert!(
            unique_master(&[json!({"project":"worker"})], "master")
                .unwrap()
                .is_none()
        );
        assert!(unique_master(&[json!({"project":"master","session_id":null})], "master").is_err());
        let duplicate_observation = [first.clone(), first];
        assert_eq!(
            unique_master(&duplicate_observation, "master")
                .unwrap()
                .unwrap()["session_id"],
            "one"
        );
    }
    #[test]
    fn activation_requires_exact_master_scope() {
        let mut config = Config::default();
        assert!(!configured(&config));
        config.personal_hub.enabled = true;
        config.personal_hub.vault = "/vault".into();
        assert!(validate(&config).is_err());
        config.messaging.master_project = "master".into();
        config.messaging.socket = Some("/tmp/owned-test-socket".into());
        assert!(validate(&config).is_ok());
        config.personal_hub.poll_seconds = 0;
        assert!(validate(&config).is_err());
    }
    #[test]
    fn disabled_adapter_never_spawns() {
        assert!(
            snapshot(&Config::default())
                .unwrap_err()
                .to_string()
                .contains("disabled")
        );
    }
    #[test]
    fn oversized_response_fails_instead_of_truncating() {
        let mut output = vec![0; MAX_BYTES];
        assert!(drain(&mut &b"x"[..], &mut output).is_err());
        assert_eq!(output.len(), MAX_BYTES);
    }
}
