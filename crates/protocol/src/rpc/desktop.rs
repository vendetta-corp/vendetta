//! The desktop through the worker: opening an agent where the owner is,
//! bringing a window forward, and what the terminals in a window show.
//! Callers never ask a host or the desktop themselves.

use super::Request;
use serde::{Deserialize, Serialize};

/// Open a live agent where the owner is: an agent in a host's pane in
/// `viewport`, else in the focused desktop window's terminal, else in the
/// most recently used one, whose window comes forward; an agent outside
/// every host by bringing its terminal's window forward. Names the agent by
/// this connection's `id`, or by its `process_key`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FocusAgent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<String>,
}

impl Request for FocusAgent {
    const METHOD: &'static str = "focus_agent";
    type Reply = Focused;
}

/// Where [`FocusAgent`] opened the agent.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Focused {
    /// The viewport that shows it; none for an agent outside every host.
    #[serde(default)]
    pub viewport: Option<String>,
    /// Whether its desktop window was brought forward.
    #[serde(default)]
    pub raised: bool,
}

/// Bring forward the desktop window that holds process `pid`, through the
/// plugin that serves [`FOCUS_WINDOW`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FocusWindow {
    pub pid: u32,
}

impl Request for FocusWindow {
    const METHOD: &'static str = "focus_window";
    type Reply = serde_json::Value;
}

/// The viewports of every host inside the desktop window of process `pid`,
/// and whether a full chooser shows in each.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowViewports {
    pub pid: u32,
}

impl Request for WindowViewports {
    const METHOD: &'static str = "window_viewports";
    type Reply = Viewports;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Viewports {
    #[serde(default)]
    pub viewports: Vec<ShownViewport>,
}

/// A viewport in a window, outermost first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownViewport {
    pub id: String,
    /// In cells.
    #[serde(default)]
    pub width: u16,
    #[serde(default)]
    pub height: u16,
    /// Whether a full chooser shows in it: in a pane it shows, or floating
    /// over it.
    #[serde(default)]
    pub chooser: bool,
}

/// Desktop methods the worker looks for by name in every service
/// (docs/protocol.md, "Methods the worker asks for"); the shortcuts plugin
/// serves them on Hyprland and macOS.
/// `focus_window {pid}`: `{}` once the window holding `pid` is in front.
pub const FOCUS_WINDOW: &str = "focus_window";
/// `focused_window {}`: `{pid}`, the focused window's process, 0 with none.
pub const FOCUSED_WINDOW: &str = "focused_window";
