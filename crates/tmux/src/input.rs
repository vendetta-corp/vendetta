//! Typed input pinned to one pane's exact process.
use crate::{TerminalRef, Tmux};
use anyhow::{Context, Result, ensure};
use std::{
    borrow::Cow,
    io::Write,
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
};
use vendetta_protocol_rt::process::process_start;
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
        let output = tmux.act(&[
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
        self.paste_input(tmux, &submit_text(text), true)
    }

    fn paste_input(&self, _tmux: &Tmux, text: &str, submit: bool) -> Result<()> {
        let tmux = Tmux::at(&self.location)?;
        // Whether the pane's program asked for bracketed paste; tmux before 3.5
        // has no `bracket_paste_flag` and says nothing.
        let bracketed = if submit {
            let flag = tmux.call(&[
                "display-message",
                "-p",
                "-t",
                &self.pane,
                "#{bracket_paste_flag}",
            ])?;
            match flag.trim() {
                "0" => Some(false),
                "1" => Some(true),
                "" => None,
                _ => anyhow::bail!("Terminal paste mode is unavailable"),
            }
        } else {
            Some(false)
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let paste_flags = if submit && bracketed.is_some() {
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
        // Without the flag, tmux brackets the text itself (-p, as the program
        // asked) and Enter follows from a second buffer in the same command.
        let enter = (submit && bracketed.is_none()).then(|| format!("{name}-enter"));
        let load = |name: &str, bytes: &[&[u8]]| -> Result<()> {
            let mut child = tmux
                .command()
                .args(["load-buffer", "-b", name, "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()?;
            let written = (|| -> std::io::Result<()> {
                let mut stdin = child.stdin.take().unwrap();
                for part in bytes {
                    stdin.write_all(part)?;
                }
                Ok(())
            })();
            let output = child.wait_with_output()?;
            written?;
            ensure!(output.status.success(), "Could not prepare terminal paste");
            Ok(())
        };
        let result = (|| {
            let mut command = format!(
                "paste-buffer -d {paste_flags} -r -b {name} -t {}",
                self.pane
            );
            if let Some(enter) = &enter {
                load(&name, &[text.as_bytes()])?;
                load(enter, &[b"\r"])?;
                command.push_str(&format!(
                    " ; paste-buffer -d -r -b {enter} -t {}",
                    self.pane
                ));
            } else if submit {
                // Keep Enter outside the paste, but in the same terminal input
                // burst. A separate key can instead accept an agent's paste menu.
                let (open, close): (&[u8], &[u8]) = if bracketed == Some(true) {
                    (b"\x1b[200~", b"\x1b[201~")
                } else {
                    (b"", b"")
                };
                load(&name, &[open, text.as_bytes(), close, b"\r"])?;
            } else {
                load(&name, &[text.as_bytes()])?;
            }
            self.guarded(&tmux, &command)
        })();
        // The temporary buffer is private to this operation and removed even
        // when the target closes. Never replace the user's clipboard buffer.
        let _ = tmux.call(&["delete-buffer", "-b", &name]);
        if let Some(enter) = &enter {
            let _ = tmux.call(&["delete-buffer", "-b", enter]);
        }
        result
    }
}

/// Appends a trailing space when `text` (ignoring trailing newlines) ends in
/// a backslash so TUIs that treat `\`+Enter as line continuation submit
/// instead of inserting a newline, while keeping the owner's text intact.
pub fn submit_text(text: &str) -> Cow<'_, str> {
    if text.trim_end_matches(['\r', '\n']).ends_with('\\') {
        Cow::Owned(format!("{text} "))
    } else {
        Cow::Borrowed(text)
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

    #[test]
    fn submit_text_defeats_trailing_backslash_continuation_intact() {
        assert_eq!(submit_text("hello"), "hello");
        assert_eq!(
            submit_text(r#"added a repo key in "github repo api key"\"#),
            r#"added a repo key in "github repo api key"\ "#
        );
        assert_eq!(submit_text(r"foo\\"), r"foo\\ ");
        assert_eq!(submit_text("foo\\\n"), "foo\\\n ");
        assert_eq!(submit_text("foo\\\r\n"), "foo\\\r\n ");
        assert_eq!(submit_text("foo\\\nbar"), "foo\\\nbar");
        assert_eq!(submit_text("foo\\ "), "foo\\ ");
    }
}
