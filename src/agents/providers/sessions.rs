//! Finding a conversation's saved session file and the provider executable.
use super::{registry, session_layout, session_metadata, session_roots};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use vendetta_protocol::Provider;

pub(crate) fn recover_metadata(entry: &mut crate::chooser::history::Entry) -> Result<()> {
    let provider = Provider::parse(&entry.provider);
    if provider == Some(Provider::Claude) {
        return super::claude::recover_metadata(entry);
    }
    let Some(provider) =
        provider.filter(|provider| registry::capabilities(provider.as_str()).transcripts)
    else {
        return Ok(());
    };
    if !entry.cwd.is_empty() {
        return Ok(());
    }
    if !entry.session_file.is_empty() {
        if let Some((id, cwd)) =
            session_metadata(Path::new(&entry.session_file), provider, &entry.session_id)
        {
            entry.session_id = id;
            entry.cwd = cwd;
        }
        return Ok(());
    }
    let roots = session_roots(provider);
    if let Some((path, cwd)) = find_session_metadata(&roots, provider, &entry.session_id)? {
        entry.cwd = cwd;
        entry.session_file = path.to_string_lossy().into_owned();
    }
    Ok(())
}

pub(crate) fn resolve_session_file(
    provider: Provider,
    id: &str,
    hint: Option<&Path>,
) -> Result<Option<PathBuf>> {
    ensure!(
        crate::agents::providers::capabilities(provider.as_str()).transcripts,
        "Unsupported transcript provider: {provider}"
    );
    super::ensure_session_id(provider, id)?;
    if let Some(path) = hint {
        ensure!(
            path.is_absolute() && !path.to_string_lossy().chars().any(char::is_control),
            "Transcript path is not safe"
        );
        let path = fs::canonicalize(path).context("Transcript file is unavailable")?;
        ensure!(path.is_file(), "Transcript file is unavailable");
        ensure!(
            session_metadata(&path, provider, id).is_some(),
            "Transcript header does not match this conversation"
        );
        return Ok(Some(path));
    }
    find_session_metadata(&session_roots(provider), provider, id)
        .map(|found| found.map(|(path, _)| path))
}

pub(crate) fn find_session_metadata(
    roots: &[PathBuf],
    provider: Provider,
    id: &str,
) -> Result<Option<(PathBuf, String)>> {
    let layout = session_layout(provider, id);
    let Some(layout) =
        layout.filter(|_| crate::agents::providers::capabilities(provider.as_str()).transcripts)
    else {
        bail!("Unsupported transcript provider");
    };
    super::ensure_session_id(provider, id)?;
    let mut pending: Vec<_> = roots.iter().map(|root| (root.clone(), 0)).collect();
    let mut remaining = 50_000usize;
    let mut found: Option<(PathBuf, String)> = None;
    while let Some((directory, depth)) = pending.pop() {
        let Ok(files) = fs::read_dir(directory) else {
            continue;
        };
        for file in files.flatten() {
            ensure!(
                remaining > 0,
                "Too many session files to recover this history safely"
            );
            remaining -= 1;
            let Ok(kind) = file.file_type() else { continue };
            if kind.is_dir() && layout.descends(depth, &file.file_name()) {
                pending.push((file.path(), depth + 1));
            } else if kind.is_file()
                && file
                    .file_name()
                    .to_str()
                    .is_some_and(|name| layout.matches_file(name))
            {
                let Some((_, cwd)) = session_metadata(&file.path(), provider, id) else {
                    continue;
                };
                let path = fs::canonicalize(file.path())?;
                if let Some((previous, _)) = &found {
                    ensure!(
                        *previous == path,
                        "Multiple files match this exact conversation; cannot choose a saved session safely"
                    );
                } else {
                    found = Some((path, cwd));
                }
            }
        }
    }
    Ok(found)
}

