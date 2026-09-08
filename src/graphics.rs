use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ratatui::{style::Color, text::Span};
use std::{
    collections::{HashMap, hash_map::Entry},
    io::Write,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::tmux::Tmux;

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
    fonts: HashMap<String, fontdue::Font>,
}

impl IconRenderer {
    pub fn new(tmux: &Tmux, client: Option<&str>) -> Result<Self> {
        let passthrough = std::env::var_os("TMUX").is_some();
        let terminal = if let Some(client) = client {
            tmux.call(&["list-clients", "-F", "#{client_name}\x1f#{client_termname}"])?
                .lines()
                .find_map(|line| {
                    line.split_once('\x1f')
                        .filter(|(name, _)| *name == client)
                        .map(|(_, term)| term.to_owned())
                })
                .context("Originating terminal is unavailable")?
        } else {
            ensure!(!passthrough, "Unknown outer terminal");
            std::env::var("TERM").unwrap_or_default()
        };
        ensure!(terminal == "xterm-kitty", "Terminal graphics unavailable");
        if passthrough {
            let allowed = tmux.call(&["show-options", "-gv", "allow-passthrough"])?;
            ensure!(
                matches!(allowed.trim(), "on" | "all"),
                "tmux passthrough unavailable"
            );
        }
        Ok(Self {
            passthrough,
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
                let font = fontdue::Font::from_bytes(data, fontdue::FontSettings::default())
                    .map_err(anyhow::Error::msg)?;
                entry.insert(font)
            }
        };
        LargeIcon::render(font, glyph, rgb, self.passthrough)
    }
}

impl LargeIcon {
    fn render(font: &fontdue::Font, glyph: char, rgb: [u8; 3], passthrough: bool) -> Result<Self> {
        ensure!(
            font.lookup_glyph_index(glyph) != 0,
            "Provider glyph unavailable"
        );
        let (metrics, bitmap) = font.rasterize(glyph, 64.0);
        ensure!(
            metrics.width > 0 && metrics.height > 0,
            "Empty provider glyph"
        );
        // Cropping to the glyph's ink bounds gives the app control over its size,
        // even if the terminal's regular fallback font uses a compact Mono glyph.
        let rgba: Vec<u8> = bitmap
            .into_iter()
            .flat_map(|alpha| [rgb[0], rgb[1], rgb[2], alpha])
            .collect();
        let id = ((SystemTime::now().duration_since(UNIX_EPOCH)?.subsec_nanos()
            ^ std::process::id())
            & 0xffffff)
            .max(1);
        let encoded = STANDARD.encode(rgba);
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
                format!(
                    "a=T,f=32,s={},v={},i={id},U=1,c=2,r=1,q=2,m={more}",
                    metrics.width, metrics.height
                )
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
