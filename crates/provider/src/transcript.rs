//! What reading a transcript yields, and what a provider says about its records.

use serde_json::Value;
use std::{fs::Metadata, os::unix::fs::MetadataExt, path::Path};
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

/// How far back from a transcript's end a reader looks.
pub const MAX_SCAN_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_IMAGE_BASE64_BYTES: usize = MAX_IMAGE_BYTES.div_ceil(3) * 4;
/// The most images one message carries.
pub const MAX_IMAGES: usize = 10;

/// The FNV-1a hash identifying one transcript record.
pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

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
