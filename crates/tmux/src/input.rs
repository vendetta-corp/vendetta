//! Typed input pinned to one pane's exact process.
use crate::{TerminalRef, Tmux};
use anyhow::{Context, Result, ensure};
use std::{
    io::Write,
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
};
use vendetta_protocol::process::process_start;
use vendetta_terminal::KeyPress;

pub struct Target {
    pane: String,
    location: TerminalRef,
    pid: u32,
    start: String,
}

impl Target {
    pub fn new(pin: &vendetta_terminal::Pin) -> Result<Self> {
        ensure!(!pin.start.is_empty(), "The preview pane has closed.");
        let pane = pin.location.pane().unwrap_or(&pin.location.target);
        ensure!(crate::exact_id(pane, '%'), "Invalid preview pane");
        Ok(Self {
            pane: pane.to_owned(),
            location: pin.location.clone(),
            pid: pin.pid,
            start: pin.start.clone(),
        })
    }

    fn guarded(&self, _tmux: &Tmux, command: &str) -> Result<()> {
        let tmux = Tmux::at(&self.location)?;
        ensure!(
            process_start(self.pid) == self.start,
            "The preview pane closed or restarted."
        );
        // Check in tmux's command queue too: a respawn between discovery and
        // input must not send a keystroke to a replacement process.
        let condition = format!(
            "#{{&&:#{{==:#{{pane_pid}},{}}},#{{==:#{{pane_dead}},0}}}}",
            self.pid
        );
        // Draft typing in a pinned preview need not attach the project session.
        // Record only an opaque revision, atomically ordered before the input in
        // tmux's queue, so idle shutdown sees local activity without prompt bytes.
        vendetta_instance::instance_local! {
            static REVISION: AtomicU64 = AtomicU64::new(0);
        }
        let revision = format!(
            "{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos(),
            REVISION.fetch_add(1, Ordering::Relaxed)
        );
        let command = format!(
            "set-option -p -t {} @vendetta_input_revision {revision} ; {command}",
            self.pane,
        );
        let output = tmux.call(&[
            "if-shell",
            "-F",
            "-t",
            &self.pane,
            &condition,
            &command,
            "display-message -p 'The preview pane closed or restarted.'",
        ])?;
        ensure!(output.trim().is_empty(), "{}", output.trim());
        Ok(())
    }

    pub fn key(&self, tmux: &Tmux, key: &KeyPress) -> Result<()> {
        let keys = encode(key).context("Unknown key")?;
        self.guarded(tmux, &format!("send-keys -t {} {keys}", self.pane))
    }

    pub fn paste(&self, tmux: &Tmux, text: &str) -> Result<()> {
        self.paste_input(tmux, text, false)
    }

    pub fn submit(&self, tmux: &Tmux, text: &str) -> Result<()> {
        self.paste_input(tmux, text, true)
    }

