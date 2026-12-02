//! The owner's dashboard and the projects' colours.

use super::{request, requests};
use serde::{Deserialize, Serialize};

requests! {
    /// The owner's dashboard: agents by what they need, recent ends, the
    /// next scheduled runs, and today's personal tasks.
    Overview = "overview" {};
    /// Every kept project colour.
    ProjectColors = "project_colors" {};
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasColor {
    pub project: String,
    pub color: u32,
    /// Whose shared project, for another person's project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
}

request!(CanvasColor = "canvas_color" => super::plugins::Done);
