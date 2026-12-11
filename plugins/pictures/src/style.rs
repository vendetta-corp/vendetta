//! How a conversation's picture looks: one function, [`render`], from the
//! conversation's key and its place in its project to a PNG, the same bytes
//! on every host and after every restart. A change to how it draws bumps
//! [`STYLE`], so every conversation is drawn again.
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use tiny_skia::{
    Color, GradientStop, LinearGradient, Paint, Pixmap, Point, Rect, SpreadMode, Transform,
};

/// The style these pictures are drawn in, as `picture_targets` and
/// `picture_report` name it.
pub const STYLE: &str = "gradient-1";
/// A picture's side, in pixels.
pub const SIDE: u32 = 256;

/// Where a conversation sits in its project, which spreads the project's
/// colours: `picture_targets`' `project` and `index`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot<'a> {
    pub project: &'a str,
    pub index: u32,
}

/// A square PNG of [`SIDE`] pixels for conversation `key`.
pub fn render(key: &str, slot: Slot) -> Result<Vec<u8>> {
    let seed = Sha256::digest(key.as_bytes());
    let project = Sha256::digest(slot.project.as_bytes());
    // The project picks a starting hue; each next conversation turns by the
    // golden angle, so a project's colours stay apart; the key nudges it.
    let base = f32::from(u16::from_be_bytes([project[0], project[1]])) / 65536.0 * 360.0;
    let nudge = (f32::from(seed[0]) / 255.0 - 0.5) * 12.0;
    let hue = (base + slot.index as f32 * 137.508 + nudge).rem_euclid(360.0);
    let shift = 30.0 + f32::from(seed[1]) / 255.0 * 50.0;
    let second = (hue + if seed[2] & 1 == 0 { shift } else { -shift }).rem_euclid(360.0);
    let from = hsl(hue, 0.62, 0.62);
    let to = hsl(second, 0.58, 0.46);
    // The gradient's direction, one of eight, from the key.
    let angle = f32::from(seed[3] % 8) * std::f32::consts::FRAC_PI_4;
    let (sin, cos) = angle.sin_cos();
    let center = SIDE as f32 / 2.0;
    let reach = center * std::f32::consts::SQRT_2;
    let start = Point::from_xy(center - cos * reach, center - sin * reach);
    let end = Point::from_xy(center + cos * reach, center + sin * reach);
    let shader = LinearGradient::new(
        start,
        end,
        vec![GradientStop::new(0.0, from), GradientStop::new(1.0, to)],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .context("a gradient")?;
    let mut pixmap = Pixmap::new(SIDE, SIDE).context("a picture's pixels")?;
    let paint = Paint {
        shader,
        anti_alias: false,
        ..Paint::default()
    };
    let whole = Rect::from_xywh(0.0, 0.0, SIDE as f32, SIDE as f32).context("a square")?;
    pixmap.fill_rect(whole, &paint, Transform::identity(), None);
    pixmap.encode_png().context("encode the picture")
}

/// An opaque colour from hue (degrees), saturation, and lightness (0 to 1).
fn hsl(hue: f32, saturation: f32, lightness: f32) -> Color {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let sector = hue / 60.0;
    let x = chroma * (1.0 - (sector.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match sector as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = lightness - chroma / 2.0;
    Color::from_rgba(r + m, g + m, b + m, 1.0).unwrap_or(Color::BLACK)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(index: u32) -> Slot<'static> {
        Slot {
            project: "vendetta",
            index,
        }
    }

    #[test]
    fn a_picture_is_a_small_square_png_the_same_every_time() {
        let png = render("claude:abc", slot(0)).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(&png[16..24], &[0, 0, 1, 0, 0, 0, 1, 0], "256 by 256");
        assert!(png.len() <= 64 * 1024, "{} bytes", png.len());
        assert_eq!(png, render("claude:abc", slot(0)).unwrap());
        assert_ne!(png, render("claude:abd", slot(0)).unwrap());
        assert_ne!(png, render("claude:abc", slot(1)).unwrap());
    }
}
