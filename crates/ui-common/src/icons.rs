//! Shared colour parsing and harness/state icon helpers for UIs.

use vendetta_protocol::{HarnessInfo, IconRef, State};

pub use vendetta_protocol::Icons;

/// A colour as red, green, and blue, which each client turns into its own;
/// shown as `#RRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// `#rrggbb`, as a harness declares its colour.
    pub fn parse(hex: &str) -> Option<Self> {
        let hex = hex.strip_prefix('#')?;
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
        Some(Self(byte(0)?, byte(2)?, byte(4)?))
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Icon {
    Running,
    Input,
    Approval,
    Idle,
    Unknown,
    Exited,
    Expanded,
    Collapsed,
    Pane,
    Selected,
    Tagged,
    Follow,
    Pan,
    Active,
    Task,
    Microphone,
    Bell,
    Clock,
    Manager,
    Muted,
    Kept,
    /// An agent, or a project, that runs in a project sandbox.
    Sandbox,
    /// A sandbox agent whose sandbox is stopped.
    Stopped,
    /// A sandbox agent whose sandbox's link is down.
    Unreachable,
    /// An agent a project's `vendetta.toml` declares.
    Declared,
    /// A declared agent the owner paused.
    Paused,
    /// A declared agent that failed and waits for the owner.
    Failed,
    /// A declared agent whose start may or may not have happened.
    Uncertain,
    /// A conversation its project file no longer manages.
    Superseded,
    /// Something a trusted project file added, waiting for the owner's approval.
    Awaiting,
    /// A project file waiting for the owner's trust.
    Untrusted,
    /// A project file that does not parse or check.
    Invalid,
    /// A trusted project file that is gone or empty.
    Missing,
    /// An agent, or a project, another person shares with this one.
    Received,
    /// An agent, or a project, this person shares with others.
    Given,
    /// A conversation deleted once idle.
    Ephemeral,
    /// A declared agent stopped while idle, until something prompts it.
    IdleStopped,
    /// An agent waiting for its provider's usage limit to reset.
    Limited,
    /// An agent of a harness this client does not know, or that declares no icon.
    Agent,
    /// An agent, or a project, the owner pinned.
    Pinned,
}

// Nerd Fonts glyphnames.json. Keep the order aligned with Icon above.
const GLYPHS: [(&str, &str); 40] = [
    ("\u{f04b}", "▶"),      // nf-fa-play
    ("\u{f128}", "?"),      // nf-fa-question
    ("\u{f0ecd}", "!"),     // nf-md-shield_alert_outline
    ("\u{f04c}", "○"),      // nf-fa-pause
    ("\u{f059}", "◇"),      // nf-fa-circle_question
    ("\u{f011}", "×"),      // nf-fa-power_off
    ("\u{eab4}", "▾"),      // nf-cod-chevron_down
    ("\u{eab6}", "▸"),      // nf-cod-chevron_right
    ("\u{ea85}", "└"),      // nf-cod-terminal
    ("\u{f0da}", "›"),      // nf-fa-caret_right
    ("\u{f02b}", "◆"),      // nf-fa-tag
    ("\u{f01a4}", "↳"),     // nf-md-crosshairs_gps
    ("\u{f0bb4}", "↔"),     // nf-md-pan
    ("\u{f069}", "*"),      // nf-fa-asterisk
    ("\u{f0ae}", "☐"),      // nf-fa-tasks
    ("\u{f130}", "●"),      // nf-fa-microphone
    ("\u{f0f3}", "◉"),      // nf-fa-bell
    ("\u{f017}", "◷"),      // nf-fa-clock_o
    ("\u{f0e8}", "⚑"),      // nf-fa-sitemap
    ("\u{f1f6}", "⊘"),      // nf-fa-bell_slash
    ("\u{f00c0}", "※"),     // nf-md-bookmark
    ("\u{f308}", "▣"),      // nf-linux-docker
    ("\u{f04d}", "■"),      // nf-fa-stop
    ("\u{f127}", "⌁"),      // nf-fa-chain_broken
    ("\u{f15c}", "≡"),      // nf-fa-file_text
    ("\u{f28b}", "‖"),      // nf-fa-pause_circle
    ("\u{f057}", "✗"),      // nf-fa-times_circle
    ("\u{f071}", "⚠"),      // nf-fa-warning
    ("\u{f05e}", "⊖"),      // nf-fa-ban
    ("\u{f252}", "⧗"),      // nf-fa-hourglass_half
    ("\u{f023}", "⚿"),      // nf-fa-lock
    ("\u{f06a}", "‼"),      // nf-fa-exclamation_circle
    ("\u{f016}", "∅"),      // nf-fa-file_o
    ("\u{f04e1}", "⇄"),     // nf-md-swap_horizontal
    ("\u{f1e0}", "⇉"),      // nf-fa-share_alt
    ("\u{f253}", "⧖"),      // nf-fa-hourglass_end
    ("\u{f04b2}", "☾"),     // nf-md-sleep
    ("\u{f0e4}", "◑"),      // nf-fa-dashboard
    ("\u{f06a9}", "Agent"), // nf-md-robot
    ("\u{f0403}", "⚲"),     // nf-md-pin
];

/// The code point ranges local Nerd Fonts cover, from fontconfig.
pub fn nerd_fonts() -> Vec<(u32, u32)> {
    // Request only these properties so fontconfig deduplicates faces with
    // identical family/coverage. Keep the inventory per-glyph: matching a
    // combined charset would exclude fonts covering only some icons.
    vendetta_instance::command("fc-list")
        .args([":", "family", "charset", "-f", "%{family}\t%{charset}\n"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| nerd_font_coverage(&String::from_utf8_lossy(&output.stdout)).0)
        .unwrap_or_default()
}

/// The built-in worker icons' Nerd Font glyphs (docs/app-protocol.md, "Workers").
const WORKER_GLYPHS: [(&str, &str); 7] = [
    ("linux", "\u{f17c}"),        // nf-fa-linux
    ("apple", "\u{f179}"),        // nf-fa-apple
    ("desktop", "\u{f108}"),      // nf-fa-desktop
    ("laptop", "\u{f109}"),       // nf-fa-laptop
    ("server", "\u{f233}"),       // nf-fa-server
    ("raspberry-pi", "\u{f315}"), // nf-linux-raspberry_pi
    ("cloud", "\u{f0c2}"),        // nf-fa-cloud
];

/// The colour of the generic agent icon.
const AGENT_COLOR: Rgb = Rgb(127, 132, 156);

pub struct IconSet {
    labels: [&'static str; GLYPHS.len()],
    mode: Icons,
    /// The code points local Nerd Fonts cover, for glyphs harnesses declare.
    coverage: Coverage,
}

/// Code point ranges, inclusive.
#[derive(Default)]
struct Coverage(Vec<(u32, u32)>);

impl Coverage {
    fn covers(&self, glyph: &str) -> bool {
        glyph.chars().next().is_some_and(|c| {
            let c = c as u32;
            self.0
                .iter()
                .any(|&(start, end)| (start..=end).contains(&c))
        })
    }
}

impl IconSet {
    pub fn detect(mode: Icons) -> Self {
        // Explicit modes never query local fonts.
        let coverage = if matches!(mode, Icons::Auto) {
            Coverage(nerd_fonts())
        } else {
            Coverage::default()
        };
        Self::resolve(mode, coverage)
    }

    /// The set for `mode` with the Nerd Font coverage read before, as
    /// [`IconSet::ranges`] gave it, where asking fontconfig again would be slow.
    pub fn with_ranges(mode: Icons, ranges: Vec<(u32, u32)>) -> Self {
        Self::resolve(mode, Coverage(ranges))
    }

    /// The code point ranges local Nerd Fonts cover, as detected.
    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.coverage.0
    }

    pub fn mode(&self) -> Icons {
        self.mode
    }

    fn resolve(mode: Icons, coverage: Coverage) -> Self {
        let labels = GLYPHS.map(|(glyph, fallback)| match mode {
            Icons::Nerd => glyph,
            Icons::Text => fallback,
            Icons::Auto if coverage.covers(glyph) => glyph,
            Icons::Auto => fallback,
        });
        Self {
            labels,
            mode,
            coverage,
        }
    }

    pub fn get(&self, icon: Icon) -> &'static str {
        self.labels[icon as usize]
    }

    /// A harness's declared glyph, or its fallback where fonts lack it, and
    /// its colour; the generic agent icon for none.
    pub fn harness<'a>(&'a self, harness: Option<&'a HarnessInfo>) -> (&'a str, Rgb) {
        self.icon(harness.map(|harness| &harness.icon))
    }

    /// [`IconSet::harness`] for an icon a harness declared, as one carried
    /// apart from its harness.
    pub fn icon<'a>(&'a self, icon: Option<&'a IconRef>) -> (&'a str, Rgb) {
        let Some(icon) = icon else {
            return (self.get(Icon::Agent), AGENT_COLOR);
        };
        let label = match (self.glyph(&icon.glyph), icon.fallback.is_empty()) {
            (Some(glyph), _) => glyph,
            (None, false) => icon.fallback.as_str(),
            (None, true) => self.get(Icon::Agent),
        };
        (label, Rgb::parse(&icon.color).unwrap_or(AGENT_COLOR))
    }

    /// A worker's icon as the kit names it (`worker_icon`): a built-in one's
    /// Nerd Font glyph where fonts have it, an emoji as it is; `None` for a
    /// built-in one the fonts lack, which the client words instead.
    pub fn worker<'a>(&self, icon: &'a str) -> Option<&'a str> {
        let Some((_, glyph)) = WORKER_GLYPHS.iter().find(|(name, _)| *name == icon) else {
            return Some(icon).filter(|icon| !icon.is_empty());
        };
        self.glyph(glyph)
    }

    /// A Nerd Font glyph someone else declares, such as a kind of run's, where
    /// fonts have it.
    pub fn glyph<'a>(&self, glyph: &'a str) -> Option<&'a str> {
        let nerd = match self.mode {
            Icons::Nerd => true,
            Icons::Text => false,
            Icons::Auto => self.coverage.covers(glyph),
        };
        (nerd && !glyph.is_empty()).then_some(glyph)
    }

    pub fn state(&self, state: State) -> &'static str {
        self.get(match state {
            State::Running => Icon::Running,
            State::Input => Icon::Input,
            State::Approval => Icon::Approval,
            State::Limited => Icon::Limited,
            State::Idle => Icon::Idle,
            State::Unknown => Icon::Unknown,
        })
    }
}

