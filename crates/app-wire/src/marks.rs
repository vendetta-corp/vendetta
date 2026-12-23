//! Media and page mark wire types.

use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// Whatever a terminal or a model may take for the end of a line.
pub const LINE_BREAKS: [char; 7] = [
    '\n', '\r', '\u{0b}', '\u{0c}', '\u{85}', '\u{2028}', '\u{2029}',
];

/// `text` as a JSON string, with every one of [`LINE_BREAKS`] escaped.
pub fn quoted_json(text: &str) -> String {
    let mut json = serde_json::Value::from(text).to_string();
    for end in LINE_BREAKS {
        if json.contains(end) {
            json = json.replace(end, &format!("\\u{:04x}", u32::from(end)));
        }
    }
    json
}

/// `text` on one line: `?` for each of [`LINE_BREAKS`] and control characters.
pub fn single_line(text: &str) -> String {
    text.chars()
        .map(|ch| match ch.is_control() || LINE_BREAKS.contains(&ch) {
            true => '?',
            false => ch,
        })
        .collect()
}

/// What a cue mark suggests doing to its cue.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CueEdit {
    /// Its text becomes `suggest`.
    Change,
    /// It goes.
    Remove,
    /// A new cue with `suggest` follows cue `cue`, from `at_ms`.
    Add,
}

/// The owner's note on a place in a photo, video, or audio file: a region of a
/// photo, a frame (`at_ms`) or segment (`start_ms`..`end_ms`) of a video,
/// optionally with a region on it, or a time or segment of an audio file, with
/// no region; or a cue of a video's track (`track`, `cue`), with a suggested
/// change to it (`cue_edit`, `suggest`) or a note alone. Coordinates are 0..1 of the image as displayed, from
/// its top left.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Mark {
    /// Its shown order, 1 to N across the message.
    pub number: u32,
    /// The blob it marks: on a stored message, the server's `m-` copy.
    pub blob: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<MarkRect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<MarkStroke>,
    /// The subtitle track of `blob` a cue mark is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    /// Its cue's number in the track, from 1; for an added cue, the cue it
    /// follows (0 before the first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue_edit: Option<CueEdit>,
    /// The owner's wording for a changed or added cue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggest: Option<String>,
}

/// The owner's note on a plugin page's node (docs/app-protocol.md, "Page
/// marks"): a line or range of its `lines`, from 0, or the node itself.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PageMark {
    pub number: u32,
    pub plugin: String,
    pub page: String,
    pub node: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    pub note: String,
}

/// What the block of the marks on sent media begins with, after a message's text.
pub const MARKS_START: &str = "Vendetta marks: ";
/// What the block of the marks on plugin pages begins with, after a message's text.
pub const PAGE_MARKS_START: &str = "Vendetta page marks: ";
/// The line before the references of a message's `@` mentions, after its text.
pub const REFERENCES_START: &str = "Vendetta references:";
/// How each block begins that an app writes under a person's own words: every
/// one there is, so an agent gets a person's as their app wrote it
/// (`vendetta_protocol::prompt_lines`).
pub const MESSAGE_BLOCKS: [&str; 3] = [MARKS_START, PAGE_MARKS_START, REFERENCES_START];

/// A page mark as a message shows it: what it is on, in the plugin's words.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PageMarkShown {
    pub number: u32,
    pub plugin: String,
    pub page: String,
    pub item: String,
    /// The lines' labels, such as `new 42 to new 44`; absent for the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#where: Option<String>,
    pub note: String,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MarkRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A freehand highlight: `width` is a fraction of the image's width.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MarkStroke {
    pub width: f64,
    pub points: Vec<[f64; 2]>,
}
