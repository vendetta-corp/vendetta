//! What the moved tests call: the worker's reads of a conversation, answered
//! by this harness's `Served` in this process or over a loopback socket, as
//! each test's mode says.

use crate::Omp;
use anyhow::Result;
use std::path::Path;
pub(super) use vendetta_harness::testing::CursorFields;
use vendetta_harness::{
    Harness,
    testing::{self, ProgressResult, ReadResult},
};
use vendetta_protocol::{FinalReference, ProgressContent};

pub(super) fn harness() -> &'static dyn Harness {
    testing::harness(&Omp)
}

/// The only harness these tests reach.
fn omp(provider: &str) {
    assert_eq!(provider, "omp", "these tests read omp transcripts");
}

pub(super) fn read(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    cursor: Option<&str>,
) -> Result<ReadResult> {
    omp(provider);
    testing::read(harness(), session_id, conversation, hint, cursor)
}

pub(super) fn read_progress(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    cursor: Option<&str>,
    from_turn_start: bool,
    content: ProgressContent,
) -> Result<ProgressResult> {
    omp(provider);
    testing::read_progress(
        harness(),
        session_id,
        conversation,
        hint,
        cursor,
        from_turn_start,
        content,
    )
}

pub(super) fn prepare_input(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
) -> Result<String> {
    omp(provider);
    testing::prepare_input(harness(), session_id, conversation, hint)
}

/// What its transcript says of conversation `session_id`'s model, context,
/// and usage, and where that transcript is.
pub(super) fn usage(
    session_id: &str,
    hint: Option<&Path>,
) -> Result<(vendetta_harness::usage::Info, Option<std::path::PathBuf>)> {
    let usage = testing::usage(harness(), session_id, hint)?;
    Ok((usage.info, usage.path))
}

pub(super) fn read_final(reference: &FinalReference) -> Result<String> {
    omp(&reference.provider);
    testing::read_final(harness(), reference)
}
