//! Terminal titles: what a pane's own program set, never the host's name.

/// A pane's title as its program set it, or empty: tmux titles every pane
/// with the host's name until its program sets one.
pub(crate) fn terminal(title: &str) -> &str {
    let host = host_name();
    let trimmed = title.trim();
    if !host.is_empty() && (trimmed == host || host.split('.').next() == Some(trimmed)) {
        ""
    } else {
        title
    }
}

pub(super) fn host_name() -> &'static str {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use vendetta_harness::served::TitleIndex;

    /// Conversation `id`'s title, as its harness reads it from `path`.
    fn conversation(path: &std::path::Path, provider: &str, id: &str) -> Option<String> {
        crate::agents::harness_link::link(provider)
            .unwrap()
            .get()
            .titles(&[vendetta_harness::wire::TitleQuery {
                session_id: id.into(),
                path: path.into(),
            }])
            .unwrap()
            .titles
            .remove(id)
    }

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
            let title = conversation(file.path(), "omp", "first");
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
            conversation(file.path(), "omp", "first").as_deref(),
            Some("Deploy profiles")
        );
        assert_eq!(conversation(file.path(), "omp", "second"), None);
        assert_eq!(conversation(file.path(), "claude", "first"), None);
        assert_eq!(conversation(file.path(), "omp", ""), None);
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
                conversation(file.path(), "omp", "first").as_deref(),
                expected
            );
        }
        std::fs::write(file.path(), format!("{{\"type\":\"title\",\"title\":\"{}\"}}\n{{\"type\":\"session\",\"id\":\"first\",\"cwd\":\"/work\"}}\n", "x".repeat(2 * 1024 * 1024))).unwrap();
        assert_eq!(conversation(file.path(), "omp", "first"), None);
        assert_eq!(
            conversation(&file.path().with_extension("missing"), "omp", "first"),
            None
        );
    }

    #[test]
    fn follows_automatic_names_and_renames_without_consuming_partial_entries() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "{{\"id\":\"thread\",\"thread_name\":\"First name\"}}").unwrap();
        let mut titles = TitleIndex::default();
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
