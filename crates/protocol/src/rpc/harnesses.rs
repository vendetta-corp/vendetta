//! The harnesses the worker knows, and their logos.

use super::request;
use crate::{Harnesses, LogoFormat, ProviderId};
use serde::{Deserialize, Serialize};

/// Every harness, in the worker's order.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListHarnesses {
    /// Those of the owner's other computers too, whose agents `list_agents` has.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fleet: bool,
}

request!(ListHarnesses = "harnesses" => HarnessList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HarnessList {
    #[serde(default)]
    pub harnesses: Harnesses,
    /// The enabled harnesses, declared or not, whose program the worker does not find.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unfound: Vec<UnfoundProgram>,
    /// The enabled harnesses whose program the worker finds and whose plugin, installed
    /// here, has not declared them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undeclared: Vec<ProviderId>,
    /// A coordinator's: one of the owner's linked workers has not told its harnesses yet, so
    /// one missing here may be known there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

/// A harness whose program the worker does not find.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UnfoundProgram {
    pub id: ProviderId,
    /// The program its `[harnesses.ID] command` names, else its id.
    pub program: String,
}

/// One variant of a harness's logo, by the hash `harnesses` gave it.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessLogo {
    pub id: ProviderId,
    pub hash: String,
    pub format: LogoFormat,
}

request!(HarnessLogo = "harness_logo" => LogoData);

/// The logo's bytes, base64: SVG text, or a 96×96 PNG.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogoData {
    pub data: String,
}
