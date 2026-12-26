//! Images drawn inline through Kitty graphics: a transcript's photos and the
//! message box's chips. Each is decoded and shrunk off the loop, sent once as
//! a virtual placement (`U=1`) sized in cells, and drawn as Unicode
//! placeholder cells whose colour names it, so tmux passes it through as
//! text. Without graphics nothing here draws: callers show a line instead.
use crate::graphics::Graphics;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;

/// The largest side a thumbnail keeps, in pixels.
const THUMB_PIXELS: usize = 480;
/// The most pixels a decoded image may hold.
const MAX_PIXELS: usize = 64 * 1024 * 1024;
/// Kitty's row and column diacritics, in order: a cell's row and column.
const DIACRITICS: [char; 30] = [
    '\u{305}', '\u{30d}', '\u{30e}', '\u{310}', '\u{312}', '\u{33d}', '\u{33e}', '\u{33f}',
    '\u{346}', '\u{34a}', '\u{34b}', '\u{34c}', '\u{350}', '\u{351}', '\u{352}', '\u{357}',
    '\u{35b}', '\u{363}', '\u{364}', '\u{365}', '\u{366}', '\u{367}', '\u{368}', '\u{369}',
    '\u{36a}', '\u{36b}', '\u{36c}', '\u{36d}', '\u{36e}', '\u{36f}',
];
const PLACEHOLDER: char = '\u{10eeee}';
/// The most cells a side of an image takes.
pub(crate) const MAX_CELLS: u16 = DIACRITICS.len() as u16;
/// A transcript photo's size at most.
pub(crate) const PHOTO: (u16, u16) = (30, 12);
/// A chip's thumbnail at most.
pub(crate) const CHIP: (u16, u16) = (6, 2);

/// An image shrunk for the terminal: RGBA.
#[derive(Debug)]
pub(crate) struct Thumb {
    pub rgba: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

/// An image the terminal holds, placed `cols` × `rows` cells; removed from
/// it when dropped.
pub(crate) struct Placed {
    pub id: u32,
    pub cols: u16,
    pub rows: u16,
    graphics: Graphics,
}

impl Drop for Placed {
    fn drop(&mut self) {
        let command = format!("\x1b_Ga=d,d=I,i={},q=2\x1b\\", self.id);
        let mut out = std::io::stdout();
        let _ = out.write_all(&self.graphics.wrap(&command));
        let _ = out.flush();
    }
}

/// Where a placed image is: its ID and size in cells.
pub(crate) type Placement = (u32, u16, u16);

type Decoded = (String, (u16, u16), Result<Thumb>);

/// The images this view drew or is preparing, by key: `blob:ID` for a
/// transcript's, `file:PATH` for a chip's.
pub(crate) struct Images {
    graphics: Option<Graphics>,
    placed: HashMap<String, Placed>,
    /// Being decoded, or failed: never asked again.
    asked: HashSet<String>,
    sender: mpsc::Sender<Decoded>,
    done: mpsc::Receiver<Decoded>,
    wake: Option<mpsc::SyncSender<()>>,
}

/// An ID no image of this program has: the terminal keeps every view's, those
/// of computers left for another too. Programs beside it start elsewhere.
fn next_id() -> u32 {
    static SENT: AtomicU32 = AtomicU32::new(0);
    let sent = SENT.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    ((std::process::id() << 8).wrapping_add(sent) & 0xff_ffff).max(1)
}

impl Images {
    pub(crate) fn new(wake: Option<mpsc::SyncSender<()>>) -> Self {
        let (sender, done) = mpsc::channel();
        Self {
            graphics: None,
            placed: HashMap::new(),
            asked: HashSet::new(),
            sender,
            done,
            wake,
        }
    }

    pub(crate) fn set_graphics(&mut self, graphics: Option<Graphics>) {
        if graphics != self.graphics {
            self.clear();
            self.graphics = graphics;
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.graphics.is_some()
    }

    pub(crate) fn placement(&self, key: &str) -> Option<Placement> {
        self.placed.get(key).map(|p| (p.id, p.cols, p.rows))
    }

    /// The transcript's photos placed, by blob ID.
    pub(crate) fn blobs(&self) -> HashMap<String, Placement> {
        self.placed
            .iter()
            .filter_map(|(key, p)| {
                Some((
                    key.strip_prefix("blob:")?.to_owned(),
                    (p.id, p.cols, p.rows),
                ))
            })
            .collect()
    }

    /// Whether `key` was asked for already.
    pub(crate) fn asked(&self, key: &str) -> bool {
        self.asked.contains(key)
    }

    /// Decodes `bytes` off the loop, to place within `most` cells.
    pub(crate) fn decode(&mut self, key: String, bytes: Vec<u8>, most: (u16, u16)) {
        if self.graphics.is_none() || !self.asked.insert(key.clone()) {
            return;
        }
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let thumb = thumbnail(&bytes);
            let _ = sender.send((key, most, thumb));
            if let Some(wake) = wake {
                let _ = wake.try_send(());
            }
        });
    }

