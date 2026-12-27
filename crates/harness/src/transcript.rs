//! What reading a transcript yields, and what a provider says about its records.

pub use crate::wire::Message;
use serde_json::Value;
use std::{fs::Metadata, os::unix::fs::MetadataExt, path::Path};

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

/// One piece of user-visible progress from a transcript record, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressItem<'a> {
    /// Readable thinking or reasoning summary.
    Thinking(&'a str),
    /// Interim assistant text between tool calls.
    Commentary(&'a str),
}

/// Position and size limits for parsing one record into a message.
pub struct ParseContext<'a> {
    pub line_start: u64,
    pub line_hash: u64,
    pub blob_root: Option<&'a Path>,
    pub text_end: usize,
}

/// A message ID for a record that carries none of its own.
pub fn fallback_id(provider: &str, line_start: u64, line_hash: u64) -> String {
    format!("{provider}-line-{line_start:016x}-{line_hash:016x}")
}

/// How far back from a transcript's end a reader looks.
pub const MAX_SCAN_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_IMAGE_BASE64_BYTES: usize = MAX_IMAGE_BYTES.div_ceil(3) * 4;
/// The most images one message carries.
pub const MAX_IMAGES: usize = 10;

/// A provider's parse error for a record not fully written yet (an image blob it names,
/// say): the read fails and the same cursor retries, where any other parse error has its
/// record said in its place and passed.
#[derive(Debug)]
pub struct NotYet;

impl std::fmt::Display for NotYet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The record is not fully written yet; cursor was not advanced")
    }
}

/// A reply's images it could not attach, said at the end of its text: the ones past
/// [`MAX_IMAGES`] and the ones that could not be read. A reply is never refused for its
/// images, so its text and every later reply still reach the owner.
pub fn note_images_left_out(text: &mut String, past_limit: usize, unreadable: usize) {
    let count = |n: usize| {
        if n == 1 {
            "1 image".to_owned()
        } else {
            format!("{n} images")
        }
    };
    let said = match (past_limit, unreadable) {
        (0, 0) => return,
        (past, 0) => format!(
            "{} not attached: a reply attaches at most ten.",
            count(past)
        ),
        (0, bad) => format!("{} not attached: could not be read.", count(bad)),
        (past, bad) => format!(
            "{} not attached: {past} past the ten a reply attaches, {bad} could not be read.",
            count(past + bad)
        ),
    };
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(&format!("_{said}_"));
}

/// The FNV-1a hash identifying one transcript record.
pub use vendetta_protocol::hash_bytes;

/// The same unchanged regular file, by identity, owner, mode, links, size, and times.
pub fn same_blob_metadata(before: &Metadata, after: &Metadata) -> bool {
    after.is_file()
        && before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.uid() == after.uid()
        && before.mode() == after.mode()
        && before.nlink() == after.nlink()
        && before.len() == after.len()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
}
