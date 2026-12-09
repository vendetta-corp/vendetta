//! `[teams]`: how the worker follows up the team updates it sends.

use serde::Deserialize;

/// `[teams]`: how the worker follows up the team updates it sends.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// How long after a team update a manager that has not acted on a member's
    /// finished turn, question, or error is reminded of it, once: `15m`, `1h`,
    /// `30s`; `off` or `0` never.
    pub(crate) remind_after: String,
    /// How long a member's turn that ended with background work still
    /// running waits for its next event, which replaces it, before its
    /// managers hear of it; `off` or `0` tells them at once.
    pub(crate) hold_background: String,
    /// How long a member idle with nothing to do may stay so before its
    /// managers are told, once, and the Overview marks it; `off` or `0` never.
    pub(crate) idle_after: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            remind_after: "15m".into(),
            hold_background: "30m".into(),
            idle_after: "2h".into(),
        }
    }
}

/// `remind_after` in milliseconds, 0 when off: days, hours, and minutes as
/// auto-delete's durations, or whole seconds (`30s`).
pub(crate) fn remind_after_ms(text: &str) -> anyhow::Result<i64> {
    let text = text.trim();
    if text == "off" || text == "0" {
        return Ok(0);
    }
    if let Some(seconds) = text.strip_suffix('s')
        && !seconds.is_empty()
        && seconds.bytes().all(|b| b.is_ascii_digit())
    {
        let seconds: i64 = seconds.parse()?;
        anyhow::ensure!(seconds > 0, "remind_after must be positive, or off");
        return Ok(seconds.saturating_mul(1000));
    }
    let ms = super::auto_delete::duration_ms(text)?;
    anyhow::ensure!(ms > 0, "remind_after must be positive, or off");
    Ok(ms)
}

/// Checks `[teams]` as the worker loads it.
pub(crate) fn validate(settings: &Settings) -> anyhow::Result<()> {
    for (key, value) in [
        ("remind_after", &settings.remind_after),
        ("hold_background", &settings.hold_background),
        ("idle_after", &settings.idle_after),
    ] {
        remind_after_ms(value).map_err(|error| anyhow::anyhow!("[teams] {key}: {error}"))?;
    }
    Ok(())
}
