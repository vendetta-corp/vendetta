//! omp conversations' titles from their own transcripts: the title record
//! before the session header, else the header's.

use super::support::*;
use std::{io::Write, path::Path};
use vendetta_harness::wire::TitleQuery;

/// Conversation `id`'s title, as the harness reads it from `path`.
fn conversation(path: &Path, provider: &str, id: &str) -> Option<String> {
    assert_eq!(provider, "omp");
    harness()
        .titles(&[TitleQuery {
            session_id: id.into(),
            path: path.into(),
        }])
        .unwrap()
        .titles
        .remove(id)
}

vendetta_harness::both_ways! {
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
        assert_eq!(conversation(file.path(), "omp", ""), None);
    }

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
}
