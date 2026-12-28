//! What a declaration must be for the worker to keep it.

use anyhow::{Result, ensure};
use vendetta_protocol::Declaration;

/// A declaration the worker keeps: one short name, a terminal icon, and
/// single-word efforts.
pub fn check(declaration: &Declaration) -> Result<()> {
    let line = |text: &str, max: usize| {
        !text.trim().is_empty()
            && text.chars().count() <= max
            && !text.chars().any(char::is_control)
    };
    ensure!(
        line(&declaration.name, 64),
        "its name is not one short line"
    );
    let icon = &declaration.icon;
    ensure!(
        line(&icon.glyph, 4) && line(&icon.fallback, 32),
        "its glyph or fallback is not a short line"
    );
    ensure!(
        icon.color.len() == 7
            && icon.color.starts_with('#')
            && icon.color[1..].bytes().all(|byte| byte.is_ascii_hexdigit()),
        "its color is not #rrggbb"
    );
    ensure!(
        declaration.efforts.iter().all(|effort| valid_model(effort)),
        "its efforts are not single words"
    );
    if let Some(reset) = &declaration.refusals.reset {
        ensure!(line(reset, 512), "its reset refusal is not one line");
    }
    if let Some(model) = &declaration.refusals.model {
        ensure!(line(model, 512), "its model refusal is not one line");
    }
    Ok(())
}

/// A model name a launch may pass: one word of at most 256 bytes, not a flag.
pub fn valid_model(model: &str) -> bool {
    !model.trim().is_empty()
        && model.len() <= 256
        && !model.starts_with('-')
        && !model.chars().any(|c| c.is_control() || c.is_whitespace())
}