    fn paste_input(&self, _tmux: &Tmux, text: &str, submit: bool) -> Result<()> {
        let tmux = Tmux::at(&self.location)?;
        let bracketed = if submit {
            let flag = tmux.call(&[
                "display-message",
                "-p",
                "-t",
                &self.pane,
                "#{bracket_paste_flag}",
            ])?;
            ensure!(
                matches!(flag.trim(), "0" | "1"),
                "Terminal paste mode is unavailable"
            );
            flag.trim() == "1"
        } else {
            false
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let paste_flags = if submit {
            // New tmux sanitizes buffer control bytes unless -S is requested;
            // older supported servers already paste them literally.
            let usage = tmux.call(&["list-commands", "paste-buffer"])?;
            if usage
                .split_whitespace()
                .any(|part| part.starts_with("[-") && part.contains('S'))
            {
                "-S"
            } else {
                ""
            }
        } else {
            "-p"
        };
        let name = format!(
            "vendetta-input-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let result = (|| {
            let mut child = tmux
                .command()
                .args(["load-buffer", "-b", &name, "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()?;
            let written = (|| -> std::io::Result<()> {
                let mut stdin = child.stdin.take().unwrap();
                if bracketed {
                    stdin.write_all(b"\x1b[200~")?;
                }
                stdin.write_all(text.as_bytes())?;
                if submit {
                    // Keep Enter outside the paste, but in the same terminal input
                    // burst. A separate key can instead accept an agent's paste menu.
                    if bracketed {
                        stdin.write_all(b"\x1b[201~")?;
                    }
                    stdin.write_all(b"\r")?;
                }
                Ok(())
            })();
            let output = child.wait_with_output()?;
            written?;
            ensure!(output.status.success(), "Could not prepare terminal paste");
            self.guarded(
                &tmux,
                &format!(
                    "paste-buffer -d {paste_flags} -r -b {name} -t {}",
                    self.pane
                ),
            )
        })();
        // The temporary buffer is private to this operation and removed even
        // when the target closes. Never replace the user's clipboard buffer.
        let _ = tmux.call(&["delete-buffer", "-b", &name]);
        result
    }
}

/// A key's `send-keys` arguments; `None` for a name that names no key.
pub(crate) fn encode(key: &KeyPress) -> Option<String> {
    let mut characters = key.key.chars();
    if let (Some(mut ch), None) = (characters.next(), characters.next()) {
        if key.shift {
            ch = ch.to_ascii_uppercase();
        }
        let mut bytes = vec![];
        if key.alt {
            bytes.push(0x1b);
        }
        if key.ctrl {
            let ch = ch.to_ascii_uppercase();
            bytes.push(match ch {
                ' ' | '2' => 0,
                '3' => 0x1b,
                '4' => 0x1c,
                '5' => 0x1d,
                '6' => 0x1e,
                '7' => 0x1f,
                '?' | '8' => 0x7f,
                '@'..='_' => ch as u8 & 0x1f,
                _ => return None,
            });
        } else {
            bytes.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
        }
        // Only generated hex reaches the tmux command parser, including for
        // quotes, semicolons, dollar signs, and Unicode input.
        return Some(format!(
            "-H {}",
            bytes
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    let mut shift = key.shift;
    let name = match key.key.as_str() {
        "enter" => "Enter".into(),
        "backspace" => "BSpace".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "page_up" => "PPage".into(),
        "page_down" => "NPage".into(),
        "tab" => "Tab".into(),
        "backtab" => {
            shift = false;
            "BTab".into()
        }
        "delete" => "DC".into(),
        "insert" => "IC".into(),
        "escape" => "Escape".into(),
        "null" => return Some("-H 00".into()),
        name => {
            let number: u8 = name.strip_prefix('f')?.parse().ok()?;
            format!("F{number}")
        }
    };
    Some(format!(
        "{}{}{}{name}",
        if key.ctrl { "C-" } else { "" },
        if key.alt { "M-" } else { "" },
        if shift { "S-" } else { "" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encodes_literal_input_and_keeps_terminal_key_semantics() {
        let key = |name: &str, ctrl, alt, shift| {
            encode(&KeyPress {
                key: name.into(),
                ctrl,
                alt,
                shift,
            })
        };
        assert_eq!(key(";", false, false, false).unwrap(), "-H 3b");
        assert_eq!(key("界", false, false, false).unwrap(), "-H e7 95 8c");
        assert_eq!(key("c", true, false, false).unwrap(), "-H 03");
        assert_eq!(key("q", false, true, false).unwrap(), "-H 1b 71");
        assert_eq!(key("a", false, false, true).unwrap(), "-H 41");
        assert_eq!(key("enter", false, false, true).unwrap(), "S-Enter");
        assert_eq!(key("left", true, false, false).unwrap(), "C-Left");
        assert_eq!(key("backtab", false, false, true).unwrap(), "BTab");
        assert_eq!(key("f12", false, false, false).unwrap(), "F12");
        assert_eq!(key("null", false, false, false).unwrap(), "-H 00");
        assert_eq!(key("hyper", false, false, false), None);
    }
}
