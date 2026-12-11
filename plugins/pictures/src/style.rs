//! How a conversation's picture looks: one function, [`render`], from the
//! conversation's key and its place in its project to a PNG, the same bytes
//! on every host and after every restart. A change to how it draws bumps
//! [`STYLE`], so every conversation is drawn again.
//!
//! The grid style: a mirrored 5×5 grid of soft cells on a two-tone gradient.
//! `docs/dev/plans/avatars-styles.html` is the reference: its `styleB` draws the
//! same picture from the same key, project, and index, with the same hash,
//! generator, and colours. It is laid out in a 100×100 box and drawn with signed
//! distances at [`SIDE`] pixels, clipped to the circle of radius 50; outside the
//! circle is transparent.
use anyhow::{Context, Result};

/// The style these pictures are drawn in, as `picture_targets` and
/// `picture_report` name it.
pub const STYLE: &str = "grid-1";
/// A picture's side, in pixels.
pub const SIDE: u32 = 256;

/// Where a conversation sits in its project, which spreads the project's
/// colours: `picture_targets`' `project` and `index`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot<'a> {
    pub project: &'a str,
    pub index: u32,
}

const SIZE: usize = SIDE as usize;

const SCALE: f64 = SIZE as f64 / 100.0;
const CELL: f64 = 12.0;
const GAP: f64 = 2.0;
const RADIUS: f64 = 3.5;
/// Where the grid starts, so it is centred: 5 cells and 4 gaps.
const START: f64 = 50.0 - (5.0 * CELL + 4.0 * GAP) / 2.0;
const PITCH: f64 = CELL + GAP;
const ON_OPACITY: f64 = 0.95;
const HALF_OPACITY: f64 = 0.55;
/// The golden ratio's fraction: consecutive indexes in a project land far apart on the hue band.
const GOLDEN: f64 = 0.618_033_988_749_894_9;

/// What a cell holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cell {
    Off,
    On,
    Half,
}

/// The picture's description, before any pixel.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Grid {
    from: [u8; 3],
    to: [u8; 3],
    /// The gradient's direction in degrees, 0 = left to right.
    angle: f64,
    on: [u8; 3],
    half: [u8; 3],
    cells: [[Cell; 5]; 5],
}

/// FNV-1a over the text's UTF-8 bytes.
fn fnv1a(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |h, byte| {
        (h ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// mulberry32, as the page's `rng`.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + self.next() * (hi - lo)
    }

    fn int(&mut self, n: u32) -> u32 {
        (self.next() * f64::from(n)).floor() as u32
    }
}

/// OKLCH to sRGB bytes, clamped.
fn oklch(l: f64, c: f64, hue: f64) -> [u8; 3] {
    let h = hue.to_radians();
    let (a, b) = (c * h.cos(), c * h.sin());
    let l_ = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powf(3.0);
    let m_ = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powf(3.0);
    let s_ = (l - 0.089_484_177_5 * a - 1.291_485_548 * b).powf(3.0);
    let linear = [
        4.076_741_662_1 * l_ - 3.307_711_591_3 * m_ + 0.230_969_929_2 * s_,
        -1.268_438_004_6 * l_ + 2.609_757_401_1 * m_ - 0.341_319_396_5 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_614_7 * m_ + 1.707_614_701 * s_,
    ];
    linear.map(|v| {
        let encoded = if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.max(0.0).powf(1.0 / 2.4) - 0.055
        };
        (encoded.clamp(0.0, 1.0) * 255.0).round() as u8
    })
}

/// Hues run from 125° over 310°, skipping the olive band (75°–125°), muddy at low chroma.
fn band(fraction: f64) -> f64 {
    (125.0 + fraction * 310.0) % 360.0
}

impl Grid {
    /// The key seeds everything; a project's conversations take hues spread by their index,
    /// from the project's own start. With no project the key picks the hue.
    fn new(key: &str, project: &str, index: u32) -> Self {
        let mut r = Rng(fnv1a(key));
        let own = r.next();
        let h = if project.is_empty() {
            band(own)
        } else {
            band((f64::from(fnv1a(project)) / 4_294_967_296.0 + f64::from(index) * GOLDEN).fract())
        };
        let from = oklch(0.62, 0.11, h);
        let to = oklch(0.44, 0.1, h + r.range(20.0, 40.0));
        let angle = 45.0 + f64::from(r.int(4)) * 90.0;
        let mut cells = [[Cell::Off; 5]; 5];
        for _ in 0..8 {
            cells = [[Cell::Off; 5]; 5];
            let mut count = 0;
            for (row, line) in cells.iter_mut().enumerate() {
                for col in 0..3 {
                    // The corners stay empty, so the grid reads round.
                    if (row == 0 || row == 4) && col == 0 {
                        continue;
                    }
                    let v = r.next();
                    if v < 0.5 {
                        let cell = if v < 0.12 { Cell::Half } else { Cell::On };
                        line[col] = cell;
                        line[4 - col] = cell;
                        count += 1;
                    }
                }
            }
            if (6..=10).contains(&count) {
                break;
            }
        }
        Grid {
            from,
            to,
            angle,
            on: oklch(0.97, 0.018, h),
            half: oklch(0.85, 0.06, h - 30.0),
            cells,
        }
    }