    /// Reads and decodes the file at `path` off the loop.
    pub(crate) fn decode_file(&mut self, key: String, path: std::path::PathBuf, most: (u16, u16)) {
        if self.graphics.is_none() || !self.asked.insert(key.clone()) {
            return;
        }
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let thumb = std::fs::read(&path)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| thumbnail(&bytes));
            let _ = sender.send((key, most, thumb));
            if let Some(wake) = wake {
                let _ = wake.try_send(());
            }
        });
    }

    /// Sends what finished decoding to the terminal; true when one was placed.
    pub(crate) fn poll(&mut self) -> bool {
        let mut placed = false;
        while let Ok((key, most, thumb)) = self.done.try_recv() {
            let (Some(graphics), Ok(thumb)) = (self.graphics, thumb) else {
                continue;
            };
            let (cols, rows) = cells(thumb.width, thumb.height, most, cell_pixels());
            let id = next_id();
            if transmit(graphics, id, &thumb, cols, rows).is_ok() {
                self.placed.insert(
                    key,
                    Placed {
                        id,
                        cols,
                        rows,
                        graphics,
                    },
                );
                placed = true;
            }
        }
        placed
    }

    /// Removes every image from the terminal.
    pub(crate) fn clear(&mut self) {
        self.placed.clear();
        self.asked.clear();
    }
}

/// A placed image's rows of placeholder cells.
pub(crate) fn rows((id, cols, rows): Placement) -> Vec<Line<'static>> {
    let color = Color::Rgb((id >> 16) as u8, (id >> 8) as u8, id as u8);
    (0..usize::from(rows.min(MAX_CELLS)))
        .map(|row| {
            let mut text = String::new();
            for &col in DIACRITICS.iter().take(usize::from(cols.min(MAX_CELLS))) {
                text.push(PLACEHOLDER);
                text.push(DIACRITICS[row]);
                text.push(col);
            }
            Line::from(Span::styled(text, Style::default().fg(color)))
        })
        .collect()
}

/// A terminal cell's size in pixels, else the usual 1:2.
fn cell_pixels() -> (f32, f32) {
    match crossterm::terminal::window_size() {
        Ok(size) if size.width > 0 && size.height > 0 && size.columns > 0 && size.rows > 0 => (
            f32::from(size.width) / f32::from(size.columns),
            f32::from(size.height) / f32::from(size.rows),
        ),
        _ => (8.0, 16.0),
    }
}

/// Cells for a `width` × `height` image within `most`, its shape kept.
pub(crate) fn cells(width: usize, height: usize, most: (u16, u16), cell: (f32, f32)) -> (u16, u16) {
    let (most_cols, most_rows) = (most.0.clamp(1, MAX_CELLS), most.1.clamp(1, MAX_CELLS));
    let aspect = width.max(1) as f32 / height.max(1) as f32;
    let cols_for = |rows: f32| rows * cell.1 * aspect / cell.0;
    let mut rows = f32::from(most_rows);
    let mut cols = cols_for(rows);
    if cols > f32::from(most_cols) {
        cols = f32::from(most_cols);
        rows = cols * cell.0 / (aspect * cell.1);
    }
    (
        (cols.round() as u16).clamp(1, most_cols),
        (rows.round() as u16).clamp(1, most_rows),
    )
}

fn transmit(graphics: Graphics, id: u32, thumb: &Thumb, cols: u16, rows: u16) -> Result<()> {
    let mut compressed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    compressed.write_all(&thumb.rgba)?;
    let encoded = STANDARD.encode(compressed.finish()?);
    let chunks: Vec<&[u8]> = encoded.as_bytes().chunks(4096).collect();
    let mut payload = Vec::new();
    for (index, chunk) in chunks.iter().enumerate() {
        let more = u8::from(index + 1 < chunks.len());
        let params = if index == 0 {
            format!(
                "a=T,f=32,s={},v={},i={id},o=z,U=1,c={cols},r={rows},q=2,m={more}",
                thumb.width, thumb.height
            )
        } else {
            format!("q=2,m={more}")
        };
        let command = format!("\x1b_G{params};{}\x1b\\", std::str::from_utf8(chunk)?);
        payload.extend(graphics.wrap(&command));
    }
    let mut out = std::io::stdout();
    out.write_all(&payload)?;
    out.flush()?;
    Ok(())
}

/// A PNG, JPEG, or WebP decoded and shrunk to at most `THUMB_PIXELS` a side.
pub(crate) fn thumbnail(bytes: &[u8]) -> Result<Thumb> {
    let full = if bytes.starts_with(b"\x89PNG") {
        png_rgba(bytes)?
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        jpeg_rgba(bytes)?
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        webp_rgba(bytes)?
    } else {
        bail!("Not a PNG, JPEG, or WebP image");
    };
    Ok(shrink(full))
}

fn png_rgba(bytes: &[u8]) -> Result<Thumb> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let (width, height) = {
        let info = reader.info();
        (info.width as usize, info.height as usize)
    };
    ensure!(width * height <= MAX_PIXELS, "The image is too large");
    let mut buffer = vec![0; reader.output_buffer_size().context("Invalid PNG")?];
    let frame = reader.next_frame(&mut buffer)?;
    let pixels = &buffer[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => bail!("Unexpanded PNG palette"),
    };
    ensure!(rgba.len() == width * height * 4, "Invalid PNG pixels");
    Ok(Thumb {
        rgba,
        width,
        height,
    })
}

