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
    let configured = config.master.tmux_socket();
    let resolve =
        |path: &std::path::Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    ensure!(
        resolve(&configured) == resolve(socket),
        "Personal hub is scoped to its configured master socket"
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
    let snapshot = crate::scheduling::snapshot()?;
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
    crate::scheduling::hub_mark(&config, keys, status)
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
            !config.master.project.trim().is_empty(),
            "personal_hub requires master.project"
        );
    }
    Ok(())
}
pub fn snapshot(config: &Config) -> Result<Value> {
    call(config, "snapshot", &json!({}))
}

/// Checks an owner's task edit from a plugin and returns the hub `mutate`
/// request. Only plain task fields change. A snooze sets `snoozed_until` alone,
/// so it never moves a deadline or start, and a title arrives with explicit
/// dates so the hub never reads dates out of its words. Edits name the task's
/// current hash, so a stale view conflicts instead of overwriting.
pub(crate) fn plugin_mutation(request: &Value) -> Result<Value> {
    const FIELDS: [&str; 8] = [
        "title",
        "details",
        "status",
        "priority",
        "scheduled",
        "deadline",
        "snoozed_until",
        "project_ids",
    ];
    let object = request
        .as_object()
        .context("Task change must be an object")?;
    ensure!(
        object.keys().all(|key| matches!(
            key.as_str(),
            "id" | "expected_hash" | "mutation_id" | "patch"
        )),
        "Unsupported task change field"
    );
    let text = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let mutation_id = text("mutation_id").context("Task changes need a mutation ID")?;
    ensure!(mutation_id.len() <= 128, "Task mutation ID is too long");
    let patch = object
        .get("patch")
        .and_then(Value::as_object)
        .filter(|patch| !patch.is_empty())
        .context("Task change needs a patch")?;
    ensure!(
        patch.keys().all(|key| FIELDS.contains(&key.as_str())),
        "Task changes may only edit title, notes, status, priority, dates, snooze, and projects"
    );
    let id = text("id");
    match id {
        Some(_) => ensure!(
            text("expected_hash").is_some(),
            "Editing a task needs its current hash"
        ),
        None => {
            ensure!(
                object.get("expected_hash").is_none(),
                "A new task has no hash"
            );
            ensure!(patch.contains_key("title"), "A new task needs a title");
        }
    }
    if let Some(title) = patch.get("title") {
        let title = title.as_str().map(str::trim).unwrap_or_default();
        ensure!(
            !title.is_empty() && title.len() <= 1024,
            "Task titles are 1 to 1024 bytes"
        );
        ensure!(
            patch.contains_key("scheduled") && patch.contains_key("deadline"),
            "A title change states its dates explicitly"
        );
    }
    if let Some(details) = patch.get("details") {
        ensure!(
            details
                .as_str()
                .is_some_and(|details| details.len() <= 16 * 1024),
            "Task notes are up to 16 KiB of text"
        );
    }
    if patch.contains_key("snoozed_until") {
        ensure!(
            patch.len() == 1,
            "Snoozing changes nothing else, never the deadline"
        );
    }
    if let Some(status) = patch.get("status") {
        ensure!(
            matches!(
                status.as_str(),
                Some("open" | "in_progress" | "blocked" | "done" | "canceled")
            ),
            "Invalid task status"
        );
    }
    if let Some(priority) = patch.get("priority") {
        ensure!(
            matches!(
                priority.as_str(),
                Some("low" | "normal" | "high" | "urgent")
            ),
            "Invalid task priority"
        );
    }
    if let Some(projects) = patch.get("project_ids") {
        // Muxscope project names, which match hub project IDs where both exist.
        ensure!(
            projects.as_array().is_some_and(|projects| {
                projects.len() <= 8
                    && projects.iter().all(|project| {
                        project.as_str().is_some_and(|project| {
                            (1..=128).contains(&project.len())
                                && !project.chars().any(char::is_control)
                        })
                    })
            }),
            "Task projects are up to 8 names of 1 to 128 bytes"
        );
    }
    for key in ["scheduled", "deadline", "snoozed_until"] {
        if let Some(value) = patch.get(key) {
            ensure!(
                value.is_null() || value.is_string() || value.is_object(),
                "Invalid {key}"
            );
        }
    }
    let mut mutation = json!({"mutation_id": mutation_id, "patch": patch});
    if let Some(id) = id {
        mutation["id"] = json!(id);
        mutation["expected_hash"] = json!(text("expected_hash"));
    }
    Ok(mutation)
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
        config.master.project = "exact-master".into();
        config.master.socket = Some(directory.path().join("owned.sock"));
        (directory, config)
    }

    #[test]
    fn plugin_task_changes_are_narrow_and_never_move_deadlines_on_snooze() {
        let edit = |patch: Value| {
            plugin_mutation(
                &json!({"id":"task_a","expected_hash":"h","mutation_id":"m","patch":patch}),
            )
        };
        let accepted = edit(json!({"status":"done"})).unwrap();
        assert_eq!(
            accepted,
            json!({"id":"task_a","expected_hash":"h","mutation_id":"m","patch":{"status":"done"}})
        );
        edit(json!({"snoozed_until":"2026-10-25T09:00:00Z"})).unwrap();
        edit(json!({"title":"Call","scheduled":null,"deadline":{"date":"2026-10-30"}})).unwrap();
        edit(json!({"priority":"urgent"})).unwrap();
        edit(json!({"project_ids":["xdealer"]})).unwrap();
        edit(json!({"project_ids":[]})).unwrap();
        edit(json!({"details":"- one\n- two"})).unwrap();
        edit(json!({"details":""})).unwrap();
        for patch in [
            json!({"details":null}),
            json!({"details":"x".repeat(16 * 1024 + 1)}),
            json!({"project_ids":"xdealer"}),
            json!({"project_ids":[""]}),
            json!({"project_ids":["a\nb"]}),
            json!({"project_ids":[1]}),
            json!({"snoozed_until":"2026-10-25T09:00:00Z","deadline":null}),
            json!({"title":"Finish tomorrow"}),
            json!({"status":"deleted"}),
            json!({"priority":"critical"}),
            json!({"reminder_times":[]}),
            json!({"raw_text":"x"}),
            json!({"revision":3}),
            json!({}),
        ] {
            assert!(edit(patch.clone()).is_err(), "{patch}");
        }
        assert!(
            plugin_mutation(&json!({"id":"task_a","mutation_id":"m","patch":{"status":"done"}}))
                .is_err(),
            "an edit without its hash could overwrite a newer task"
        );
        assert!(plugin_mutation(&json!({"mutation_id":"m","patch":{"status":"open"}})).is_err());
        assert!(
            plugin_mutation(&json!({"patch":{"title":"x","scheduled":null,"deadline":null}}))
                .is_err()
        );
        assert_eq!(
            plugin_mutation(
                &json!({"mutation_id":"n","patch":{"title":"x","scheduled":null,"deadline":null}})
            )
            .unwrap(),
            json!({"mutation_id":"n","patch":{"title":"x","scheduled":null,"deadline":null}})
        );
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
        config.master.project = "master".into();
        config.master.socket = Some("/tmp/owned-test-socket".into());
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
