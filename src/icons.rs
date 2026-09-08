use crate::{codex::State, config::Icons};
use std::process::Command;

#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Icon {
    Codex,
    Pi,
    Running,
    Input,
    Approval,
    Idle,
    Unknown,
    Expanded,
    Collapsed,
    Pane,
    Selected,
    Tagged,
    Follow,
    Pan,
    Active,
}

// Nerd Fonts glyphnames.json. Keep the order aligned with Icon above.
const GLYPHS: [(&str, &str); 15] = [
    ("\u{ec81}", "Codex"), // nf-cod-openai
    ("\u{e22c}", "pi"),    // nf-fae-pi
    ("\u{f04b}", "▶"),     // nf-fa-play
    ("\u{f173b}", "?"),    // nf-md-message_question_outline
    ("\u{f0ecd}", "!"),    // nf-md-shield_alert_outline
    ("\u{f04c}", "○"),     // nf-fa-pause
    ("\u{f059}", "◇"),     // nf-fa-circle_question
    ("\u{eab4}", "▾"),     // nf-cod-chevron_down
    ("\u{eab6}", "▸"),     // nf-cod-chevron_right
    ("\u{ea85}", "└"),     // nf-cod-terminal
    ("\u{f0da}", "›"),     // nf-fa-caret_right
    ("\u{f02b}", "◆"),     // nf-fa-tag
    ("\u{f01a4}", "↳"),    // nf-md-crosshairs_gps
    ("\u{f0bb4}", "↔"),    // nf-md-pan
    ("\u{f069}", "*"),     // nf-fa-asterisk
];

pub struct IconSet {
    labels: [&'static str; GLYPHS.len()],
}

impl IconSet {
    pub fn detect(mode: Icons) -> Self {
        Self::resolve(mode, |glyph| {
            let code = glyph.chars().next().unwrap() as u32;
            // Check exact coverage: older Nerd Fonts may lack newer icons.
            // Missing fontconfig or a failed query gives a readable fallback.
            Command::new("fc-list")
                .args([&format!(":charset={code:x}"), "-f", "%{family}\n"])
                .output()
                .is_ok_and(|output| {
                    output.status.success()
                        && String::from_utf8_lossy(&output.stdout)
                            .lines()
                            .any(|family| family.to_ascii_lowercase().contains("nerd font"))
                })
        })
    }

    fn resolve(mode: Icons, available: impl Fn(&str) -> bool) -> Self {
        Self {
            labels: GLYPHS.map(|(glyph, fallback)| match mode {
                Icons::Nerd => glyph,
                Icons::Text => fallback,
                Icons::Auto if available(glyph) => glyph,
                Icons::Auto => fallback,
            }),
        }
    }

    pub fn get(&self, icon: Icon) -> &'static str {
        self.labels[icon as usize]
    }

    pub fn state(&self, state: State) -> &'static str {
        self.get(match state {
            State::Running => Icon::Running,
            State::Input => Icon::Input,
            State::Approval => Icon::Approval,
            State::Idle => Icon::Idle,
            State::Unknown => Icon::Unknown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_fallback_is_independent_for_each_glyph() {
        let icons = IconSet::resolve(Icons::Auto, |glyph| glyph == "\u{e22c}");
        assert_eq!(icons.get(Icon::Codex), "Codex");
        assert_eq!(icons.get(Icon::Pi), "\u{e22c}");
        assert_eq!(icons.state(State::Running), "▶");
        let icons = IconSet::resolve(Icons::Auto, |_| false);
        assert_eq!(icons.get(Icon::Pi), "pi");
        assert_eq!(icons.get(Icon::Collapsed), "▸");
    }

    #[test]
    fn explicit_modes_do_not_probe_local_fonts() {
        let icons = IconSet::resolve(Icons::Nerd, |_| panic!("must not query fonts"));
        assert_eq!(icons.get(Icon::Codex), "\u{ec81}");
        assert_eq!(icons.get(Icon::Pi), "\u{e22c}");
        assert_eq!(icons.state(State::Approval), "\u{f0ecd}");
        let icons = IconSet::resolve(Icons::Text, |_| panic!("must not query fonts"));
        assert_eq!(icons.get(Icon::Codex), "Codex");
        assert_eq!(icons.get(Icon::Pi), "pi");
        assert_eq!(icons.state(State::Approval), "!");
    }
}
