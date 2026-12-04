//! The router over Discord's own adapter and its status cards, with the
//! router crate's harness.

use vendetta_chat_router::testing::{prelude::*, *};

mod platform;
mod status_cards;

/// Discord's status cards and dashboard, which these tests read.
fn discord_drawing() -> Arc<dyn vendetta_chat_router::StatusDrawing> {
    Arc::new(crate::presentation::Drawing)
}
