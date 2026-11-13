//! Replays `fixtures/kit/marks.json`: what the iOS kit computed before it
//! called this crate.
use muxscope_kit::marks::{self, MarkPoint, MarkRect, MarkTime, RegionKind};
use serde_json::Value;
use std::path::Path;

fn fixture(name: &str) -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/kit/{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn nums(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}

fn close(actual: &[f64], expected: &[f64], what: &str) {
    assert_eq!(
        actual.len(),
        expected.len(),
        "{what}: {actual:?} vs {expected:?}"
    );
    for (a, e) in actual.iter().zip(expected) {
        assert!(
            (a - e).abs() <= 1e-9 * e.abs().max(1.0),
            "{what}: {actual:?} vs {expected:?}"
        );
    }
}

#[test]
fn marks_are_what_ios_made() {
    let m = fixture("marks");
    for case in m["notes"].as_array().unwrap() {
        let note = case["note"].as_str().unwrap();
        assert_eq!(
            marks::note_length(note),
            case["length"].as_u64().unwrap() as usize
        );
        assert_eq!(marks::fitted(note), case["fitted"].as_str().unwrap());
        assert_eq!(
            marks::has_control(note),
            case["control"].as_bool().unwrap(),
            "{note:?}"
        );
    }
    for case in m["rects"].as_array().unwrap() {
        let v = nums(&case["rect"]);
        let r = MarkRect {
            x: v[0],
            y: v[1],
            w: v[2],
            h: v[3],
        };
        assert_eq!(
            marks::rect_valid(r),
            case["valid"].as_bool().unwrap(),
            "{case}"
        );
        let c = marks::rect_clamped(r, 0.01);
        close(&[c.x, c.y, c.w, c.h], &nums(&case["clamped"]), "clamped");
    }
    for case in m["strokes"].as_array().unwrap() {
        let points: Vec<MarkPoint> = case["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                let v = nums(p);
                MarkPoint { x: v[0], y: v[1] }
            })
            .collect();
        let (width, aspect) = (
            case["width"].as_f64().unwrap(),
            case["aspect"].as_f64().unwrap(),
        );
        assert_eq!(
            marks::stroke_valid(width, &points),
            case["valid"].as_bool().unwrap(),
            "{case}"
        );
        let b = marks::stroke_bounds(width, &points, aspect);
        close(
            &[b.x, b.y, b.w, b.h],
            &nums(&case["bounds"]),
            "stroke bounds",
        );
        let simple = &case["simplified"];
        close(
            &[marks::stroke_width(width)],
            &[simple["width"].as_f64().unwrap()],
            "width",
        );
        let got: Vec<f64> = marks::stroke_points(&points, aspect)
            .iter()
            .flat_map(|p| [p.x, p.y])
            .collect();
        let expected: Vec<f64> = simple["points"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(nums)
            .collect();
        close(&got, &expected, "simplified points");
    }
    for case in m["times"].as_array().unwrap() {
        let ms = case["ms"].as_i64().unwrap();
        assert_eq!(marks::format_time(ms), case["time"].as_str().unwrap());
        assert_eq!(
            marks::format_duration(ms),
            case["duration"].as_str().unwrap()
        );
    }
    for case in m["summaries"].as_array().unwrap() {
        let time = case["at"].as_i64().map(MarkTime::At).or_else(|| {
            case["segment"]
                .as_array()
                .map(|s| MarkTime::Segment(s[0].as_i64().unwrap(), s[1].as_i64().unwrap()))
        });
        let region = case["region"].as_str().map(|r| {
            if r == "rect" {
                RegionKind::Rect
            } else {
                RegionKind::Stroke
            }
        });
        assert_eq!(
            marks::summary(time, region),
            case["summary"].as_str().unwrap(),
            "{case}"
        );
    }
    for case in m["voice"].as_array().unwrap() {
        let clips: Vec<(i64, i64)> = case["clips"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c[0].as_i64().unwrap(), c[1].as_i64().unwrap()))
            .collect();
        let problem = marks::voice_problem(&clips, case["max"].as_i64().unwrap());
        assert_eq!(problem.as_deref(), case["problem"].as_str(), "{case}");
    }
    for case in m["frames"].as_array().unwrap() {
        let (d, ms, fps, t) = (
            case["duration"].as_f64().unwrap(),
            case["duration_ms"].as_i64(),
            case["fps"].as_f64().unwrap(),
            case["time"].as_f64().unwrap(),
        );
        use marks::frames;
        close(
            &[frames::last(d, ms, fps)],
            &[case["last"].as_f64().unwrap()],
            "last",
        );
        assert_eq!(
            frames::index(t, fps),
            case["index"].as_i64().unwrap(),
            "{case}"
        );
        close(
            &[frames::middle(frames::index(t, fps), fps)],
            &[case["middle"].as_f64().unwrap()],
            "middle",
        );
        close(
            &[frames::clamp(t, d, ms, fps)],
            &[case["clamp"].as_f64().unwrap()],
            "clamp",
        );
        close(
            &[frames::paused(t, d, ms, fps)],
            &[case["paused"].as_f64().unwrap()],
            "paused",
        );
        close(
            &[frames::play_start(t, d, ms, fps)],
            &[case["play_start"].as_f64().unwrap()],
            "play start",
        );
        close(
            &frames::attempts(t, fps, 3),
            &nums(&case["attempts"]),
            "attempts",
        );
    }
}

#[test]
fn each_project_color_has_its_own_name_and_any_index_wraps() {
    use muxscope_kit::colors::{PROJECT_COLOR_NAMES, project_color_name};
    let names: std::collections::HashSet<_> = PROJECT_COLOR_NAMES.iter().collect();
    assert_eq!(names.len(), 12);
    assert_eq!(project_color_name(0), "Amber");
    assert_eq!(project_color_name(8), "Violet");
    assert_eq!(project_color_name(11), "Orange");
    assert_eq!(project_color_name(12), "Amber");
}
