//! What the moved tests call: the worker's reads of a conversation, answered
//! by this harness's `Served` in this process or over a loopback socket, as
//! each test's mode says (`vendetta_harness::testing`).

use anyhow::Result;
use std::path::Path;

vendetta_harness::support!(crate::Omp, "omp");

/// What its transcript says of conversation `session_id`'s model, context,
/// and usage, and where that transcript is.
pub(super) fn usage(
    session_id: &str,
    hint: Option<&Path>,
) -> Result<(vendetta_harness::usage::Info, Option<std::path::PathBuf>)> {
    let usage = vendetta_harness::testing::usage(harness(), session_id, hint)?;
    Ok((usage.info, usage.path))
}
