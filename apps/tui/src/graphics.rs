//! Optional Kitty graphics; glyph fallbacks live in `crates/ui-common`.

use ab_glyph::{Font, FontVec};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ratatui::{style::Color, text::Span};
use std::{
    collections::{HashMap, hash_map::Entry},
    io::Write,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::terminal::Terminals;

const PLACEHOLDER: &str = "\u{10eeee}\u{305}\u{305}\u{10eeee}\u{305}\u{30d} ";

pub struct LargeIcon {
    id: u32,
    payload: Vec<u8>,
    passthrough: bool,
    active: bool,
}

// Shared only during startup; providers usually resolve to the same font file.
pub struct IconRenderer {
    passthrough: bool,
    fonts: HashMap<String, FontVec>,
}

/// Kitty graphics the chooser can draw: in Kitty, or in tmux inside it
/// with passthrough on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Graphics {
    pub passthrough: bool,
}

impl Graphics {
    pub fn detect(terminals: &Terminals, client: Option<&str>) -> Result<Self> {
        let passthrough = std::env::var_os("TMUX").is_some();
        let terminal = if let Some(client) = client {
            terminals
                .viewports()
                .into_iter()
                .find(|viewport| viewport.id == client)
                .map(|viewport| viewport.terminal)
                .context("Originating terminal is unavailable")?
        } else {
            ensure!(!passthrough, "Unknown outer terminal");
            std::env::var("TERM").unwrap_or_default()
        };
        ensure!(terminal == "xterm-kitty", "Terminal graphics unavailable");
        if passthrough {
            ensure!(
                terminals.graphics_pass(client)?,
                "tmux passthrough unavailable"
            );
        }
        Ok(Self { passthrough })
    }

    /// `command` as the terminal takes it: inside tmux, passed through.
    pub fn wrap(self, command: &str) -> Vec<u8> {
        if self.passthrough {
            format!("\x1bPtmux;{}\x1b\\", command.replace('\x1b', "\x1b\x1b")).into_bytes()
        } else {
            command.as_bytes().to_vec()
        }
    }
}

impl IconRenderer {
    pub fn new(terminals: &Terminals, client: Option<&str>) -> Result<Self> {
        Ok(Self {
            passthrough: Graphics::detect(terminals, client)?.passthrough,
            fonts: HashMap::new(),
        })
    }

    pub fn prepare(&mut self, glyph: char, rgb: [u8; 3]) -> Result<LargeIcon> {
        let output = Command::new("fc-match")
            .args([
                &format!("Symbols Nerd Font:charset={:x}", glyph as u32),
                "-f",
                "%{file}",
            ])
            .output()?;
        ensure!(output.status.success(), "Symbol font unavailable");
        let path = String::from_utf8(output.stdout)?.trim().to_owned();
        let font = match self.fonts.entry(path) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let data = std::fs::read(entry.key())?;
                // Keep the font bytes, but outline only the requested glyph at render time.
                let font = FontVec::try_from_vec(data).context("Invalid symbol font")?;
                entry.insert(font)
            }
        };
        LargeIcon::render(font, glyph, rgb, self.passthrough)
    }
}

impl LargeIcon {
    fn render(font: &FontVec, glyph: char, rgb: [u8; 3], passthrough: bool) -> Result<Self> {
        let glyph = font.glyph_id(glyph);
        ensure!(glyph.0 != 0, "Provider glyph unavailable");
        // ab_glyph scales by text height, not em size. Preserve 64 pixels per em.
        let scale = 64.0 * font.height_unscaled()
            / font.units_per_em().context("Invalid symbol font scale")?;
        let outlined = font
            .outline_glyph(glyph.with_scale(scale))
            .context("Empty provider glyph")?;
        let bounds = outlined.px_bounds();
        let (width, height) = (bounds.width() as usize, bounds.height() as usize);
        ensure!(width > 0 && height > 0, "Empty provider glyph");
        // Cropping to the glyph's ink bounds gives the app control over its size,
        // even if the terminal's regular fallback font uses a compact Mono glyph.
        let mut rgba = vec![0; width * height * 4];
        let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
        outlined.draw(|x, y, coverage| {
            let offset = (y as usize * width + x as usize) * 4;
            let alpha = (coverage * 255.0).round() as u8;
            rgba[offset..offset + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
            if alpha != 0 {
                left = left.min(x as usize);
                top = top.min(y as usize);
                right = right.max(x as usize + 1);
                bottom = bottom.max(y as usize + 1);
            }
        });
        ensure!(left < right && top < bottom, "Empty provider glyph");
        // Outline bounds can include Bézier control points outside the ink.
        // Remove their empty margin before stretching the image into two cells.
        let (ink_width, ink_height) = (right - left, bottom - top);
        if ink_width != width || ink_height != height {
            for row in 0..ink_height {
                let source = ((top + row) * width + left) * 4;
                rgba.copy_within(source..source + ink_width * 4, row * ink_width * 4);
            }
            rgba.truncate(ink_width * ink_height * 4);
        }
        let (width, height) = (ink_width, ink_height);
        let id = ((SystemTime::now().duration_since(UNIX_EPOCH)?.subsec_nanos()
            ^ std::process::id())
            & 0xffffff)
            .max(1);
        let mut compressed =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        compressed.write_all(&rgba)?;
        let encoded = STANDARD.encode(compressed.finish()?);
        let mut icon = Self {
            id,
            payload: Vec::new(),
            passthrough,
            active: false,
        };
        let chunks: Vec<_> = encoded.as_bytes().chunks(4096).collect();
        for (index, chunk) in chunks.iter().enumerate() {
            let more = u8::from(index + 1 < chunks.len());
            let params = if index == 0 {
                format!("a=T,f=32,s={width},v={height},i={id},o=z,U=1,c=2,r=1,q=2,m={more}")
            } else {
                format!("q=2,m={more}")
            };
            let command = format!("\x1b_G{params};{}\x1b\\", std::str::from_utf8(chunk)?);
            icon.payload.extend(icon.wrap(&command));
        }
        Ok(icon)
    }

    fn wrap(&self, command: &str) -> Vec<u8> {
        if self.passthrough {
            format!("\x1bPtmux;{}\x1b\\", command.replace('\x1b', "\x1b\x1b")).into_bytes()
        } else {
            command.as_bytes().to_vec()
        }
    }

    pub fn start(mut self) -> Result<Self> {
        std::io::stdout().write_all(&self.payload)?;
        std::io::stdout().flush()?;
        self.active = true;
        Ok(self)
    }

    pub fn span(&self) -> Span<'static> {
        Span::styled(
            PLACEHOLDER,
            Color::Rgb((self.id >> 16) as u8, (self.id >> 8) as u8, self.id as u8),
        )
    }
}

impl Drop for LargeIcon {
    fn drop(&mut self) {
        if self.active {
            let command = self.wrap(&format!("\x1b_Ga=d,d=I,i={},q=2\x1b\\", self.id));
            let _ = std::io::stdout().write_all(&command);
            let _ = std::io::stdout().flush();
        }
    }
}