fn jpeg_rgba(bytes: &[u8]) -> Result<Thumb> {
    use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(16_384)
        .set_max_height(16_384);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(bytes, options);
    decoder
        .decode_headers()
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let (width, height) = decoder.dimensions().context("Invalid JPEG")?;
    ensure!(width * height <= MAX_PIXELS, "The image is too large");
    let rgba = decoder.decode().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(rgba.len() == width * height * 4, "Invalid JPEG pixels");
    Ok(Thumb {
        rgba,
        width,
        height,
    })
}

fn webp_rgba(bytes: &[u8]) -> Result<Thumb> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes))?;
    decoder.set_memory_limit(MAX_PIXELS * 4);
    let (width, height) = decoder.dimensions();
    let (width, height) = (width as usize, height as usize);
    ensure!(width * height <= MAX_PIXELS, "The image is too large");
    let mut pixels = vec![0; decoder.output_buffer_size().context("Invalid WebP")?];
    decoder.read_image(&mut pixels)?;
    let rgba = if decoder.has_alpha() {
        pixels
    } else {
        pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect()
    };
    ensure!(rgba.len() == width * height * 4, "Invalid WebP pixels");
    Ok(Thumb {
        rgba,
        width,
        height,
    })
}

/// `full` averaged down to at most `THUMB_PIXELS` a side.
fn shrink(full: Thumb) -> Thumb {
    let scale = (full.width.max(full.height) as f32 / THUMB_PIXELS as f32).max(1.0);
    if scale <= 1.0 {
        return full;
    }
    let width = ((full.width as f32 / scale).round() as usize).max(1);
    let height = ((full.height as f32 / scale).round() as usize).max(1);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let (top, bottom) = (
            y * full.height / height,
            ((y + 1) * full.height / height).max(y * full.height / height + 1),
        );
        for x in 0..width {
            let (left, right) = (
                x * full.width / width,
                ((x + 1) * full.width / width).max(x * full.width / width + 1),
            );
            let mut sum = [0u32; 4];
            for sy in top..bottom.min(full.height) {
                for sx in left..right.min(full.width) {
                    let at = (sy * full.width + sx) * 4;
                    for (channel, total) in sum.iter_mut().enumerate() {
                        *total += u32::from(full.rgba[at + channel]);
                    }
                }
            }
            let count = ((bottom - top) * (right - left)).max(1) as u32;
            rgba.extend(sum.map(|total| (total / count) as u8));
        }
    }
    Thumb {
        rgba,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&vec![200; (width * height * 3) as usize])
                .unwrap();
        }
        out
    }

    #[test]
    fn an_image_shrinks_to_a_thumbnail_and_keeps_its_shape_in_cells() {
        let thumb = thumbnail(&png(960, 480)).unwrap();
        assert_eq!((thumb.width, thumb.height), (480, 240));
        assert_eq!(&thumb.rgba[..4], &[200, 200, 200, 255]);
        let small = thumbnail(&png(16, 8)).unwrap();
        assert_eq!(
            (small.width, small.height, small.rgba.len()),
            (16, 8, 16 * 8 * 4)
        );
        assert!(thumbnail(b"%PDF-1.7").is_err());
        // 2:1 in 1:2 cells: four columns a row, wide ones capped by columns.
        assert_eq!(cells(200, 100, (30, 6), (8.0, 16.0)), (24, 6));
        assert_eq!(cells(1600, 900, PHOTO, (8.0, 16.0)), (30, 8));
        assert_eq!(cells(100, 400, PHOTO, (8.0, 16.0)), (6, 12));
        assert_eq!(cells(64, 64, CHIP, (8.0, 16.0)), (4, 2));
    }

    #[test]
    fn two_views_never_give_two_images_one_id() {
        let placed = |key: &str| {
            let mut images = Images::new(None);
            images.set_graphics(Some(Graphics { passthrough: false }));
            images.decode(key.into(), png(4, 4), CHIP);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !images.poll() {
                assert!(std::time::Instant::now() < until, "never placed");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            images
        };
        // Both are held, as a computer's left for another is.
        let (here, pi) = (placed("blob:here"), placed("blob:pi"));
        let id = |images: &Images, key: &str| images.placement(key).unwrap().0;
        assert_ne!(id(&here, "blob:here"), id(&pi, "blob:pi"));
    }

    #[test]
    fn placeholder_rows_name_the_image_by_colour_and_each_cell_by_diacritics() {
        let lines = rows((0x0a0b0c, 3, 2));
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].width(), 3);
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Rgb(10, 11, 12)));
        let second: Vec<char> = lines[1].spans[0].content.chars().collect();
        assert_eq!(
            &second[..6],
            &[
                PLACEHOLDER,
                DIACRITICS[1],
                DIACRITICS[0],
                PLACEHOLDER,
                DIACRITICS[1],
                DIACRITICS[1]
            ]
        );
    }
}
