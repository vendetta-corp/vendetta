//! The owner's marks on lines of plugin pages, as the apps send them: the
//! kit checks and words them ([`muxscope_kit::page_marks`]); here, a
//! message's content key over its block and the marks a `send` carries.
use anyhow::{Context, Result, bail};
use muxscope_kit::ui::Page;
use serde_json::Value;

use crate::app_wire::PageMark;
pub(crate) use muxscope_kit::page_marks::{MAX_MARKS, Resolved, parse, prompt};

/// Checks each mark against its page, read by `read`, and words the block.
pub(crate) fn resolve(
    marks: &[PageMark],
    mut read: impl FnMut(&str, &str) -> Result<Page>,
) -> Result<Resolved> {
    muxscope_kit::page_marks::resolve(marks, |plugin, page| {
        read(plugin, page).map_err(|error| format!("{error:#}"))
    })
    .map_err(anyhow::Error::msg)
}

/// The content key of an owner message with page marks, over its block.
pub(crate) fn key(block: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("owner\npage marks\n{block}"));
    let hex: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}{hex}", crate::app_wire::MEDIA_KEY)
}

/// The marks a `send` carries, as sent.
pub(crate) fn from_send(value: &Value) -> Result<Vec<PageMark>> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(marks) if marks.len() <= MAX_MARKS => {
            serde_json::from_value(value.clone()).context("Invalid page marks")
        }
        _ => bail!("Send 1 to {MAX_MARKS} page marks"),
    }
}
