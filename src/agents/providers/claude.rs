//! What of Claude stays in core: recovering a history entry's transcript, and
//! the limits a live session's Mod reports over the bridge (`src/claude/`).
//! The rest is `vendetta-provider-claude`.

use super::info::Limit;
use anyhow::{Context, Result, ensure};
use std::path::Path;
use vendetta_protocol::Provider;
pub(crate) use vendetta_provider::usage::window_name;
#[cfg(test)]
pub(crate) use vendetta_provider_claude::parse_final;
pub(crate) use vendetta_provider_claude::{
    cached_account, config_root, launches, merge_limits, trust_workspace,
};

/// Recover the working directory and transcript path from the exact root record.
pub(crate) fn recover_metadata(entry: &mut crate::chooser::history::Entry) -> Result<()> {
    let hint = (!entry.session_file.is_empty()).then(|| Path::new(&entry.session_file));
    let path =
        crate::agents::providers::resolve_session_file(Provider::Claude, &entry.session_id, hint)?
            .context("The exact saved Claude conversation is unavailable")?;
    let (_, cwd) = super::session_metadata(&path, Provider::Claude, &entry.session_id)
        .context("Claude transcript changed before metadata recovery")?;
    ensure!(
        entry.cwd.is_empty() || entry.cwd == cwd,
        "Saved Claude working directory does not match its transcript"
    );
    entry.cwd = cwd;
    entry.session_file = path.to_string_lossy().into_owned();
    Ok(())
}

/// The limits a live session's Mod read as Claude's responses reported them,
/// each as of when it last changed, as the cached ones read: a window already
/// reset is left out.
pub(crate) fn live_limits(usage: &crate::claude::bridge::Usage) -> Vec<Limit> {
    let now = chrono::Utc::now().timestamp_millis();
    usage
        .limits
        .iter()
        .filter_map(|limit| {
            let resets = limit
                .resets_at
                .as_deref()
                .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
                .map(|stamp| stamp.timestamp_millis());
            if resets.is_some_and(|resets| resets <= now) {
                return None;
            }
            let minutes = match limit.kind.as_str() {
                "five_hour" => Some(300),
                "seven_day" => Some(10080),
                _ => None,
            };
            Some(Limit {
                name: minutes.map_or_else(|| limit.kind.replace('_', " "), window_name),
                scope: None,
                used_percent: limit.used_percent,
                window_minutes: minutes,
                resets_at_ms: resets,
                as_of_ms: limit.at_ms,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_limits_read_as_the_cached_ones_and_leave_out_reset_windows() {
        let later = (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
        let usage: crate::claude::bridge::Usage = serde_json::from_value(serde_json::json!({
            "limits":[
                {"kind":"five_hour","used_percent":12.5,"resets_at":later,"at_ms":1793556969290_i64},
                {"kind":"seven_day","used_percent":60.0,"resets_at":"2020-01-01T00:00:00Z","at_ms":null},
                {"kind":"spend_limit","used_percent":101.0,"resets_at":null,"at_ms":null},
            ],
            "cost_usd":null,
        }))
        .unwrap();
        let limits = live_limits(&usage);
        let shown: Vec<_> = limits
            .iter()
            .map(|limit| {
                (
                    limit.name.as_str(),
                    limit.used_percent,
                    limit.window_minutes,
                    limit.as_of_ms,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("5-hour", 12.5, Some(300), Some(1793556969290)),
                ("spend limit", 101.0, None, None),
            ]
        );
        assert!(limits[0].resets_at_ms.is_some() && limits[1].resets_at_ms.is_none());
    }
}
