//! Terminal titles and Codex conversation names.

use muxscope_protocol::Provider;
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Default)]
pub struct Titles {
    offset: u64,
    names: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    thread_name: String,
}

pub fn choose(terminal: &str, conversation: Option<&str>, project: &str, cwd: &str) -> String {
    let terminal = terminal
        .trim_start_matches(|c: char| c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c))
        .trim();
    let directory = Path::new(cwd)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let generic = terminal.is_empty()
        || [project, directory, "codex", "omp"]
            .iter()
            .any(|name| terminal.eq_ignore_ascii_case(name));
    if generic {
        conversation
            .filter(|s| !s.is_empty())
            .unwrap_or(terminal)
            .into()
    } else {
        terminal.into()
    }
}

pub use muxscope_protocol::omp_title as omp;

/// A pane's title as its program set it, or empty: tmux titles every pane
/// with the host's name until its program sets one.
pub fn terminal(title: &str) -> &str {
    let host = host_name();
    let trimmed = title.trim();
    if !host.is_empty() && (trimmed == host || host.split('.').next() == Some(trimmed)) {
        ""
    } else {
        title
    }
}

pub(crate) fn host_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let mut buffer = [0u8; 256];
        // SAFETY: gethostname writes at most the buffer's length into it.
        if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
            return String::new();
        }
        let end = buffer
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(buffer.len());
        String::from_utf8_lossy(&buffer[..end]).into_owned()
    })
}

/// Claude Code's terminal title without the status glyph it leads with and
/// cycles while working (✳ ✢ ✶ ✻ ✽ ·); the state icon already shows that.
pub fn claude(terminal: &str) -> String {
    let mut title = terminal.trim();
    while let Some(rest) = title
        .strip_prefix(|c: char| "✳✱✢✶✻✽·*".contains(c))
        .and_then(|rest| rest.strip_prefix(' '))
    {
        title = rest.trim_start();
    }
    if title.is_empty() {
        terminal.trim().to_owned()
    } else {
        title.to_owned()
    }
}

/// Read only title/header metadata, after verifying the exact conversation on
/// the same open file. A pane's OSC title is not conversation-owned metadata.
pub(crate) fn conversation(
    path: &Path,
    provider: Provider,
    id: &str,
    indexes: &mut HashMap<std::path::PathBuf, Option<Titles>>,
) -> Option<String> {
    if !crate::providers::safe_session_id(id) {
        return None;
    }
    let mut file = File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    crate::providers::session_metadata_file(&mut file, provider, id)?;
    let title = match provider {
        Provider::Omp => crate::providers::omp::conversation_title(&mut file, id)?,
        Provider::Codex => crate::providers::codex::conversation_title(path, id, indexes)?,
        _ => return None,
    };
    (!title.is_empty() && title.len() <= 4096 && !title.chars().any(char::is_control))
        .then_some(title)
}

