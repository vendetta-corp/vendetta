//! The harnesses the worker knows, and their logos.

use super::Request;
use crate::{Harnesses, LogoFormat, ProviderId};
use serde::{Deserialize, Serialize};

/// Every harness, in the worker's order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListHarnesses {}

impl Request for ListHarnesses {
    const METHOD: &'static str = "harnesses";
    type Reply = HarnessList;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HarnessList {
    #[serde(default)]
    pub harnesses: Harnesses,
}

/// One variant of a harness's logo, by the hash `harnesses` gave it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessLogo {
    pub id: ProviderId,
    pub hash: String,
    pub format: LogoFormat,
}

impl Request for HarnessLogo {
    const METHOD: &'static str = "harness_logo";
    type Reply = LogoData;
}

/// The logo's bytes, base64: SVG text, or a 96×96 PNG.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LogoData {
    pub data: String,
}