fn nerd_font_coverage(inventory: &str) -> Coverage {
    let mut ranges = Vec::new();
    for line in inventory.lines() {
        let Some((family, charset)) = line.split_once('\t') else {
            continue;
        };
        if !family.to_ascii_lowercase().contains("nerd font") {
            continue;
        }
        for range in charset.split_ascii_whitespace() {
            let (start, end) = range.split_once('-').unwrap_or((range, range));
            let (Ok(start), Ok(end)) =
                (u32::from_str_radix(start, 16), u32::from_str_radix(end, 16))
            else {
                continue;
            };
            if start <= end {
                ranges.push((start, end));
            }
        }
    }
    Coverage(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_inventory_checks_ranges_and_combines_only_nerd_font_coverage() {
        let inventory = "Generic Font\tec81 f128\n\
            Older Nerd Font\te200-e2a9 f04b-f04c\n\
            Symbols NERD FONT,Symbols NF\tf0ecd\n\
            Broken Nerd Font\tnot-hex ec81- eab6-eab4 100000000\n";
        let icons = IconSet::resolve(Icons::Auto, nerd_font_coverage(inventory));
        assert_eq!(icons.state(State::Running), "\u{f04b}");
        assert_eq!(icons.state(State::Idle), "\u{f04c}");
        assert_eq!(icons.state(State::Approval), "\u{f0ecd}");
        assert_eq!(icons.state(State::Input), "?");
        assert_eq!(icons.get(Icon::Collapsed), "▸");
        assert!(nerd_font_coverage("").0.is_empty());
        assert!(nerd_font_coverage("malformed output").0.is_empty());
    }

    #[test]
    fn a_worker_icon_is_its_glyph_where_fonts_have_it_and_an_emoji_as_it_is() {
        let icons = IconSet::resolve(Icons::Auto, nerd_font_coverage("Sym Nerd Font\tf179\n"));
        assert_eq!(icons.worker("apple"), Some("\u{f179}"));
        assert_eq!(icons.worker("linux"), None);
        assert_eq!(icons.worker("🦊"), Some("🦊"));
        assert_eq!(icons.worker(""), None);
        let text = IconSet::resolve(Icons::Text, Coverage::default());
        assert_eq!(text.worker("apple"), None);
        assert_eq!(text.worker("🦊"), Some("🦊"));
        // One declared elsewhere, as a kind of run's.
        assert_eq!(icons.glyph("\u{f179}"), Some("\u{f179}"));
        assert_eq!(icons.glyph("\u{f09b}"), None);
        assert_eq!(text.glyph("\u{f179}"), None);
        assert_eq!(icons.glyph(""), None);
    }

    #[test]
    fn every_built_in_worker_icon_has_a_glyph() {
        let nerd = IconSet::resolve(Icons::Nerd, Coverage::default());
        for (icon, _) in WORKER_GLYPHS {
            let glyph = nerd.worker(icon);
            assert!(
                glyph.is_some_and(|glyph| glyph != icon),
                "{icon} has no glyph"
            );
        }
    }

    #[test]
    fn automatic_fallback_is_independent_for_each_glyph() {
        let icons = IconSet::resolve(
            Icons::Auto,
            Coverage(vec![(0xf04b, 0xf04b), (0xf130, 0xf130)]),
        );
        assert_eq!(icons.state(State::Running), "\u{f04b}");
        assert_eq!(icons.get(Icon::Microphone), "\u{f130}");
        assert_eq!(icons.state(State::Idle), "○");
        let icons = IconSet::resolve(Icons::Auto, Coverage::default());
        assert_eq!(icons.get(Icon::Agent), "Agent");
        assert_eq!(icons.get(Icon::Collapsed), "▸");
        assert_eq!(icons.get(Icon::Manager), "⚑");
        assert_eq!(icons.get(Icon::Sandbox), "▣");
        assert_eq!(icons.get(Icon::Stopped), "■");
        assert_eq!(icons.get(Icon::Unreachable), "⌁");
        assert_eq!(icons.get(Icon::Declared), "≡");
        assert_eq!(icons.get(Icon::Missing), "∅");
        assert_eq!(icons.get(Icon::Received), "⇄");
        assert_eq!(icons.get(Icon::Given), "⇉");
    }

    #[test]
    fn explicit_modes_do_not_probe_local_fonts() {
        let icons = IconSet::resolve(Icons::Nerd, Coverage::default());
        assert_eq!(icons.get(Icon::Agent), "\u{f06a9}");
        assert_eq!(icons.state(State::Approval), "\u{f0ecd}");
        let icons = IconSet::resolve(Icons::Text, Coverage::default());
        assert_eq!(icons.get(Icon::Agent), "Agent");
        assert_eq!(icons.state(State::Approval), "!");
    }

    fn harness(glyph: &str, fallback: &str, color: &str) -> HarnessInfo {
        serde_json::from_value(serde_json::json!({
            "id": "alpha", "name": "Alpha", "capabilities": [],
            "icon": {"glyph": glyph, "fallback": fallback, "color": color},
        }))
        .unwrap()
    }

    #[test]
    fn a_harness_shows_its_declared_glyph_where_fonts_have_it_and_unknown_ones_the_generic_icon() {
        let alpha = harness("\u{f121}", "Alpha", "#89b4fa");
        let nerd = IconSet::resolve(Icons::Nerd, Coverage::default());
        assert_eq!(
            nerd.harness(Some(&alpha)),
            ("\u{f121}", Rgb(0x89, 0xb4, 0xfa))
        );
        assert_eq!(nerd.harness(None), ("\u{f06a9}", AGENT_COLOR));
        let text = IconSet::resolve(Icons::Text, Coverage::default());
        assert_eq!(text.harness(Some(&alpha)).0, "Alpha");
        assert_eq!(text.harness(None).0, "Agent");
        let covered = IconSet::resolve(Icons::Auto, Coverage(vec![(0xf100, 0xf1ff)]));
        assert_eq!(covered.harness(Some(&alpha)).0, "\u{f121}");
        assert_eq!(covered.harness(None).0, "Agent");
        let bare = IconSet::resolve(Icons::Auto, Coverage::default());
        assert_eq!(bare.harness(Some(&alpha)).0, "Alpha");
        let blank = harness("", "", "red");
        assert_eq!(nerd.harness(Some(&blank)), ("\u{f06a9}", AGENT_COLOR));
        assert_eq!(Rgb::parse("#FAB387"), Some(Rgb(250, 179, 135)));
        for bad in ["fab387", "#fab38", "#gggggg", "#fab3870", "#ÿÿÿ"] {
            assert_eq!(Rgb::parse(bad), None, "{bad}");
        }
    }
}