    /// Straight-alpha RGBA, `SIZE`×`SIZE`, into `pixels`.
    fn draw(&self, pixels: &mut [u8]) {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        // Within half a pixel of the rim a pixel is partly covered; inside it wholly.
        let (solid, clear) = ((50.0 - 0.5 / SCALE).powi(2), (50.0 + 0.5 / SCALE).powi(2));
        let span = |c: usize| f64::from(self.to[c]) - f64::from(self.from[c]);
        let (from, step) = (
            [0, 1, 2].map(|c| f64::from(self.from[c])),
            [span(0), span(1), span(2)],
        );
        for (py, line) in pixels
            .as_chunks_mut::<{ SIZE * 4 }>()
            .0
            .iter_mut()
            .enumerate()
        {
            let y = (py as f64 + 0.5) / SCALE;
            let dy = y - 50.0;
            // The one cell row whose slot, centred on it, holds the line: slots meet mid-gap,
            // where no cell's edge reaches.
            let row = ((y - START - CELL / 2.0) / PITCH).round();
            let cells = (0.0..5.0).contains(&row).then(|| &self.cells[row as usize]);
            for (px, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = (px as f64 + 0.5) / SCALE;
                let dx = x - 50.0;
                let r2 = dx * dx + dy * dy;
                if r2 >= clear {
                    pixel.copy_from_slice(&[0; 4]);
                    continue;
                }
                let alpha = if r2 <= solid {
                    1.0
                } else {
                    coverage((r2.sqrt() - 50.0) * SCALE)
                };
                let t = ((dx * cos + dy * sin) / 100.0 + 0.5).clamp(0.0, 1.0);
                let mut rgb = [
                    from[0] + step[0] * t,
                    from[1] + step[1] * t,
                    from[2] + step[2] * t,
                ];
                let col = ((x - START - CELL / 2.0) / PITCH).round();
                if let Some(cells) = cells.filter(|_| (0.0..5.0).contains(&col)) {
                    let (paint, opacity) = match cells[col as usize] {
                        Cell::Off => ([0; 3], 0.0),
                        Cell::On => (self.on, ON_OPACITY),
                        Cell::Half => (self.half, HALF_OPACITY),
                    };
                    if opacity > 0.0 {
                        let cx = START + col * PITCH + CELL / 2.0;
                        let cy = START + row * PITCH + CELL / 2.0;
                        let k = opacity * coverage(rounded_square(x - cx, y - cy) * SCALE);
                        for (c, out) in rgb.iter_mut().enumerate() {
                            *out += (f64::from(paint[c]) - *out) * k;
                        }
                    }
                }
                pixel.copy_from_slice(&[
                    rgb[0].round() as u8,
                    rgb[1].round() as u8,
                    rgb[2].round() as u8,
                    (alpha * 255.0).round() as u8,
                ]);
            }
        }
    }
}

/// How much of a pixel lies inside an edge `distance` pixels away (negative inside).
fn coverage(distance: f64) -> f64 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// The signed distance from a cell's centre offset to its rounded square's edge, in units.
fn rounded_square(dx: f64, dy: f64) -> f64 {
    let inner = CELL / 2.0 - RADIUS;
    let (qx, qy) = (dx.abs() - inner, dy.abs() - inner);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - RADIUS
}

/// A square PNG of [`SIDE`] pixels for conversation `key`.
pub fn render(key: &str, slot: Slot) -> Result<Vec<u8>> {
    let mut pixels = vec![0; SIZE * SIZE * 4];
    Grid::new(key, slot.project, slot.index).draw(&mut pixels);
    let mut png = Vec::with_capacity(24 * 1024);
    let mut encoder = png::Encoder::new(&mut png, SIDE, SIDE);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    // Level 3 keeps a picture near 20 KiB in about a millisecond; the fast modes reach 45 KiB.
    encoder.set_deflate_compression(png::DeflateCompression::Level(3));
    encoder.set_filter(png::Filter::Adaptive);
    let mut writer = encoder.write_header().context("encode the picture")?;
    writer
        .write_image_data(&pixels)
        .context("encode the picture")?;
    writer.finish().context("encode the picture")?;
    Ok(png)
}

#[cfg(test)]
#[path = "style/tests.rs"] // the same file when the samples example includes this one
mod tests;
