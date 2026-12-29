//! The harness registry's tests (`base::harnesses`), with the harnesses it registers.

use crate::agents::harness::detect;
use crate::agents::harness::{resume_arguments, sessions::tests::exited_entry};
use std::collections::BTreeMap;
use vendetta_base::harnesses::*;
use vendetta_harness::Capabilities;
use vendetta_harness::ResumeTarget;
use vendetta_layers_testing::{
    BRIDGED, CARRIED, KEYED, MATCHED, RECORDED, ROUTED, SCREENED, SELF_SHOWN, SHARED, STORED,
    STRICT, TITLED, WATCHED,
};
use vendetta_protocol::Declaration;
use vendetta_protocol::Runtime;

#[test]
fn each_harness_registers_under_its_own_id_in_order() {
    vendetta_layers_testing::serve();
    let ids: Vec<_> = all().iter().map(|harness| harness.id().as_str()).collect();
    assert_eq!(
        ids,
        [
            "fixture", BRIDGED, STRICT, RECORDED, WATCHED, STORED, TITLED, SCREENED, KEYED,
            MATCHED, SHARED, SELF_SHOWN, ROUTED, CARRIED, PROGRAM
        ]
    );
    for harness in all() {
        assert_eq!(harness.plugin.id(), harness.id().as_str());
        assert_eq!(get(harness.id().as_str()).unwrap().id(), harness.id());
        assert_eq!(
            harness.capabilities,
            Capabilities::declared(&harness.declaration.capabilities)
        );
    }
    assert!(get("unknown").is_none());
    assert_eq!(capabilities("unknown"), Capabilities::default());
}

#[test]
fn each_declared_detection_rule_finds_its_harness() {
    for harness in all() {
        let detect = &harness.declaration.detect;
        for name in &detect.names {
            let found = detect::harness(name, b"x\0").map(Harness::id);
            assert_eq!(found, Some(harness.id()), "{name}");
        }
        for script in &detect.scripts {
            let path = match &script.suffix {
                Some(suffix) => format!("/opt{suffix}"),
                None => format!("/opt/{}", script.basename),
            };
            let runtime = match script.runtime {
                Runtime::Node => "node",
                Runtime::Python => "python3",
            };
            let line = format!("{runtime}\0{path}\0");
            let found = detect::harness(runtime, line.as_bytes()).map(Harness::id);
            assert_eq!(found, Some(harness.id()), "{line}");
        }
        for module in &detect.python_modules {
            let line = format!("python3\0-m\0{module}\0");
            let found = detect::harness("python3", line.as_bytes()).map(Harness::id);
            assert_eq!(found, Some(harness.id()), "{line}");
        }
    }
}

#[test]
fn resume_arguments_match_the_core_dispatch() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let session = dir.path().join("fixture session.jsonl");
    std::fs::write(&session, b"").unwrap();
    for (provider, file) in [
        ("fixture", String::new()),
        ("fixture", session.to_string_lossy().into_owned()),
    ] {
        let mut entry = exited_entry(dir.path());
        entry.provider = provider.into();
        entry.session_file = file;
        let target = ResumeTarget {
            session_id: &entry.session_id,
            session_file: &entry.session_file,
            cwd: &entry.cwd,
        };
        assert_eq!(
            get(provider)
                .unwrap()
                .plugin
                .resume_arguments(&target)
                .unwrap(),
            resume_arguments(&entry).unwrap(),
            "{provider}"
        );
    }
}

fn declaration(id: &str, names: &[&str]) -> Declaration {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "name": "Fixture",
        "icon": {"glyph": "F", "fallback": "Fixture", "color": "#123456"},
        "capabilities": [],
        "detect": {"names": names},
    }))
    .unwrap()
}

#[test]
fn plugin_declared_harnesses_are_identified_after_this_processs_own() {
    vendetta_layers_testing::serve();
    let declared = with_declared(
        vec![
            declaration("agy", &["fixture-agent"]),
            declaration("not-a-provider", &["other-agent"]),
        ],
        &BTreeMap::new(),
    );
    let ids: Vec<_> = declared
        .iter()
        .map(|harness| harness.id().as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "fixture",
            BRIDGED,
            STRICT,
            RECORDED,
            WATCHED,
            STORED,
            TITLED,
            SCREENED,
            KEYED,
            MATCHED,
            SHARED,
            SELF_SHOWN,
            ROUTED,
            CARRIED,
            PROGRAM,
            "agy",
            "not-a-provider"
        ]
    );
    let found = detect::harness_in(&declared, "fixture-agent", b"fixture-agent\0").unwrap();
    assert_eq!(found.id().as_str(), "agy");
    assert_eq!(found.plugin.id(), "agy");
    assert_eq!(
        found.declaration.pane_title.apply(" Task ", None, "p", "/"),
        "Task"
    );
    assert!(found.plugin.session_roots(None).is_empty());
    // Any harness a plugin declares is identified, whatever its id.
    let other = detect::harness_in(&declared, "other-agent", b"other-agent\0").unwrap();
    assert_eq!(other.plugin.id(), "not-a-provider");
    // The same declaration is the same harness; a changed one is new.
    let again = with_declared(
        vec![declaration("agy", &["fixture-agent"])],
        &BTreeMap::new(),
    );
    assert!(std::ptr::eq(again[all().len()], found));
    let changed = with_declared(vec![declaration("agy", &["renamed"])], &BTreeMap::new());
    assert!(!std::ptr::eq(changed[all().len()], found));
    assert_eq!(
        with_declared(Vec::new(), &BTreeMap::new()).len(),
        all().len()
    );
}

#[test]
fn a_configured_command_is_its_harness_and_its_own_name_still_is() {
    vendetta_layers_testing::serve();
    let commands = BTreeMap::from([
        ("agy".to_owned(), vec!["/opt/b/agy-b".to_owned()]),
        (
            "fixture".to_owned(),
            vec!["fixture-b".to_owned(), "--x".to_owned()],
        ),
    ]);
    let declared = with_declared(vec![declaration("agy", &["agy"])], &commands);
    let id = |name: &str, line: &[u8]| {
        detect::harness_in(&declared, name, line).map(|harness| harness.id().as_str())
    };
    assert_eq!(id("agy-b", b"/opt/b/agy-b\0"), Some("agy"));
    assert_eq!(id("agy", b"agy\0"), Some("agy"));
    assert_eq!(id("fixture-b", b"fixture-b\0--x\0"), Some("fixture"));
    assert_eq!(id("fixture", b"fixture\0"), Some("fixture"));
    // A configured name keeps the harness's service rules.
    assert_eq!(id("fixture-b", b"fixture-b\0browser-relay\0"), None);
    assert_eq!(id("other-b", b"other-b\0"), None);
    // A configured in-process harness answers as its own plugin.
    let fixture = detect::harness_in(&declared, "fixture-b", b"fixture-b\0").unwrap();
    assert_eq!(fixture.plugin.id(), "fixture");
    assert!(fixture.capabilities.launchable);
    // Unchanged commands give the same harnesses; with none, the declared.
    let again = with_declared(vec![declaration("agy", &["agy"])], &commands);
    assert!(
        again
            .iter()
            .zip(declared.iter())
            .all(|(a, b)| std::ptr::eq(*a, *b))
    );
    let plain = with_declared(vec![declaration("agy", &["agy"])], &BTreeMap::new());
    assert!(detect::harness_in(&plain, "agy-b", b"agy-b\0").is_none());
}
