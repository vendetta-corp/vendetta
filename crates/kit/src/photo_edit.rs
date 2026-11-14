//! Editing a photo before it is sent: what is drawn on it (pen strokes,
//! rectangles, ellipses, arrows, and text), placed normalized 0 to 1 from the
//! picture's top left, and how a quarter turn or a crop moves them with the
//! picture. Each app draws the shapes and bakes them into the photo it sends.

use serde::{Deserialize, Serialize};

use crate::marks::MarkRect;

/// What a shape is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShapeKind {
    /// A freehand line through its points.
    Pen,
    /// A rectangle with corners at its two points.
    Rect,
    /// An ellipse in the rectangle its two points span.
    Ellipse,
    /// A line from its first point with a head at its second.
    Arrow,
    /// Its text, its first line's top left at its one point.
    Text,
}

/// One thing drawn on a photo. `width` is the line width, or the text's
/// size, as a share of the picture's shorter side, so a turn keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub kind: ShapeKind,
    /// `#RRGGBB`.
    pub color: String,
    pub width: f64,
    pub points: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// The colours the editors offer, first the default.
pub const COLORS: [&str; 6] = [
    "#FF3B30", "#FFCC00", "#34C759", "#0A84FF", "#FFFFFF", "#000000",
];

/// Line widths the editors offer, as a share of the shorter side.
pub const WIDTHS: [f64; 3] = [0.006, 0.012, 0.024];

/// A crop is at least this share of each side.
pub const MIN_CROP: f64 = 0.05;

/// The shapes after the picture turns a quarter clockwise: what was at the
/// left edge is at the top.
pub fn rotated(shapes: &[Shape]) -> Vec<Shape> {
    shapes
        .iter()
        .map(|shape| Shape {
            points: shape.points.iter().map(|&[x, y]| [1.0 - y, x]).collect(),
            ..shape.clone()
        })
        .collect()
}

/// The shapes on the part of the picture `crop` keeps, its `aspect` width
/// over height before the crop. Widths keep their size on the picture.
pub fn cropped(shapes: &[Shape], crop: MarkRect, aspect: f64) -> Vec<Shape> {
    let crop = crop_clamped(crop);
    let shorter = aspect.min(1.0);
    let kept = (crop.w * aspect).min(crop.h);
    let scale = if kept > 0.0 { shorter / kept } else { 1.0 };
    shapes
        .iter()
        .map(|shape| Shape {
            points: shape
                .points
                .iter()
                .map(|&[x, y]| [(x - crop.x) / crop.w, (y - crop.y) / crop.h])
                .collect(),
            width: shape.width * scale,
            ..shape.clone()
        })
        .collect()
}

/// A crop inside the picture, at least `MIN_CROP` a side.
pub fn crop_clamped(crop: MarkRect) -> MarkRect {
    crate::marks::rect_clamped(crop, MIN_CROP)
}

/// The picture's size after a crop, in whole pixels, at least one.
pub fn cropped_size(width: f64, height: f64, crop: MarkRect) -> (u32, u32) {
    let crop = crop_clamped(crop);
    let side = |value: f64| (value.round() as u32).max(1);
    (side(width * crop.w), side(height * crop.h))
}

/// An arrow's head, in pixels for a line `width` pixels wide from `from` to
/// `to`: the tip, its two barbs, and where the line meets the head, so the
/// line ends there and its end hides under the head.
pub fn arrow_head(from: [f64; 2], to: [f64; 2], width: f64) -> [[f64; 2]; 4] {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let length = dx.hypot(dy);
    if length == 0.0 {
        return [to; 4];
    }
    // The head is a third of a short arrow, never under 10 px.
    let head = (width * 4.5)
        .max(10.0)
        .min(length * 0.6)
        .max(length.min(10.0));
    let (ux, uy) = (dx / length, dy / length);
    let spread = 0.5_f64; // tan of about 27 degrees
    let base = [to[0] - ux * head, to[1] - uy * head];
    let (px, py) = (-uy * head * spread, ux * head * spread);
    [
        to,
        [base[0] + px, base[1] + py],
        [base[0] - px, base[1] - py],
        base,
    ]
}

