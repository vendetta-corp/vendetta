//! The owner's dashboard and the projects' colours.

use super::{Request, requests};
use serde::{Deserialize, Serialize};
use serde_json::Value;

requests! {
    /// The owner's dashboard: agents by what they need, recent ends, the
    /// next scheduled runs, and today's personal tasks.
    Overview = "overview" {};
    /// Every kept project colour.
    ProjectColors = "project_colors" {};
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasColor {
    pub project: String,
    pub color: u32,
    /// Whose shared project, for another person's project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
}

impl Request for CanvasColor {
    const METHOD: &'static str = "canvas_color";
    type Reply = Value;
}
