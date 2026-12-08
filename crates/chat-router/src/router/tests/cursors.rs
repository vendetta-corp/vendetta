//! A cursor advance, or a few topics' changes, write the small cursors file,
//! never the whole state file.

use super::*;

fn file(path: &Path) -> (Vec<u8>, u64) {
    (fs::read(path).unwrap(), fs::metadata(path).unwrap().ino())
}

#[test]
fn a_cursor_advance_writes_bytes_not_the_state_file() {
    let (_directory, _harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.persist().unwrap();
    let path = router.store.path.clone();
    let cursors = router.store.cursors_path();
    let before = file(&path);

    router.state.topics[0].cursor = Some("moved-once".into());
    router.persist().unwrap();
    router.state.topics[0].cursor = Some("moved-twice".into());
    router.persist().unwrap();
    assert_eq!(file(&path), before, "the state file was rewritten");
    let small = fs::read(&cursors).unwrap();
    assert!(small.len() < 1024, "{} bytes", small.len());
    let (_, reopened) = StateFile::open(path.clone()).unwrap();
    assert_eq!(
        reopened.unwrap().topics[0].cursor.as_deref(),
        Some("moved-twice")
    );

    // A topic's other change writes that topic to the small file too, beside
    // the cursors, and the state file stays as it was.
    router.state.topics[0].pending = Some(Pending::Blocked);
    router.persist().unwrap();
    assert_eq!(file(&path), before, "the state file was rewritten");
    let side = fs::read(&cursors).unwrap();
    assert!(side.len() < 16 * 1024, "{} bytes", side.len());
    let (_, reopened) = StateFile::open(path.clone()).unwrap();
    let reopened = reopened.unwrap();
    assert!(matches!(reopened.topics[0].pending, Some(Pending::Blocked)));
    assert_eq!(reopened.topics[0].cursor.as_deref(), Some("moved-twice"));

    // Anything beside the topics reaches the state file, the topics with it,
    // and the small file of the earlier write no longer applies.
    router.state.offset = Some(router.state.offset.unwrap_or(0) + 1);
    router.persist().unwrap();
    assert_ne!(file(&path).0, before.0);
    assert_eq!(fs::read(&cursors).unwrap(), side);
    let written = file(&path);
    let (_, reopened) = StateFile::open(path.clone()).unwrap();
    let reopened = reopened.unwrap();
    assert!(matches!(reopened.topics[0].pending, Some(Pending::Blocked)));
    assert_eq!(reopened.topics[0].cursor.as_deref(), Some("moved-twice"));
    router.state.topics[0].cursor = Some("after-the-write".into());
    router.persist().unwrap();
    assert_eq!(file(&path), written);
    let (_, reopened) = StateFile::open(path).unwrap();
    assert_eq!(
        reopened.unwrap().topics[0].cursor.as_deref(),
        Some("after-the-write")
    );
}

#[test]
fn topics_past_the_small_file_s_bound_write_the_state_file() {
    let (_directory, _harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.persist().unwrap();
    let path = router.store.path.clone();
    let before = file(&path);
    router.state.topics[0].name = "n".repeat(80 * 1024);
    router.persist().unwrap();
    assert_ne!(file(&path).0, before.0);
    let (_, reopened) = StateFile::open(path).unwrap();
    assert_eq!(reopened.unwrap().topics[0].name.len(), 80 * 1024);
}

#[test]
fn a_save_that_changes_nothing_writes_nothing() {
    let (_directory, _harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.persist().unwrap();
    let path = router.store.path.clone();
    let before = file(&path);
    router.persist().unwrap();
    router.tick().unwrap();
    assert_eq!(file(&path), before);
}
