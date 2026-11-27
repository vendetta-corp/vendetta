//! Replays `fixtures/kit/subtitles.json`: tracks read, length hints, cue
//! marks, and their checks as the iOS kit made them.
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use vendetta_app_wire::{BlobRef, CueEdit, Mark, SubtitleRole};
use vendetta_kit::subtitles::{self, KitCue};

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/kit/subtitles.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

fn hint(hint: Option<subtitles::Hint>) -> Value {
    hint.map_or(Value::Null, |h| {
        json!({"estimate": h.estimate, "own": h.own, "long": h.long, "text": subtitles::hint_text(&h)})
    })
}

fn close(a: &Value, b: &Value) {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            assert!(
                (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-9,
                "{a} {b}"
            )
        }
        (Value::Object(x), Value::Object(y)) => {
            assert_eq!(x.len(), y.len(), "{a} {b}");
            for (key, value) in x {
                close(value, &y[key]);
            }
        }
        _ => assert_eq!(a, b),
    }
}

#[test]
fn tracks_read_as_on_ios() {
    for case in fixture()["vtt"].as_array().unwrap() {
        let cues = subtitles::parse_vtt(case["text"].as_str().unwrap());
        assert_eq!(
            serde_json::to_value(cues).unwrap(),
            case["cues"],
            "{}",
            case["text"]
        );
    }
}

#[test]
fn hints_and_wording_as_on_ios() {
    let fixture = fixture();
    for case in fixture["hints"].as_array().unwrap() {
        let cue: KitCue = read(&case["cue"]);
        close(
            &hint(subtitles::hint(&cue, case["text"].as_str().unwrap())),
            &case["hint"],
        );
    }
    for case in fixture["added"].as_array().unwrap() {
        let track: Vec<KitCue> = read(&case["track"]);
        close(
            &hint(subtitles::added_hint(
                case["text"].as_str().unwrap(),
                &track,
            )),
            &case["hint"],
        );
    }
    for case in fixture["normalized"].as_array().unwrap() {
        assert_eq!(
            subtitles::normalized(case["text"].as_str().unwrap()),
            case["normalized"]
        );
    }
    for case in fixture["titles"].as_array().unwrap() {
        let title =
            subtitles::track_title(case["label"].as_str().unwrap(), case["language"].as_str());
        assert_eq!(title, case["title"]);
        let role: SubtitleRole = read(&case["role"]);
        assert_eq!(subtitles::role_words(Some(role)), case["words"]);
    }
}

#[test]
fn cue_marks_and_their_checks_as_on_ios() {
    let fixture = fixture();
    for case in fixture["changes"].as_array().unwrap() {
        let c = &case["case"];
        let edit: Option<CueEdit> = read(&c["edit"]);
        let change = subtitles::cue_change(
            edit,
            "same words",
            c["text"].as_str().unwrap(),
            c["note"].as_str().unwrap(),
            c["spoken"].as_bool().unwrap(),
        );
        let mark = &case["mark"];
        match change {
            None => assert_eq!(mark, &Value::Null, "{c}"),
            Some(change) => {
                assert_eq!(
                    json!(change.edit),
                    mark.get("cue_edit").cloned().unwrap_or(Value::Null),
                    "{c}"
                );
                assert_eq!(
                    json!(change.suggest),
                    mark.get("suggest").cloned().unwrap_or(Value::Null),
                    "{c}"
                );
            }
        }
    }
    for case in fixture["problems"].as_array().unwrap() {
        let mark: Mark = read(&case["mark"]);
        let blob: BlobRef = read(&case["blob"]);
        let cues: Option<Vec<KitCue>> = read(&case["cues"]);
        let spoken = case["spoken"].as_bool().unwrap();
        let problem = subtitles::cue_problem(&mark, &blob, cues.as_deref(), spoken);
        assert_eq!(json!(problem), case["problem"], "{}", case["mark"]);
    }
    let media: Vec<BlobRef> = read(&fixture["media"]);
    let table: BTreeMap<String, Vec<KitCue>> = read(&fixture["table"]);
    for case in fixture["sends"].as_array().unwrap() {
        let marks: Vec<Mark> = read(&case["marks"]);
        assert_eq!(
            json!(subtitles::send_problem(&marks, &media, &table)),
            case["problem"]
        );
        assert_eq!(
            json!(subtitles::rendered_bytes(&marks, &media, &table)),
            case["bytes"]
        );
    }
}

#[test]
fn a_sent_cue_mark_reads_as_on_ios() {
    use CueEdit::*;
    let n = Some(SubtitleRole::Narration);
    assert_eq!(
        subtitles::cue_heading(Some(Change), 3, n, None),
        "Change narration cue 3"
    );
    assert_eq!(
        subtitles::cue_heading(Some(Remove), 3, None, None),
        "Remove subtitle cue 3"
    );
    assert_eq!(
        subtitles::cue_heading(Some(Add), 3, n, Some(11_500)),
        "New narration cue after 3, at 0:11.5"
    );
    assert_eq!(
        subtitles::cue_heading(Some(Add), 0, Some(SubtitleRole::Onscreen), None),
        "New on-screen text cue first"
    );
    assert_eq!(
        subtitles::cue_heading(None, 2, n, None),
        "Note on narration cue 2"
    );
    let words = |edit, current, suggest| subtitles::cue_words(edit, current, suggest);
    assert_eq!(
        words(Some(Change), Some("now"), Some("then")).unwrap(),
        "“now” → “then”"
    );
    assert_eq!(words(Some(Change), None, None).unwrap(), "");
    assert_eq!(words(Some(Add), Some("now"), Some("new")).unwrap(), "“new”");
    assert_eq!(words(Some(Remove), Some("now"), None).unwrap(), "“now”");
    assert_eq!(words(None, None, None), None);
}