impl Titles {
    pub fn refresh(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        if file.metadata()?.len() < self.offset {
            self.offset = 0;
            self.names.clear();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file.take(8 * 1024 * 1024));
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line)? > 0 {
            // Don't consume an entry that Codex is still writing.
            if !line.ends_with(b"\n") {
                break;
            }
            self.offset += line.len() as u64;
            if let Ok(entry) = serde_json::from_slice::<Entry>(&line) {
                self.names.insert(
                    entry.id,
                    entry
                        .thread_name
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            line.clear();
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&str> {
        self.names
            .get(id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn tmux_default_titles_are_no_title() {
        let host = host_name();
        assert!(!host.is_empty());
        assert_eq!(terminal(host), "");
        assert_eq!(terminal(&format!(" {host} ")), "");
        assert_eq!(terminal(&format!("✳ {host}")), format!("✳ {host}"));
        assert_eq!(terminal("Fix the build"), "Fix the build");
    }

    #[test]
    fn codex_titles_require_matching_header_and_use_exact_index_identity() {
        let dir = crate::test_support::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let path = sessions.join("rollout-first.jsonl");
        std::fs::write(
            &path,
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"first\",\"cwd\":\"/work\"}}\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("session_index.jsonl"),
            "{\"id\":\"first\",\"thread_name\":\"Original name\"}\n{\"id\":\"other\",\"thread_name\":\"Other conversation\"}\n{\"id\":\"first\",\"thread_name\":\"Renamed conversation\"}\n").unwrap();
        let mut indexes = HashMap::new();
        assert_eq!(
            conversation(&path, Provider::Codex, "first", &mut indexes).as_deref(),
            Some("Renamed conversation")
        );
        assert_eq!(
            conversation(&path, Provider::Codex, "other", &mut indexes),
            None
        );
        assert_eq!(
            conversation(&path, Provider::Omp, "first", &mut indexes),
            None
        );
        // A refresh has one consistent index snapshot, while each transcript
        // must still match its requested ID. The next refresh sees renames.
        std::fs::write(
            dir.path().join("session_index.jsonl"),
            "{\"id\":\"first\",\"thread_name\":\"Next refresh name\"}\n",
        )
        .unwrap();
        assert_eq!(
            conversation(&path, Provider::Codex, "first", &mut indexes).as_deref(),
            Some("Renamed conversation")
        );
        let other_path = sessions.join("rollout-other.jsonl");
        std::fs::write(
            &other_path,
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"other\",\"cwd\":\"/work\"}}\n",
        )
        .unwrap();
        assert_eq!(
            conversation(&other_path, Provider::Codex, "other", &mut indexes).as_deref(),
            Some("Other conversation")
        );
        assert_eq!(
            conversation(&path, Provider::Codex, "first", &mut HashMap::new()).as_deref(),
            Some("Next refresh name")
        );
        std::fs::write(
            &path,
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"other\",\"cwd\":\"/work\"}}\n",
        )
        .unwrap();
        assert_eq!(
            conversation(&path, Provider::Codex, "first", &mut indexes),
            None
        );
    }

    #[test]
    fn title_size_is_bounded_without_truncating_metadata_into_a_valid_record() {
        let file = tempfile::NamedTempFile::new().unwrap();
        for size in [4096, 4097] {
            std::fs::write(
                file.path(),
                format!(
                    "{}\n",
                    serde_json::json!({
                        "type":"session","id":"first","cwd":"/work","title":"x".repeat(size)
                    })
                ),
            )
            .unwrap();
            let title = conversation(file.path(), Provider::Omp, "first", &mut HashMap::new());
            if size == 4096 {
                assert_eq!(title, Some("x".repeat(size)));
            } else {
                assert_eq!(title, None);
            }
        }
    }
    #[test]
    fn exact_omp_title_slot_precedes_header_and_never_reads_message_titles() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"title","title":"Deploy profiles"})
        )
        .unwrap();
        writeln!(file, "{}", serde_json::json!({"type":"session","id":"first","cwd":"/work","title":"Implement profiles"})).unwrap();
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"message","title":"Not metadata"})
        )
        .unwrap();
        assert_eq!(
            conversation(file.path(), Provider::Omp, "first", &mut HashMap::new()).as_deref(),
            Some("Deploy profiles")
        );
        assert_eq!(
            conversation(file.path(), Provider::Omp, "second", &mut HashMap::new()),
            None
        );
        assert_eq!(
            conversation(file.path(), Provider::Codex, "first", &mut HashMap::new()),
            None
        );
        assert_eq!(
            conversation(file.path(), Provider::Omp, "", &mut HashMap::new()),
            None
        );
    }

    #[test]
    fn exact_title_metadata_fails_closed_and_allows_header_fallback() {
        let file = tempfile::NamedTempFile::new().unwrap();
        for (contents, expected) in [
            (
                "{\"type\":\"session\",\"id\":\"first\",\"cwd\":\"/work\",\"title\":\"Header title\"}\n",
                Some("Header title"),
            ),
            (
                "{\"type\":\"title\",\"title\":\"\"}\n{\"type\":\"session\",\"id\":\"first\",\"cwd\":\"/work\",\"title\":\"Header title\"}\n",
                Some("Header title"),
            ),
            ("{\"type\":\"title\",\"title\":\"Unverified\"}\n", None),
            (
                "{\"type\":\"session\",\"id\":\"first\",\"cwd\":\"/work\",\"title\":\"Partial\"}",
                None,
            ),
            (
                "{\"type\":\"session\",\"id\":\"first\",\"cwd\":\"relative\",\"title\":\"Unsafe\"}\n",
                None,
            ),
            (
                "{\"type\":\"session\",\"id\":\"first\",\"cwd\":\"/work\",\"title\":\"Unsafe\\u001b[31m\"}\n",
                None,
            ),
            (
                "{\"type\":\"session\",\"id\":\"first\",\"cwd\":\"/work\"}\n{\"type\":\"message\",\"title\":\"Private\"}\n",
                None,
            ),
        ] {
            std::fs::write(file.path(), contents).unwrap();
            assert_eq!(
                conversation(file.path(), Provider::Omp, "first", &mut HashMap::new()).as_deref(),
                expected
            );
        }
        std::fs::write(file.path(), format!("{{\"type\":\"title\",\"title\":\"{}\"}}\n{{\"type\":\"session\",\"id\":\"first\",\"cwd\":\"/work\"}}\n", "x".repeat(2 * 1024 * 1024))).unwrap();
        assert_eq!(
            conversation(file.path(), Provider::Omp, "first", &mut HashMap::new()),
            None
        );
        assert_eq!(
            conversation(
                &file.path().with_extension("missing"),
                Provider::Omp,
                "first",
                &mut HashMap::new()
            ),
            None
        );
    }

    #[test]
    fn removes_omp_branding_and_spinner_but_preserves_title_content() {
        assert_eq!(omp("π ⠸ acme-art.shop"), "acme-art.shop");
        assert_eq!(omp("π acme-art.shop"), "acme-art.shop");
        assert_eq!(omp("\u{e22c} ⠋ Fix π calculation"), "Fix π calculation");
        assert_eq!(omp("Fix π calculation"), "Fix π calculation");
        assert_eq!(omp("π > Fix a > b comparison"), "Fix a > b comparison");
        assert_eq!(omp("> Fix a > b comparison"), "Fix a > b comparison");
    }
    #[test]
    fn claude_titles_drop_the_status_glyph_it_cycles() {
        assert_eq!(claude("✳ Fix the login form"), "Fix the login form");
        assert_eq!(claude("✻ Fix the login form"), "Fix the login form");
        assert_eq!(claude("· Fix the login form"), "Fix the login form");
        assert_eq!(claude("✳"), "✳");
        assert_eq!(claude("*nix tools"), "*nix tools");
        assert_eq!(claude("Fix ✳ glyphs"), "Fix ✳ glyphs");
    }
    #[test]
    fn prefers_custom_osc_titles_but_uses_conversation_name_for_project_spinners() {
        assert_eq!(
            choose(
                "⠏ project",
                Some("Fix authentication"),
                "project",
                "/work/project"
            ),
            "Fix authentication"
        );
        assert_eq!(
            choose(
                "Deploying staging",
                Some("Fix authentication"),
                "project",
                "/work/project"
            ),
            "Deploying staging"
        );
        assert_eq!(
            choose("⠏ project", None, "project", "/work/project"),
            "project"
        );
    }
    #[test]
    fn follows_automatic_names_and_renames_without_consuming_partial_entries() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "{{\"id\":\"thread\",\"thread_name\":\"First name\"}}").unwrap();
        let mut titles = Titles::default();
        titles.refresh(file.path()).unwrap();
        assert_eq!(titles.get("thread"), Some("First name"));
        write!(file, "{{\"id\":\"thread\",\"thread_name\":\"New title\"").unwrap();
        titles.refresh(file.path()).unwrap();
        assert_eq!(titles.get("thread"), Some("First name"));
        writeln!(file, "}}").unwrap();
        titles.refresh(file.path()).unwrap();
        assert_eq!(titles.get("thread"), Some("New title"));
    }
}
