//! Replays `fixtures/kit/canvas.json` and `marks.json`: what the iOS kit
//! computed before it called this crate.
use muxscope_kit::canvas::{self, Camera, Glide, Point, Rect, Size, Window};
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

fn rect(value: &Value) -> Rect {
    let v = nums(value);
    Rect {
        x: v[0],
        y: v[1],
        w: v[2],
        h: v[3],
    }
}

fn point(value: &Value) -> Point {
    let v = nums(value);
    Point { x: v[0], y: v[1] }
}

fn size(value: &Value) -> Size {
    let v = nums(value);
    Size { w: v[0], h: v[1] }
}

fn camera(value: &Value) -> Camera {
    let v = nums(value);
    Camera {
        x: v[0],
        y: v[1],
        zoom: v[2],
    }
}

fn cam(c: Camera) -> Vec<f64> {
    vec![c.x, c.y, c.zoom]
}

fn pt(p: Point) -> Vec<f64> {
    vec![p.x, p.y]
}

fn windows(value: &Value) -> Vec<Window> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|w| Window {
            key: w["key"].as_str().unwrap().to_owned(),
            topic: w["topic"].as_str().map(str::to_owned),
            terminal: w["terminal"].as_bool().unwrap_or(true),
            exited: w["exited"].as_bool().unwrap_or(false),
            cells: Rect {
                x: w["x"].as_f64().unwrap(),
                y: w["y"].as_f64().unwrap(),
                w: w["w"].as_f64().unwrap(),
                h: w["h"].as_f64().unwrap(),
            },
        })
        .collect()
}

#[test]
fn cameras_are_what_ios_made() {
    let c = fixture("canvas");
    for case in c["fit"].as_array().unwrap() {
        let fit = Camera::fit(
            rect(&case["content"]),
            size(&case["viewport"]),
            case["padding"].as_f64().unwrap(),
            case["most"].as_f64().unwrap(),
        );
        close(&cam(fit), &nums(&case["camera"]), "fit");
    }
    for case in c["reading"].as_array().unwrap() {
        let reading = Camera::reading(
            rect(&case["rect"]),
            rect(&case["area"]),
            case["widest"].as_f64().unwrap(),
        );
        close(&cam(reading), &nums(&case["camera"]), "reading");
    }
    for case in c["zoomed_by"].as_array().unwrap() {
        let zoomed = camera(&case["camera"]).zoomed_by(
            case["factor"].as_f64().unwrap(),
            point(&case["kept"]),
            point(&case["at"]),
        );
        close(&cam(zoomed), &nums(&case["result"]), "zoomed_by");
    }
    for case in c["between"].as_array().unwrap() {
        let between = Camera::between(
            camera(&case["from"]),
            camera(&case["to"]),
            point(&case["anchor"]),
            case["progress"].as_f64().unwrap(),
        );
        close(&cam(between), &nums(&case["result"]), "between");
    }
    for case in c["dot_spacing"].as_array().unwrap() {
        let spacing = canvas::dot_spacing(case["zoom"].as_f64().unwrap());
        close(
            &[spacing],
            &[case["spacing"].as_f64().unwrap()],
            "dot_spacing",
        );
    }
    for case in c["map_scale"].as_array().unwrap() {
        let scale = canvas::map_scale(
            rect(&case["area"]),
            size(&case["size"]),
            case["margin"].as_f64().unwrap(),
        );
        close(&cam(scale), &nums(&case["scale"]), "map_scale");
    }
}

