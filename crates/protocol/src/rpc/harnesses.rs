//! The harnesses the worker knows, and their logos.

use super::request;
use crate::{Harnesses, LogoFormat, ProviderId};
use serde::{Deserialize, Serialize};

/// Every harness, in the worker's order.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListHarnesses {}

request!(ListHarnesses = "harnesses" => HarnessList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HarnessList {
    #[serde(default)]
    pub harnesses: Harnesses,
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
