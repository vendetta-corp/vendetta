//! Finding a conversation's saved session file and the provider executable.
use super::registry;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use vendetta_harness::wire::{Located, SessionProcess, SessionRef};

/// Puts a live agent's `entry`, whose transcript is known, in the directory its
/// conversation resumes in: its transcript's, where it was launched, wherever
/// its process has gone since, as into a worktree.
pub fn at_home(entry: &mut crate::agents::history::Entry) -> Result<()> {
    let now = std::mem::take(&mut entry.cwd);
    let found = recover_metadata(entry);
    if entry.cwd.is_empty() {
        entry.cwd = now;
    }
    found
}

/// A history entry's working directory and transcript, from the transcript
/// its harness finds for it. A harness whose transcript header holds the
/// directory a conversation resumes in (`transcript_cwd`) needs that exact
/// transcript and directory; others fill in what the entry lacks.
pub fn recover_metadata(entry: &mut crate::agents::history::Entry) -> Result<()> {
    let provider = vendetta_base::harnesses::id_of(&entry.provider);
    let Some(provider) = provider.filter(|provider| registry::capabilities(provider).transcripts)
    else {
        return Ok(());
    };
    if registry::capabilities(provider).transcript_cwd {
        let hint = (!entry.session_file.is_empty()).then(|| Path::new(&entry.session_file));
        let found = locate(provider, &entry.session_id, hint)?
            .context("The exact saved conversation is unavailable")?;
        // One given another folder since is recorded in the one it had.
        ensure!(
            entry.cwd.is_empty()
                || entry.cwd == found.cwd
                || crate::agents::folders::saved(provider, &entry.session_id)?.is_some(),
            "The saved working directory does not match its transcript"
        );
        entry.cwd = found.cwd;
        entry.session_file = found.path.to_string_lossy().into_owned();
        return Ok(());
    }
    if !entry.cwd.is_empty() {
        return Ok(());
    }
    if !entry.session_file.is_empty() {
        if let Ok(Some(found)) = locate(
            provider,
            &entry.session_id,
            Some(Path::new(&entry.session_file)),
        ) {
            entry.cwd = found.cwd;
        }
        return Ok(());
    }
    if let Some(found) = locate(provider, &entry.session_id, None)? {
        entry.cwd = found.cwd;
        entry.session_file = found.path.to_string_lossy().into_owned();
    }
    Ok(())
}

/// The transcript of `provider`'s conversation `id`, by `hint` or where the
/// harness keeps them, and the working directory it lives in: the one saved
/// for it (`agents::folders`), else the one its header names.
pub fn locate(provider: &str, id: &str, hint: Option<&Path>) -> Result<Option<Located>> {
    let mut found = began(provider, id, hint)?;
    if let Some(found) = &mut found
        && registry::capabilities(provider).transcript_cwd
        && let Some(cwd) = crate::agents::folders::saved(provider, id)?
    {
        found.cwd = cwd;
    }
    Ok(found)
}

/// [`locate`], but with the working directory the conversation began in.
pub fn began(provider: &str, id: &str, hint: Option<&Path>) -> Result<Option<Located>> {
    ensure!(
        registry::capabilities(provider).transcripts,
        "Unsupported transcript provider: {provider}"
    );
    crate::agents::harness_link::link(provider)?
        .get()
        .locate(&SessionRef {
            session_id: id.to_owned(),
            hint: hint.map(Path::to_path_buf),
        })
}

/// Whether nothing of `provider`'s conversation `id` is saved, in its
/// session folders or those of `pid`, a live process that ran it.
pub fn unsaved(provider: &str, id: &str, pid: u32) -> Result<bool> {
    crate::agents::harness_link::link(provider)?
        .get()
        .unsaved(&SessionProcess {
            session_id: id.to_owned(),
            pid,
        })
}