#[test]
fn glides_are_what_ios_made() {
    for case in fixture("canvas")["glide"].as_array().unwrap() {
        let content = case.get("content").map(rect);
        let glide = Glide::new(
            point(&case["velocity"]),
            camera(&case["camera"]),
            content,
            size(&case["viewport"]),
        );
        let Some(expected) = case["glide"].as_object() else {
            assert_eq!(glide, None, "{case}");
            continue;
        };
        let glide = glide.unwrap_or_else(|| panic!("no glide for {case}"));
        close(
            &pt(glide.velocity),
            &nums(&expected["velocity"]),
            "velocity",
        );
        close(
            &[glide.duration],
            &[expected["duration"].as_f64().unwrap()],
            "duration",
        );
        close(
            &pt(glide.distance),
            &nums(&expected["distance"]),
            "distance",
        );
        let travel: Vec<f64> = [0.0, 0.05, 0.2, 1.0, 10.0]
            .iter()
            .flat_map(|&t| pt(glide.travel(t)))
            .collect();
        let expected: Vec<f64> = expected["travel"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(nums)
            .collect();
        close(&travel, &expected, "travel");
    }
}

#[test]
fn routes_layout_and_choices_are_what_ios_made() {
    let c = fixture("canvas");
    for case in c["edge_route"].as_array().unwrap() {
        let (parent, child) = (
            rect(&case["parent"]).points(),
            rect(&case["child"]).points(),
        );
        let curve = canvas::edge_route(parent, child, case["bend"].as_f64().unwrap());
        let got: Vec<f64> = [curve.from, curve.control1, curve.control2, curve.to]
            .into_iter()
            .flat_map(pt)
            .collect();
        let expected: Vec<f64> = case["curve"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(nums)
            .collect();
        // The Swift curve was drawn between cell rectangles.
        let cells = canvas::edge_route(rect(&case["parent"]), rect(&case["child"]), 48.0);
        let in_cells: Vec<f64> = [cells.from, cells.control1, cells.control2, cells.to]
            .into_iter()
            .flat_map(pt)
            .collect();
        close(&in_cells, &expected, "edge route");
        assert!(!got.is_empty());
        let tree: Vec<f64> = canvas::tree_route(parent, child)
            .into_iter()
            .flat_map(pt)
            .collect();
        let expected: Vec<f64> = case["tree"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(nums)
            .collect();
        close(&tree, &expected, "tree route");
    }
    let layout = &c["layout"];
    for case in layout["bar"].as_array().unwrap() {
        let bar = canvas::bar(
            case["height"].as_f64().unwrap(),
            case["zoom"].as_f64().unwrap(),
        );
        close(&[bar], &[case["bar"].as_f64().unwrap()], "bar");
    }
    for case in layout["rows"].as_array().unwrap() {
        let rows = canvas::rows(
            case["content"].as_f64().unwrap(),
            case["columns"].as_i64().unwrap(),
        );
        assert_eq!(rows, case["rows"].as_i64().unwrap(), "{case}");
    }
    for case in layout["picture_zoom"].as_array().unwrap() {
        assert_eq!(
            canvas::picture_zoom(case["zoom"].as_f64().unwrap()),
            case["picture"].as_f64(),
            "{case}"
        );
    }
    for case in layout["detail_region"].as_array().unwrap() {
        let region = canvas::detail_region(case.get("current").map(rect), rect(&case["visible"]));
        let expected = case["region"].as_array().map(|_| nums(&case["region"]));
        close(
            &region.map(|r| vec![r.x, r.y, r.w, r.h]).unwrap_or_default(),
            &expected.unwrap_or_default(),
            "detail region",
        );
    }
    for case in c["poll_order"].as_array().unwrap() {
        let order = canvas::poll_order(
            &windows(&case["windows"]),
            camera(&case["camera"]),
            size(&case["viewport"]),
            case["selected"].as_str(),
            case["limit"].as_u64().unwrap() as usize,
        );
        let expected: Vec<&str> = case["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap())
            .collect();
        assert_eq!(order, expected, "{case}");
    }
    for case in c["movement"].as_array().unwrap() {
        let moved = canvas::movement(
            &windows(&case["old"]),
            &windows(&case["new"]),
            camera(&case["camera"]),
            size(&case["viewport"]),
            case["selected"].as_str(),
        );
        assert_eq!(
            moved.map(pt),
            case["moved"].as_array().map(|_| nums(&case["moved"])),
            "{case}"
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
    use muxscope_kit::canvas::{PROJECT_COLOR_NAMES, project_color_name};
    let names: std::collections::HashSet<_> = PROJECT_COLOR_NAMES.iter().collect();
    assert_eq!(names.len(), 12);
    assert_eq!(project_color_name(0), "Amber");
    assert_eq!(project_color_name(8), "Violet");
    assert_eq!(project_color_name(11), "Orange");
    assert_eq!(project_color_name(12), "Amber");
}
