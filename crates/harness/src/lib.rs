//! The contract between Vendetta's worker and each harness, the agent
//! program it observes and launches: the calls the worker makes
//! ([`Harness`]), their data ([`wire`]), and the private socket a harness
//! plugin serves them on ([`rpc`]); and the SDK a harness plugin is written
//! with: [`Plugin`], answered over that socket by [`served`] and [`run`].

pub mod commands;
pub mod config_edit;
pub mod conformance;
mod declaration;
pub mod detect;
pub mod edits;
mod harness;
pub mod hooks;
pub mod install;
pub mod listing;
pub mod live;
pub mod native;
mod plugin;
pub mod probe;
pub mod real_home;
pub mod rpc;
mod run;
pub mod served;
pub mod serving;
mod session;
pub mod status;
pub mod testing;
mod tools;
pub mod tools_import;
mod transcript;
mod transcript_status;
pub mod usage;
pub mod wire;

pub use commands::{Command, Reported};
pub use declaration::{check, valid_model};
pub use harness::{CONTRACT, Harness};
pub use hooks::{HookSettings, HookStatus};
pub use install::{Extension, ExtensionFile, install_extension_file};
pub use plugin::*;
pub use run::{declare, run};
pub use session::{
    ResumeTarget, SessionLayout, complete_line, header_identity, renamed, resume_from_file,
    safe_session_id, session_metadata, session_metadata_file,
};
pub use tools::{tool_call, tool_line};
pub use transcript::{
    MAX_IMAGE_BASE64_BYTES, MAX_IMAGE_BYTES, MAX_IMAGES, MAX_SCAN_BYTES, Message, NotYet,
    ParseContext, ProgressBlocks, ProgressItem, TurnEvent, fallback_id, hash_bytes,
    note_images_left_out, same_blob_metadata,
};
pub use transcript_status::{Observed, StatusRecords};
pub use usage::{Info, UsageRecords};
