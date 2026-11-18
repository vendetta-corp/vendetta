//! The terminal's clipboard: OSC 52, which the outer terminal applies. In
//! tmux it goes plainly, for `set-clipboard on`, and wrapped for
//! `allow-passthrough`; one that takes neither drops it, unseen.
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::Write;

/// The bytes that put `text` on the clipboard, wrapped for tmux too when
/// `tmux`.
pub(crate) fn sequence(text: &str, tmux: bool) -> Vec<u8> {
    let osc = format!("\x1b]52;c;{}\x07", STANDARD.encode(text));
    let mut bytes = osc.clone().into_bytes();
    if tmux {
        bytes.extend(format!("\x1bPtmux;{}\x1b\\", osc.replace('\x1b', "\x1b\x1b")).into_bytes());
    }
    bytes
}

/// Puts `text` on the clipboard of the terminal the chooser draws in.
pub(crate) fn copy(text: &str) {
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(&sequence(text, std::env::var_os("TMUX").is_some()));
    let _ = stdout.flush();
}

#[cfg(test)]
mod tests {
    use super::sequence;

    #[test]
    fn osc_52_plain_and_through_tmux() {
        assert_eq!(sequence("hi", false), b"\x1b]52;c;aGk=\x07");
        assert_eq!(
            sequence("hi", true),
            b"\x1b]52;c;aGk=\x07\x1bPtmux;\x1b\x1b]52;c;aGk=\x07\x1b\\"
        );
    }
}
