//! `[auto_delete]`: when stopped and ephemeral conversations go, checked into a policy.

use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde::Deserialize;

pub(crate) const MINUTE_MS: i64 = 60 * 1000;
pub(crate) const HOUR_MS: i64 = 60 * MINUTE_MS;
pub(crate) const DAY_MS: i64 = 24 * HOUR_MS;
/// The shortest `after`.
const MIN_AFTER_MS: i64 = MINUTE_MS;
/// The longest `after`: the history keeps a stopped conversation seven days
/// from its last activity, and a pass can delete only what it still lists.
const MAX_AFTER_MS: i64 = 6 * DAY_MS;

/// `[auto_delete]`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// Delete stopped conversations once `after` has passed.
    pub(crate) enabled: bool,
    /// How long a conversation stays after it stopped, as `72h`, `3d`, or `1d12h`.
    pub(crate) after: String,
    /// Regexes over project names; empty means every project.
    pub(crate) projects: Vec<String>,
    /// Regexes over project names; a match is never auto-deleted.
    pub(crate) skip_projects: Vec<String>,
    /// How long an ephemeral conversation stays idle before it goes, enabled
    /// or not.
    pub(crate) ephemeral_after: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            after: "72h".into(),
            projects: Vec::new(),
            skip_projects: Vec::new(),
            ephemeral_after: "30m".into(),
        }
    }
}

/// The checked settings.
#[derive(Debug)]
pub(crate) struct Policy {
    pub(crate) after: String,
    pub(crate) after_ms: i64,
    pub(crate) ephemeral_after: String,
    pub(crate) ephemeral_ms: i64,
    pub(crate) projects: Vec<Regex>,
    pub(crate) skip: Vec<Regex>,
}

impl Settings {
    pub(crate) fn policy(&self) -> Result<Policy> {
        let after_ms = duration_ms(&self.after).context("auto_delete.after")?;
        ensure!(
            (MIN_AFTER_MS..=MAX_AFTER_MS).contains(&after_ms),
            "auto_delete.after must be from 1m to 6d: the history keeps a stopped conversation seven days"
        );
        let ephemeral_ms =
            duration_ms(&self.ephemeral_after).context("auto_delete.ephemeral_after")?;
        ensure!(
            (MIN_AFTER_MS..=MAX_AFTER_MS).contains(&ephemeral_ms),
            "auto_delete.ephemeral_after must be from 1m to 6d: the history keeps a stopped conversation seven days"
        );
        let compile = |name: &str, patterns: &[String]| {
            patterns
                .iter()
                .enumerate()
                .map(|(index, pattern)| {
                    ensure!(
                        !pattern.is_empty(),
                        "auto_delete.{name}[{index}] is empty; it would match every project"
                    );
                    Regex::new(pattern).with_context(|| {
                        format!("auto_delete.{name}[{index}] {pattern:?} is not a valid regex")
                    })
                })
                .collect::<Result<Vec<_>>>()
        };
        Ok(Policy {
            after: self.after.trim().to_owned(),
            after_ms,
            ephemeral_after: self.ephemeral_after.trim().to_owned(),
            ephemeral_ms,
            projects: compile("projects", &self.projects)?,
            skip: compile("skip_projects", &self.skip_projects)?,
        })
    }
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    settings.policy().map(drop)
}

/// A duration of days, hours, and minutes, largest first, each at most
/// once: `72h`, `3d`, `90m`, `1d12h`.
pub(crate) fn duration_ms(text: &str) -> Result<i64> {
    let invalid = || format!("Invalid duration {text:?}; use a form like 72h, 3d, 90m, or 1d12h");
    let mut total = 0i64;
    let mut number = String::new();
    let mut last = 0;
    for character in text.trim().chars() {
        if character.is_ascii_digit() {
            number.push(character);
            continue;
        }
        let (rank, unit) = match character {
            'd' => (3, DAY_MS),
            'h' => (2, HOUR_MS),
            'm' => (1, MINUTE_MS),
            _ => bail!(invalid()),
        };
        ensure!(
            !number.is_empty() && number.len() <= 6 && (last == 0 || rank < last),
            invalid()
        );
        last = rank;
        total += number
            .parse::<i64>()
            .map_err(|_| anyhow::anyhow!(invalid()))?
            * unit;
        number.clear();
    }
    ensure!(number.is_empty() && last != 0, invalid());
    Ok(total)
}
