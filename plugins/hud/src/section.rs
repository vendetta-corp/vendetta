//! What a section shows, whichever section it is: built-in sections build
//! one, and a command section prints it as a JSON line. A card draws it.
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

const MAX_ROWS: usize = 50;
const MAX_ICONS: usize = 4;
const MAX_SPANS: usize = 16;
const MAX_TEXT: usize = 300;
/// A row's note keeps its lines and may be long, such as all an agent said,
/// in as many styles as its Markdown had.
const MAX_NOTE: usize = 4096;
const MAX_NOTE_SPANS: usize = 512;
const MAX_ARGUMENTS: usize = 64;
const MAX_ARGUMENT: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Section {
    pub title: String,
    /// A glyph before the title.
    pub icon: String,
    /// One line at the right of the header, shown while minimized too.
    pub summary: Text,
    pub rows: Vec<Row>,
    /// Shown when there are no rows.
    pub empty: String,
    /// Shown under the rows, such as "+3 more".
    pub footer: Text,
    /// Shown instead of the rows.
    pub error: String,
    /// How many leading rows still show while the card is folded, such as
    /// fresh notifications; built-in sections only.
    #[serde(skip_deserializing, skip_serializing_if = "is_zero")]
    pub peek: usize,
    /// How many rows show before the rest scroll; all when 0. Built-in
    /// sections only.
    #[serde(skip_deserializing, skip_serializing_if = "is_zero")]
    pub visible: usize,
    /// How many lines of each row's note show, ending in an ellipsis; all
    /// when 0. Built-in sections only.
    #[serde(skip_deserializing, skip_serializing_if = "is_zero")]
    pub lines: usize,
    /// The card's text size instead of the HUD's. Built-in sections only.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Row {
    /// Glyphs before the text, each in a narrow column of its own.
    pub icons: Vec<Span>,
    pub text: Text,
    /// Drawn whole right after the text, which gives way first, such as the
    /// manager an agent belongs to; built-in sections only.
    #[serde(skip_deserializing, skip_serializing_if = "Text::is_empty")]
    pub tag: Text,
    /// At the right, such as a time or a place.
    pub detail: Text,
    pub tooltip: String,
    /// What a click runs: an argv, never a shell line.
    pub command: Vec<String>,
    /// The process key of the agent a click opens; built-in sections only,
    /// so a program never sets it.
    #[serde(skip_deserializing)]
    pub agent: Option<String>,
    /// Shown whole under the row's line, wrapped, in its own lines.
    #[serde(skip_serializing_if = "Text::is_empty")]
    pub note: Text,
    /// A bar under the row that shrinks until it ends; built-in sections only.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub timer: Option<Timer>,
}

/// From full at `start_ms` to empty at `end_ms`, in Unix milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Timer {
    pub start_ms: i64,
    pub end_ms: i64,
}

impl Timer {
    /// How much is left at `now_ms`, from 1 to 0.
    // Drawn here on Hyprland; the macOS app draws its own.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn remaining(self, now_ms: i64) -> f64 {
        if self.end_ms <= self.start_ms {
            return 0.0;
        }
        ((self.end_ms - now_ms) as f64 / (self.end_ms - self.start_ms) as f64).clamp(0.0, 1.0)
    }
}

/// Text in one color, or spans of several.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Text {
    Plain(String),
    Spans(Vec<Span>),
}

impl Default for Text {
    fn default() -> Self {
        Self::Plain(String::new())
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self::Plain(text.into())
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::Plain(text)
    }
}

// Drawn here on Hyprland; the macOS app draws its own.
#[cfg_attr(target_os = "macos", allow(dead_code))]
impl Text {
    pub fn spans(&self) -> Vec<Span> {
        match self {
            Self::Plain(text) => vec![Span::plain(text.clone())],
            Self::Spans(spans) => spans.clone(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.spans().iter().all(|span| span.text.is_empty())
    }

    fn clean(self) -> Self {
        match self {
            Self::Plain(text) => Self::Plain(line(&text, MAX_TEXT)),
            Self::Spans(spans) => {
                Self::Spans(spans.into_iter().take(MAX_SPANS).map(Span::clean).collect())
            }
        }
    }

    /// Bounded and printable, keeping its lines; the bound is the whole note's.
    fn clean_lines(self) -> Self {
        let mut left = MAX_NOTE;
        let mut lines = |text: &str| -> String {
            let kept: String = text
                .chars()
                .filter(|ch| *ch == '\n' || !ch.is_control())
                .take(left)
                .collect();
            left -= kept.chars().count();
            kept
        };
        match self {
            Self::Plain(text) => Self::Plain(lines(&text)),
            Self::Spans(spans) => Self::Spans(
                spans
                    .into_iter()
                    .take(MAX_NOTE_SPANS)
                    .map(|span| Span {
                        text: lines(&span.text),
                        ..span
                    })
                    .filter(|span| !span.text.is_empty())
                    .collect(),
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub text: String,
    #[serde(default)]
    pub color: Option<Color>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// In a monospaced font.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub code: bool,
}

impl Span {
    /// In the text's own color.
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: None,
            bold: false,
            italic: false,
            code: false,
        }
    }

    pub fn new(text: impl Into<String>, color: Color) -> Self {
        Self {
            color: Some(color),
            ..Self::plain(text)
        }
    }

    pub fn bold(self) -> Self {
        Self { bold: true, ..self }
    }

    #[cfg(test)]
    pub fn italic(self) -> Self {
        Self {
            italic: true,
            ..self
        }
    }

    pub fn code(self) -> Self {
        Self { code: true, ..self }
    }

    fn clean(self) -> Self {
        Self {
            text: line(&self.text, MAX_TEXT),
            ..self
        }
    }
}

/// `#rrggbb`, or a role that follows the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Rgb(u8, u8, u8),
    Primary,
    Text,
    Muted,
    Error,
}

impl Color {
    pub const fn hex(value: u32) -> Self {
        Self::Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "primary" => Some(Self::Primary),
            "text" => Some(Self::Text),
            "muted" => Some(Self::Muted),
            "error" => Some(Self::Error),
            _ => {
                let hex = value.strip_prefix('#')?;
                (hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .then(|| u32::from_str_radix(hex, 16).ok().map(Self::hex))
                    .flatten()
            }
        }
    }
}

/// As a section names it: `#rrggbb`, or the role.
impl Serialize for Color {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Rgb(red, green, blue) => {
                serializer.serialize_str(&format!("#{red:02x}{green:02x}{blue:02x}"))
            }
            Self::Primary => serializer.serialize_str("primary"),
            Self::Text => serializer.serialize_str("text"),
            Self::Muted => serializer.serialize_str("muted"),
            Self::Error => serializer.serialize_str("error"),
        }
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).ok_or_else(|| {
            D::Error::custom(format!(
                "{value:?} is not #rrggbb, primary, text, muted, or error"
            ))
        })
    }
}

