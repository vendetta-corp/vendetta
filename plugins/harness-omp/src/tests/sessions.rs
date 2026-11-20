//! An omp transcript's session header: what names its conversation and
//! working directory.

use crate::Omp;
use std::fs::{self, File};

#[test]
fn session_header_requires_a_complete_record_on_the_opened_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.jsonl");
    let exact = serde_json::json!({"type":"session","id":"exact","cwd":dir.path()});
    fs::write(&path, exact.to_string()).unwrap();
    assert!(vendetta_harness::session_metadata(&Omp, &path, "exact").is_none());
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
        vendetta_harness::session_metadata_file(&Omp, &mut opened, "exact"),
        Some(("exact".into(), dir.path().to_string_lossy().into_owned()))
    );
    assert!(vendetta_harness::session_metadata(&Omp, &path, "exact").is_none());
}
