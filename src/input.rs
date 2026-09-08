use crate::{
    codex::process_start,
    tmux::{Pane, Tmux},
};
use anyhow::{Result, ensure};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::{
    io::Write,
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
};

pub struct Target {
    pane: String,
    pid: u32,
    start: String,
}

impl Target {
    pub fn new(pane: &Pane) -> Result<Self> {
        let start = process_start(pane.pid);
        ensure!(
            !pane.dead && !start.is_empty(),
            "The preview pane has closed."
        );
        ensure!(
            pane.id
                .strip_prefix('%')
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit())),
            "Invalid preview pane"
        );
        Ok(Self {
            pane: pane.id.clone(),
            pid: pane.pid,
            start,
        })
    }

    pub fn matches(&self, pane: &Pane) -> bool {
        pane.id == self.pane && pane.pid == self.pid && !pane.dead
    }

    fn guarded(&self, tmux: &Tmux, command: &str) -> Result<()> {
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
        let output = tmux.call(&[
            "if-shell",
            "-F",
            "-t",
            &self.pane,
            &condition,
            command,
            "display-message -p 'The preview pane closed or restarted.'",
        ])?;
        ensure!(output.trim().is_empty(), "{}", output.trim());
        Ok(())
    }

    pub fn key(&self, tmux: &Tmux, key: KeyEvent) -> Result<()> {
        if let Some(keys) = encode(key) {
            self.guarded(tmux, &format!("send-keys -t {} {keys}", self.pane))?;
        }
        Ok(())
    }

    pub fn paste(&self, tmux: &Tmux, text: &str) -> Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "muxscope-input-{}-{}",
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
            let written = child.stdin.take().unwrap().write_all(text.as_bytes());
            let output = child.wait_with_output()?;
            written?;
            ensure!(output.status.success(), "Could not prepare terminal paste");
            self.guarded(
                tmux,
                &format!("paste-buffer -d -p -r -b {name} -t {}", self.pane),
            )
        })();
        // The temporary buffer is private to this operation and removed even
        // when the target closes. Never replace the user's clipboard buffer.
        let _ = tmux.call(&["delete-buffer", "-b", &name]);
        result
    }
}

fn encode(key: KeyEvent) -> Option<String> {
    let mut modifiers = key.modifiers;
    if modifiers.intersects(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META) {
        return None;
    }
    if let KeyCode::Char(mut ch) = key.code {
        if modifiers.contains(KeyModifiers::SHIFT) {
            ch = ch.to_ascii_uppercase();
        }
        let mut bytes = vec![];
        if modifiers.contains(KeyModifiers::ALT) {
            bytes.push(0x1b);
        }
        if modifiers.contains(KeyModifiers::CONTROL) {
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
    let name = match key.code {
        KeyCode::Enter => "Enter".into(),
        KeyCode::Backspace => "BSpace".into(),
        KeyCode::Left => "Left".into(),
        KeyCode::Right => "Right".into(),
        KeyCode::Up => "Up".into(),
        KeyCode::Down => "Down".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        KeyCode::PageUp => "PPage".into(),
        KeyCode::PageDown => "NPage".into(),
        KeyCode::Tab => "Tab".into(),
        KeyCode::BackTab => {
            modifiers.remove(KeyModifiers::SHIFT);
            "BTab".into()
        }
        KeyCode::Delete => "DC".into(),
        KeyCode::Insert => "IC".into(),
        KeyCode::F(n) => format!("F{n}"),
        KeyCode::Esc => "Escape".into(),
        KeyCode::Null => return Some("-H 00".into()),
        _ => return None,
    };
    Some(format!(
        "{}{}{}{name}",
        if modifiers.contains(KeyModifiers::CONTROL) {
            "C-"
        } else {
            ""
        },
        if modifiers.contains(KeyModifiers::ALT) {
            "M-"
        } else {
            ""
        },
        if modifiers.contains(KeyModifiers::SHIFT) {
            "S-"
        } else {
            ""
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encodes_literal_input_and_keeps_terminal_key_semantics() {
        let key = |code, mods| encode(KeyEvent::new(code, mods)).unwrap();
        assert_eq!(key(KeyCode::Char(';'), KeyModifiers::NONE), "-H 3b");
        assert_eq!(key(KeyCode::Char('界'), KeyModifiers::NONE), "-H e7 95 8c");
        assert_eq!(key(KeyCode::Char('c'), KeyModifiers::CONTROL), "-H 03");
        assert_eq!(key(KeyCode::Char('q'), KeyModifiers::ALT), "-H 1b 71");
        assert_eq!(key(KeyCode::Enter, KeyModifiers::SHIFT), "S-Enter");
        assert_eq!(key(KeyCode::Left, KeyModifiers::CONTROL), "C-Left");
    }
}
