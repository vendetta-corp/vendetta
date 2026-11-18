//! What reading a transcript yields, and what a provider says about its records.

use serde_json::Value;
use std::path::Path;
use vendetta_protocol::{FinalReference, MessageImage, Provider};

/// One completed reply read from a transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub text: String,
    pub images: Vec<MessageImage>,
    pub image_refs: Vec<String>,
    pub final_reference: Option<FinalReference>,
    pub schedule_run: Option<String>,
}

/// Position of one transcript record within the conversation's turns.
pub enum TurnEvent {
    None,
    Opened(String),
    Closed,
}

/// Where a record carries user-visible progress and how its blocks are typed.
pub struct ProgressBlocks<'a> {
    pub blocks: &'a [Value],
    pub text_type: &'static str,
    pub thinking_type: &'static str,
    pub thinking_field: &'static str,
    pub commentary: bool,
}

/// Position and size limits for parsing one record into a message.
pub struct ParseContext<'a> {
    pub line_start: u64,
    pub line_hash: u64,
    pub blob_root: Option<&'a Path>,
    pub text_end: usize,
}

/// A message ID for a record that carries none of its own.
pub fn fallback_id(provider: Provider, line_start: u64, line_hash: u64) -> String {
    format!("{provider}-line-{line_start:016x}-{line_hash:016x}")
}
