//! A slash command as clients offer it, and as a running agent reports it.

pub use vendetta_harness::wire::{
    Command, MAX_COMMANDS, MAX_DESCRIPTION_CHARS, MAX_NAME_BYTES, Reported, valid_name,
};