/// Shapes from their JSON, none from what is not.
pub fn from_json(json: &str) -> Vec<Shape> {
    serde_json::from_str(json).unwrap_or_default()
}

pub fn to_json(shapes: &[Shape]) -> String {
    serde_json::to_string(shapes).unwrap_or_else(|_| "[]".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pen(points: Vec<[f64; 2]>, width: f64) -> Shape {
        Shape {
            kind: ShapeKind::Pen,
            color: COLORS[0].into(),
            width,
            points,
            text: None,
        }
    }

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
    }

    #[test]
    fn a_quarter_turn_moves_the_left_edge_to_the_top() {
        let shapes = vec![pen(vec![[0.0, 0.0], [0.25, 1.0]], 0.01)];
        let turned = rotated(&shapes);
        assert_eq!(turned[0].points, vec![[1.0, 0.0], [0.0, 0.25]]);
        assert_eq!(turned[0].width, 0.01);
        // Four turns are where it started.
        let back = rotated(&rotated(&rotated(&turned)));
        assert!(
            back[0]
                .points
                .iter()
                .zip(&shapes[0].points)
                .all(|(a, b)| close(*a, *b))
        );
    }

    #[test]
    fn a_crop_keeps_shapes_where_they_were_on_the_picture() {
        // A 2:1 picture cropped to its right half: a square.
        let crop = MarkRect {
            x: 0.5,
            y: 0.0,
            w: 0.5,
            h: 1.0,
        };
        let shapes = vec![pen(vec![[0.75, 0.5], [1.0, 1.0], [0.25, 0.0]], 0.01)];
        let kept = cropped(&shapes, crop, 2.0);
        assert_eq!(kept[0].points, vec![[0.5, 0.5], [1.0, 1.0], [-0.5, 0.0]]);
        // The shorter side was the height and still is: the width stays.
        assert!((kept[0].width - 0.01).abs() < 1e-12);
        // A square cropped to a quarter: lines keep their pixels, twice the share.
        let quarter = MarkRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 0.5,
        };
        assert!((cropped(&shapes, quarter, 1.0)[0].width - 0.02).abs() < 1e-12);
        assert_eq!(cropped_size(4000.0, 3000.0, quarter), (2000, 1500));
        // A crop past the picture is brought inside it, never under the least.
        let wild = crop_clamped(MarkRect {
            x: 0.9,
            y: -1.0,
            w: 0.01,
            h: 3.0,
        });
        assert_eq!(
            wild,
            MarkRect {
                x: 0.9,
                y: 0.0,
                w: MIN_CROP,
                h: 1.0
            }
        );
    }

    #[test]
    fn an_arrow_head_points_along_its_line() {
        let [tip, left, right, base] = arrow_head([0.0, 0.0], [100.0, 0.0], 4.0);
        assert_eq!(tip, [100.0, 0.0]);
        assert!(close(base, [82.0, 0.0]));
        assert!(close(left, [82.0, 9.0]) && close(right, [82.0, -9.0]));
        // A short arrow's head is at most most of it; a dot has none.
        let [_, _, _, base] = arrow_head([0.0, 0.0], [0.0, 12.0], 4.0);
        assert!(base[1] >= 0.0 && base[1] < 12.0);
        assert_eq!(arrow_head([5.0, 5.0], [5.0, 5.0], 4.0), [[5.0, 5.0]; 4]);
    }

    #[test]
    fn shapes_read_and_write_as_json() {
        let text = Shape {
            kind: ShapeKind::Text,
            color: "#FFFFFF".into(),
            width: 0.05,
            points: vec![[0.1, 0.2]],
            text: Some("here".into()),
        };
        let json = to_json(&[text.clone(), pen(vec![[0.0, 0.0], [1.0, 1.0]], 0.01)]);
        assert_eq!(
            json,
            r##"[{"kind":"text","color":"#FFFFFF","width":0.05,"points":[[0.1,0.2]],"text":"here"},{"kind":"pen","color":"#FF3B30","width":0.01,"points":[[0.0,0.0],[1.0,1.0]]}]"##
        );
        assert_eq!(from_json(&json)[0], text);
        assert!(from_json("nope").is_empty());
    }
}
