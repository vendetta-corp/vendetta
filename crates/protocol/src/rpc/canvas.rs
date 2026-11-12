//! The owner's dashboard and the canvas.

use super::{Request, requests};
use serde::{Deserialize, Serialize};
use serde_json::Value;

requests! {
    /// The owner's dashboard: agents by what they need, recent ends, the
    /// next scheduled runs, and today's personal tasks.
    Overview = "overview" {};
}

/// A window's height in rows, as a client draws it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Size {
    pub key: String,
    pub h: i32,
}

/// Where the owner put a window.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Move {
    pub key: String,
    pub x: i32,
    pub y: i32,
}

/// The board the desktop clients draw.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Canvas {
    #[serde(default)]
    pub sizes: Vec<Size>,
    #[serde(default)]
    pub exited: bool,
}

impl Request for Canvas {
    const METHOD: &'static str = "canvas";
    type Reply = Value;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasMove {
    pub moves: Vec<Move>,
    #[serde(default)]
    pub sizes: Vec<Size>,
    #[serde(default)]
    pub exited: bool,
}

impl Request for CanvasMove {
    const METHOD: &'static str = "canvas_move";
    type Reply = Value;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasTidy {
    #[serde(default)]
    pub exited: bool,
}

impl Request for CanvasTidy {
    const METHOD: &'static str = "canvas_tidy";
    type Reply = Value;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasColor {
    pub project: String,
    pub color: u32,
    /// Whose shared project, for a frame another person's project draws.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
}

impl Request for CanvasColor {
    const METHOD: &'static str = "canvas_color";
    type Reply = Value;
}