pub(crate) fn provider_executable(provider: Provider, cwd: &Path) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            let candidate = cwd.join(directory).join(provider.as_str());
            if candidate.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            }) {
                return Ok(candidate);
            }
        }
    }
    bail!("The {provider} executable is not available in PATH")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::agents::providers::{resume_arguments, session_metadata_file};
    use std::fs::File;

    pub(crate) const CLAUDE_ID: &str = "977e0895-9d0d-429f-976b-2241cf573f0a";

    pub(crate) fn claude_record(cwd: &Path) -> serde_json::Value {
        serde_json::json!({
            "type":"user", "sessionId":CLAUDE_ID, "isSidechain":false,
            "cwd":cwd, "uuid":"message", "parentUuid":null,
            "message":{"role":"user","content":"synthetic"}
        })
    }

    #[test]
    fn claude_metadata_skips_native_prefix_and_rejects_untrusted_roots() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join(format!("{CLAUDE_ID}.jsonl"));
        let root = claude_record(dir.path());
        let prefix = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            serde_json::json!({"type":"last-prompt","sessionId":CLAUDE_ID,"lastPrompt":"not identity"}),
            serde_json::json!({"type":"agent-name","sessionId":CLAUDE_ID,"agentName":"Named fixture"}),
            serde_json::json!({"type":"queue-operation","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"summary","summary":"not identity"}),
            serde_json::json!({"type":"mode","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"permission-mode","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"atis-latch","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"system","subtype":"local_command","sessionId":CLAUDE_ID,
                "isSidechain":false,"cwd":dir.path(),"uuid":"local-menu"}),
            serde_json::json!({"type":"attachment","sessionId":CLAUDE_ID,
                "isSidechain":false,"cwd":dir.path(),"uuid":"native-attachment"}),
            serde_json::json!({"type":"file-history-snapshot","messageId":"not session identity"})
        );
        fs::write(&path, format!("{prefix}{root}\n")).unwrap();
        assert_eq!(
            session_metadata(&path, Provider::Claude, CLAUDE_ID),
            Some((CLAUDE_ID.into(), dir.path().to_string_lossy().into_owned()))
        );
        for (field, value) in [
            (
                "sessionId",
                serde_json::json!("11111111-1111-4111-8111-111111111111"),
            ),
            ("isSidechain", serde_json::json!(true)),
            ("isSidechain", serde_json::Value::Null),
            ("cwd", serde_json::json!("relative")),
            ("cwd", serde_json::json!("/tmp/control\n")),
        ] {
            let mut invalid = root.clone();
            invalid[field] = value;
            fs::write(&path, format!("{prefix}{invalid}\n{root}\n")).unwrap();
            assert!(
                session_metadata(&path, Provider::Claude, CLAUDE_ID).is_none(),
                "{field}"
            );
        }
        for contents in [
            format!("{prefix}{root}"),
            format!("{{malformed}}\n{root}\n"),
            format!(
                "{}\n{root}\n",
                serde_json::json!({"type":"queue-operation","sessionId":"11111111-1111-4111-8111-111111111111"})
            ),
            format!("{}{root}\n", "{\"type\":\"summary\"}\n".repeat(256)),
            format!(
                "{{\"type\":\"summary\",\"summary\":\"{}\"}}\n{root}\n",
                "x".repeat(2 * 1024 * 1024)
            ),
        ] {
            fs::write(&path, contents).unwrap();
            assert!(session_metadata(&path, Provider::Claude, CLAUDE_ID).is_none());
        }
    }

    #[test]
    fn claude_discovery_requires_exact_root_filename_and_unambiguous_identity() {
        let dir = crate::test_support::tempdir().unwrap();
        let project = dir.path().join("encoded-project");
        let subagents = project.join(CLAUDE_ID).join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        let record = format!("{}\n", claude_record(dir.path()));
        let nested = subagents.join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(&nested, &record).unwrap();
        fs::write(project.join(format!("prefix-{CLAUDE_ID}.jsonl")), &record).unwrap();
        let roots = [dir.path().to_owned()];
        assert!(
            find_session_metadata(&roots, Provider::Claude, CLAUDE_ID)
                .unwrap()
                .is_none()
        );
        assert!(resolve_session_file(Provider::Claude, CLAUDE_ID, Some(&nested)).is_err());
        let exact = project.join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(&exact, &record).unwrap();
        assert_eq!(
            find_session_metadata(&roots, Provider::Claude, CLAUDE_ID)
                .unwrap()
                .unwrap()
                .0,
            exact
        );
        assert!(find_session_metadata(&roots, Provider::Claude, "not-a-uuid").is_err());
        let copy = dir.path().join("other-project");
        fs::create_dir(&copy).unwrap();
        fs::write(copy.join(format!("{CLAUDE_ID}.jsonl")), record).unwrap();
        assert!(find_session_metadata(&roots, Provider::Claude, CLAUDE_ID).is_err());
    }

    pub(crate) fn exited_entry(cwd: &Path) -> crate::chooser::history::Entry {
        crate::chooser::history::Entry {
            server: "fixture".into(),
            boot: vendetta_ui_common::process::boot_id().into(),
            managed: false,
            pane: "%1".into(),
            tmux_session: "$1".into(),
            provider: "codex".into(),
            pid: u32::MAX,
            process_start: "1".into(),
            session_id: "thread-123".into(),
            session_profile_id: None,
            cwd: cwd.to_string_lossy().into_owned(),
            session_file: String::new(),
            exited: true,
            state: crate::agents::discovery::State::Idle,
            activity: None,
            detail: String::new(),
            updated_ms: 0,
            title: String::new(),
            project: String::new(),
            tab: String::new(),
        }
    }

    #[test]
    fn unsafe_resume_values_are_rejected_without_a_shell_fallback() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut entry = exited_entry(dir.path());
        for id in [
            "",
            "--last",
            ";",
            "thread;new-session",
            "thread\nother",
            "/tmp/thread",
        ] {
            entry.session_id = id.into();
            assert!(resume_arguments(&entry).is_err(), "{id:?}");
        }
        entry.session_id = "thread-123".into();
        entry.cwd = dir.path().join("missing").to_string_lossy().into_owned();
        assert!(resume_arguments(&entry).is_err());
        entry.cwd = dir.path().to_string_lossy().into_owned();
        entry.provider = "unknown".into();
        assert!(resume_arguments(&entry).is_err());
    }

    #[test]
    fn stale_exited_flag_cannot_resume_a_live_process() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut entry = exited_entry(dir.path());
        entry.pid = std::process::id();
        entry.process_start = crate::agents::discovery::process_start(entry.pid);
        assert!(resume_arguments(&entry).is_err());
        // An old lifetime of this PID remains eligible, not the current process.
        entry.process_start = "0".into();
        assert_eq!(resume_arguments(&entry).unwrap(), ["resume", "thread-123"]);
        entry.exited = false;
        assert!(resume_arguments(&entry).is_err());
    }

    #[test]
    fn omp_uses_the_exact_saved_file_and_never_falls_back_from_a_missing_file() {
        let dir = crate::test_support::tempdir().unwrap();
        let session = dir.path().join("literal ; 'session'.jsonl");
        std::fs::write(&session, b"").unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "omp".into();
        entry.session_file = session.to_string_lossy().into_owned();
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", &entry.session_file]
        );
        entry.session_id.clear();
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", &entry.session_file]
        );
        std::fs::remove_file(&session).unwrap();
        assert!(resume_arguments(&entry).is_err());
        entry.session_file.clear();
        assert!(resume_arguments(&entry).is_err());
        entry.session_id = "thread-123".into();
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", "thread-123"]
        );
    }

    #[test]
    fn recovery_reads_exact_omp_header_after_title_slot_not_messages() {
        let dir = crate::test_support::tempdir().unwrap();
        let session = dir.path().join("literal session.jsonl");
        let header = serde_json::json!({"type": "session", "id": "thread-123", "cwd": dir.path()});
        fs::write(&session, format!("{{\"type\":\"title\",\"title\":\"Not an identity\"}}\n{header}\nnot a JSON message\n")).unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "omp".into();
        entry.session_file = session.to_string_lossy().into_owned();
        entry.cwd.clear();
        recover_metadata(&mut entry).unwrap();
        assert_eq!(entry.cwd, dir.path().to_string_lossy());
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", &entry.session_file]
        );
        assert!(session_metadata(&session, Provider::Omp, "different-thread").is_none());
        assert!(session_metadata(&session, Provider::Codex, "thread-123").is_none());
        fs::remove_file(&session).unwrap();
        entry.cwd.clear();
        recover_metadata(&mut entry).unwrap();
        assert!(resume_arguments(&entry).is_err());
    }

    #[test]
    fn session_header_requires_a_complete_record_on_the_opened_file() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("original.jsonl");
        let exact = serde_json::json!({"type":"session","id":"exact","cwd":dir.path()});
        fs::write(&path, exact.to_string()).unwrap();
        assert!(session_metadata(&path, Provider::Omp, "exact").is_none());
        fs::write(&path, format!("{exact}\n")).unwrap();
        let mut opened = File::open(&path).unwrap();
        let replacement = dir.path().join("replacement.jsonl");
        fs::write(
            &replacement,
            format!(
                "{}\n",
                serde_json::json!({"type":"session","id":"other","cwd":dir.path()})
            ),
        )
        .unwrap();
        fs::rename(replacement, &path).unwrap();
        assert_eq!(
            session_metadata_file(&mut opened, Provider::Omp, "exact"),
            Some(("exact".into(), dir.path().to_string_lossy().into_owned()))
        );
        assert!(session_metadata(&path, Provider::Omp, "exact").is_none());
    }

    #[test]
    fn recovery_requires_exact_header_identity_and_rejects_ambiguous_copies() {
        let dir = crate::test_support::tempdir().unwrap();
        let root = dir.path().join("sessions/2026/09/13");
        fs::create_dir_all(&root).unwrap();
        let candidate = root.join("rollout-time-thread-123.jsonl");
        let wrong = serde_json::json!({"type": "session_meta", "payload": {"id": "another-thread", "cwd": dir.path()}});
        fs::write(&candidate, format!("{wrong}\n")).unwrap();
        let roots = [dir.path().join("sessions")];
        assert!(
            find_session_metadata(&roots, Provider::Codex, "thread-123")
                .unwrap()
                .is_none()
        );
        let exact = serde_json::json!({"type": "session_meta", "payload": {"id": "thread-123", "cwd": dir.path(), "instructions": "x".repeat(96 * 1024)}});
        fs::write(&candidate, format!("{exact}\nnot a JSON message\n")).unwrap();
        assert_eq!(
            find_session_metadata(&roots, Provider::Codex, "thread-123").unwrap(),
            Some((candidate.clone(), dir.path().to_string_lossy().into_owned()))
        );
        fs::write(
            root.join("rollout-copy-thread-123.jsonl"),
            format!("{exact}\n"),
        )
        .unwrap();
        assert!(find_session_metadata(&roots, Provider::Codex, "thread-123").is_err());
    }
}