/// [`locate`]'s transcript.
pub fn resolve_session_file(
    provider: &str,
    id: &str,
    hint: Option<&Path>,
) -> Result<Option<PathBuf>> {
    Ok(locate(provider, id, hint)?.map(|found| found.path))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    #[cfg(test)]
    use crate::agents::harness::resume_arguments;
    #[cfg(test)]
    use std::fs;

    pub const CLAUDE_ID: &str = "977e0895-9d0d-429f-976b-2241cf573f0a";

    pub fn claude_record(cwd: &Path) -> serde_json::Value {
        serde_json::json!({
            "type":"user", "sessionId":CLAUDE_ID, "isSidechain":false,
            "cwd":cwd, "uuid":"message", "parentUuid":null,
            "message":{"role":"user","content":"synthetic"}
        })
    }

    pub fn exited_entry(cwd: &Path) -> crate::agents::history::Entry {
        crate::agents::history::Entry {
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
            background: Vec::new(),
            turn: None,
        }
    }

    #[test]
    fn unsafe_resume_values_are_rejected_without_a_shell_fallback() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "fixture".into();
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
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "fixture".into();
        entry.pid = std::process::id();
        entry.process_start = crate::agents::discovery::process_start(entry.pid);
        assert!(resume_arguments(&entry).is_err());
        // An old lifetime of this PID remains eligible, not the current process.
        entry.process_start = "0".into();
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", "thread-123"]
        );
        entry.exited = false;
        assert!(resume_arguments(&entry).is_err());
    }

    #[test]
    fn a_harness_resuming_from_its_file_uses_the_exact_saved_file_and_never_falls_back_from_a_missing_file()
     {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let session = dir.path().join("literal ; 'session'.jsonl");
        std::fs::write(&session, b"").unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "fixture".into();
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
    fn a_conversation_given_another_folder_lives_there_whatever_its_transcript_and_records_name() {
        use crate::agents::{folders, harnesses, history::Recorded as _};
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let strict = vendetta_layers_testing::STRICT;
        let id = "given-another-folder";
        let gone = dir.path().join("renamed").to_string_lossy().into_owned();
        let now = dir.path().to_string_lossy().into_owned();
        let session = dir.path().join("given.jsonl");
        let header = serde_json::json!({"type": "session", "id": id, "cwd": gone});
        fs::write(&session, format!("{header}\n")).unwrap();
        let file = session.to_str().unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = strict.into();
        entry.session_id = id.into();
        entry.session_file = file.into();
        entry.cwd.clone_from(&gone);
        let lives = || locate(strict, id, Some(&session)).unwrap().unwrap().cwd;
        // Read once before, as a history that is listed.
        assert!(entry.clone().recover(true));
        assert_eq!(lives(), gone);
        let refused = resume_arguments(&entry).unwrap_err().to_string();
        assert!(refused.contains("--cwd"), "{refused}");
        harnesses::verify_resume(strict, id, file, &gone).unwrap();

        assert!(folders::save(strict, id, &gone).is_err(), "it is not there");
        assert!(folders::save("fixture", id, &now).is_err());
        folders::save(strict, id, &now).unwrap();
        assert_eq!(lives(), now);
        assert_eq!(
            began(strict, id, Some(&session)).unwrap().unwrap().cwd,
            gone
        );
        harnesses::verify_resume(strict, id, file, &now).unwrap();
        assert!(harnesses::verify_resume(strict, id, file, &gone).is_err());
        // Its records and what was read of it before name the old one.
        let mut listed = entry.clone();
        assert!(listed.recover(true));
        assert_eq!(listed.cwd, now);
        recover_metadata(&mut entry).unwrap();
        assert_eq!(entry.cwd, now);
        resume_arguments(&entry).unwrap();

        folders::forget(&[vendetta_protocol::conversation_key("", strict, 0, "", id)]);
        assert_eq!(lives(), gone);
    }

    #[test]
    fn strict_recovery_needs_the_exact_transcript_and_its_directory() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let session = dir.path().join("strict session.jsonl");
        let header = serde_json::json!({"type": "session", "id": "thread-123", "cwd": dir.path()});
        fs::write(&session, format!("{header}\n")).unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = vendetta_layers_testing::STRICT.into();
        entry.session_file = session.to_string_lossy().into_owned();
        // The transcript's directory, and its exact path, fill in what is missing.
        entry.cwd.clear();
        recover_metadata(&mut entry).unwrap();
        assert_eq!(entry.cwd, dir.path().to_string_lossy());
        assert_eq!(
            Path::new(&entry.session_file),
            fs::canonicalize(&session).unwrap()
        );
        // Another directory than the transcript's is refused, and kept.
        entry.cwd = "/".into();
        assert!(recover_metadata(&mut entry).is_err());
        assert_eq!(entry.cwd, "/");
        // A conversation whose transcript is gone is gone.
        entry.cwd = dir.path().to_string_lossy().into_owned();
        fs::remove_file(&session).unwrap();
        assert!(recover_metadata(&mut entry).is_err());
    }

    #[test]
    fn recovery_reads_exact_fixture_header_after_title_slot_not_messages() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let session = dir.path().join("literal session.jsonl");
        let header = serde_json::json!({"type": "session", "id": "thread-123", "cwd": dir.path()});
        fs::write(&session, format!("{{\"type\":\"title\",\"title\":\"Not an identity\"}}\n{header}\nnot a JSON message\n")).unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "fixture".into();
        entry.session_file = session.to_string_lossy().into_owned();
        entry.cwd.clear();
        recover_metadata(&mut entry).unwrap();
        assert_eq!(entry.cwd, dir.path().to_string_lossy());
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", &entry.session_file]
        );
        let fixture = registry::get("fixture").unwrap().plugin;
        assert!(
            vendetta_harness::session_metadata(fixture, &session, "different-thread").is_none()
        );
        fs::remove_file(&session).unwrap();
        entry.cwd.clear();
        recover_metadata(&mut entry).unwrap();
        assert!(resume_arguments(&entry).is_err());
    }
}
