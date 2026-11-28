//! The machines' half of an update: once this worker runs a release healthy,
//! its machines move onto the new image through the core's one entry point
//! for that (`vendetta machine update-all`: recreating machines, sending a box
//! only the layers it lacks, removing old images), never through code here.

use super::layout::Layout;
use anyhow::Result;

/// STUB until `vendetta machine update-all` lands: it will run
/// `LAYOUT/bin/vendetta machine update-all`. A failure there leaves the
/// worker's update in place and is reported, never rolled back.
pub(super) fn update_machines(_layout: &Layout) -> Result<()> {
    Ok(())
}
