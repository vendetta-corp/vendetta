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

/// A full chooser shows on the caller's terminal (its standard input), for
/// `client`, the viewport a popup started from; until this connection ends.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooserShown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
}

impl Request for ChooserShown {
    const METHOD: &'static str = "chooser_shown";
    type Reply = serde_json::Value;
}

/// The Master key in `viewport`: the chooser in its active pane, if one
/// shows there, is told to select the Master (`focus_master`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooserFocusMaster {
    pub viewport: String,
}

impl Request for ChooserFocusMaster {
    const METHOD: &'static str = "chooser_focus_master";
    type Reply = Forwarded;
}

/// Whether a chooser took the Master key.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Forwarded {
    #[serde(default)]
    pub forwarded: bool,
}

/// Desktop methods the worker looks for by name in every service
/// (docs/protocol.md, "Methods the worker asks for"); the shortcuts plugin
/// serves them on Hyprland and macOS.
/// `focus_window {pid}`: `{}` once the window holding `pid` is in front.
pub const FOCUS_WINDOW: &str = "focus_window";
/// `focused_window {}`: `{pid}`, the focused window's process, 0 with none.
pub const FOCUSED_WINDOW: &str = "focused_window";

/// Where the Master agent's own pane is: never merely its project's selected
/// terminal. `project` names the Master's project as the caller's config
/// does; else the worker's. Refused while the Master is not running.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterLocation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

impl Request for MasterLocation {
    const METHOD: &'static str = "master_location";
    type Reply = Location;
}

/// Where the live agent in exactly `pane` is; a pane without one is refused.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentLocation {
    pub pane: String,
}

impl Request for AgentLocation {
    const METHOD: &'static str = "agent_location";
    type Reply = Location;
}

/// The most recently focused live agent other than the one `viewport` shows,
/// else the first other in the HUD's order; none when no other runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviousAgent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<String>,
}

impl Request for PreviousAgent {
    const METHOD: &'static str = "previous_agent";
    type Reply = Location;
}

/// A project's session for its header in the chooser: the existing one, or a
/// new ordinary shell session in the directory `entry` recorded. It never
/// resumes a conversation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenProject {
    pub entry: crate::history::Entry,
}

impl Request for OpenProject {
    const METHOD: &'static str = "open_project";
    type Reply = Location;
}

/// A pane or session a navigation shows, for the caller to show it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Location {
    #[serde(default)]
    pub location: Option<crate::pane::TerminalRef>,
}