/// One printable line, bounded.
fn line(value: &str, max: usize) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_control())
        .take(max)
        .collect()
}

impl Section {
    /// Bounded and printable, as a card can show it.
    pub fn clean(self) -> Self {
        Self {
            title: line(&self.title, 80),
            icon: line(&self.icon, 8),
            summary: self.summary.clean(),
            rows: self
                .rows
                .into_iter()
                .take(MAX_ROWS)
                .map(Row::clean)
                .collect(),
            empty: line(&self.empty, MAX_TEXT),
            footer: self.footer.clean(),
            error: line(&self.error, 1000),
            peek: self.peek.min(MAX_ROWS),
            visible: self.visible.min(MAX_ROWS),
            lines: self.lines,
            font_size: self.font_size,
        }
    }
}

impl Row {
    fn clean(self) -> Self {
        let command = if self.command.len() <= MAX_ARGUMENTS
            && self
                .command
                .first()
                .is_some_and(|program| !program.is_empty())
            && self
                .command
                .iter()
                .all(|argument| argument.len() <= MAX_ARGUMENT && !argument.contains('\0'))
        {
            self.command
        } else {
            Vec::new()
        };
        Self {
            icons: self
                .icons
                .into_iter()
                .take(MAX_ICONS)
                .map(Span::clean)
                .collect(),
            text: self.text.clean(),
            tag: self.tag.clean(),
            detail: self.detail.clean(),
            tooltip: self
                .tooltip
                .chars()
                .filter(|ch| *ch == '\n' || !ch.is_control())
                .take(1000)
                .collect(),
            command,
            agent: self.agent,
            note: self.note.clean_lines(),
            timer: self.timer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_sections_parse_and_are_bounded() {
        let section: Section = serde_json::from_str(
            r##"{"title": "CI\u0007", "summary": [{"text": "1 failing", "color": "error"}],
                "rows": [{"icons": [{"text": "", "color": "#f38ba8"}], "text": "main",
                          "detail": "3m", "command": ["xdg-open", "https://example.com"]},
                         {"text": "no click", "command": [""]}]}"##,
        )
        .unwrap();
        let section = section.clean();
        assert_eq!(section.title, "CI");
        assert_eq!(
            section.summary,
            Text::Spans(vec![Span::new("1 failing", Color::Error)])
        );
        assert_eq!(section.rows[0].icons[0].color, Some(Color::hex(0xf38ba8)));
        assert_eq!(section.rows[0].command, ["xdg-open", "https://example.com"]);
        assert!(section.rows[1].command.is_empty());
        assert_eq!(section.rows[0].agent, None);
        for bad in [
            r#"{"rows": [{"text": "x", "color": "red"}]}"#,
            r#"{"summary": [{"text": "x", "color": "red"}]}"#,
            r#"{"title": "x", "unknown": 1}"#,
            r#"{"rows": [{"agent": "%1"}]}"#,
        ] {
            assert!(serde_json::from_str::<Section>(bad).is_err(), "{bad}");
        }
        // The documented example is a section.
        let documented = include_str!("../../../docs/hud-sections.md");
        let example = documented
            .split("```json\n")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .unwrap();
        let example: Section = serde_json::from_str(example).unwrap();
        assert_eq!(example.rows[0].command[0], "xdg-open");
        let long = Section {
            rows: vec![Row::default(); 80],
            ..Section::default()
        };
        assert_eq!(long.clean().rows.len(), MAX_ROWS);
        // A note's bounds are the whole note's, however many styles it has.
        let styled = Section {
            rows: vec![Row {
                note: Text::Spans(
                    (0..1000)
                        .map(|index| Span::plain(format!("{index:>9}\n")).bold())
                        .collect(),
                ),
                ..Row::default()
            }],
            ..Section::default()
        }
        .clean();
        let note = styled.rows[0].note.spans();
        assert_eq!(note.len(), 410);
        assert_eq!(
            note.iter()
                .map(|span| span.text.chars().count())
                .sum::<usize>(),
            MAX_NOTE
        );
    }
}
