//! What a provider's own records say about a conversation's model, context,
//! and usage. Only numbers and model names are kept; message text never is.

use serde::Serialize;
use serde_json::Value;
use std::{fs::File, io::Read, path::Path};

/// A provider's reading of its own transcript records, one per transcript
/// scanned, fed every record since the last read of the same file.
pub trait UsageRecords: Send + 'static {
    /// Only records containing one of these are parsed; the rest are skipped.
    /// Providers write compact JSON, so a key and its value are adjacent.
    fn markers(&self) -> &'static [&'static str];
    /// Take in one record of the exact conversation, oldest first.
    fn observe(&mut self, record: &Value, session_id: &str);
    /// What the records say, with what the provider keeps beside its
    /// transcript. `complete` when every record since the start was taken in.
    fn info(&self, complete: bool, transcript: &Path) -> Info;
}

/// One conversation's model, context, usage, and plan limits. Each part is
/// absent when the provider does not record it.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Info {
    pub provider: String,
    /// Vendetta reads this provider's records.
    pub supported: bool,
    /// When the newest record read was written.
    pub as_of_ms: Option<i64>,
    pub model: Option<Model>,
    pub context: Option<ContextUse>,
    pub session: Option<Session>,
    pub limits: Vec<Limit>,
    pub plan: Option<String>,
    pub credits: Option<Credits>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// Who serves the model, when the harness serves several.
    pub provider: Option<String>,
    /// That vendor as people write it, which apps show for the model.
    pub provider_name: Option<String>,
    pub effort: Option<String>,
    pub detail: Option<String>,
}

impl Model {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: model_name(id),
            provider: None,
            provider_name: None,
            effort: None,
            detail: None,
        }
    }
}

impl Model {
    /// The model is served by `vendor`, as the harness's records name it.
    pub fn served_by(&mut self, vendor: Option<String>) {
        self.provider_name = vendor.as_deref().map(vendor_name);
        self.provider = vendor;
    }
}

/// A model vendor as people write it: Anthropic's models are Claude, Google's
/// Gemini; others as they spell themselves, else capitalized.
pub fn vendor_name(vendor: &str) -> String {
    match vendor.to_lowercase().as_str() {
        "anthropic" | "claude" => "Claude".into(),
        "openai" | "openai-codex" => "OpenAI".into(),
        "google" | "gemini" => "Gemini".into(),
        _ => {
            let mut chars = vendor.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}

/// Tokens the conversation occupies now, and the model's window when known.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ContextUse {
    pub used: u64,
    pub window: Option<u64>,
}

/// Tokens of every response the transcript records, summed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Session {
    /// Input read uncached.
    pub input: u64,
    /// Output, reasoning included.
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `output` spent reasoning, when recorded.
    pub reasoning: Option<u64>,
    pub cost_usd: Option<f64>,
    pub responses: u64,
}

/// One rate-limit window of the account's plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Limit {
    pub name: String,
    /// The model or feature it applies to, when not to all use.
    pub scope: Option<String>,
    pub used_percent: f64,
    pub window_minutes: Option<u64>,
    pub resets_at_ms: Option<i64>,
    /// When the provider last learned it.
    pub as_of_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Credits {
    pub balance: Option<String>,
    pub unlimited: bool,
}

/// Token counts as the session totals keep them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: Option<u64>,
}

impl Tokens {
    pub fn add(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.reasoning = match (self.reasoning, other.reasoning) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0).saturating_add(b.unwrap_or(0))),
        };
    }

    pub fn subtract(&mut self, other: Self) {
        self.input = self.input.saturating_sub(other.input);
        self.output = self.output.saturating_sub(other.output);
        self.cache_read = self.cache_read.saturating_sub(other.cache_read);
        self.cache_write = self.cache_write.saturating_sub(other.cache_write);
        if let (Some(total), Some(part)) = (self.reasoning, other.reasoning) {
            self.reasoning = Some(total.saturating_sub(part));
        }
    }

    pub fn session(self, responses: u64, cost_usd: Option<f64>) -> Session {
        Session {
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            reasoning: self.reasoning,
            cost_usd,
            responses,
        }
    }
}

/// A provider's own JSON file beside its transcripts, when it is a regular
/// file of at most `limit` bytes.
pub fn read_json(path: &Path, limit: u64) -> Option<Value> {
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// A record's own time, in milliseconds.
pub fn timestamp_ms(record: &Value) -> Option<i64> {
    record["timestamp"]
        .as_str()
        .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
        .map(|stamp| stamp.timestamp_millis())
}

/// A non-negative token count, written as an integer or a float.
pub fn count(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| {
            value
                .as_f64()
                .filter(|number| number.is_finite() && *number >= 0.0)
                .map(|number| number as u64)
        })
        .unwrap_or(0)
}

/// A short metadata string as recorded, never a long or multi-line one.
pub fn label(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty() && text.len() <= 128 && !text.chars().any(char::is_control))
        .map(str::to_owned)
}

/// How a limit window is called: Codex's names for the common ones.
pub fn window_name(minutes: u64) -> String {
    match minutes {
        300 => "5-hour".into(),
        1440 => "daily".into(),
        10080 => "weekly".into(),
        40320..=44640 => "monthly".into(),
        525_600 | 527_040 => "annual".into(),
        _ if minutes.is_multiple_of(1440) => format!("{}-day", minutes / 1440),
        _ if minutes.is_multiple_of(60) => format!("{}-hour", minutes / 60),
        _ => format!("{minutes}-minute"),
    }
}

/// A Claude model ID's name, as Claude Code shows it: `claude-opus-5-5` is
/// `Opus 5.5`. Other IDs stay as given.
pub fn model_name(id: &str) -> String {
    let named = || {
        let base = id.strip_prefix("claude-")?;
        let base = base.split_once('[').map_or(base, |(base, _)| base);
        let mut parts: Vec<&str> = base.split('-').collect();
        if parts
            .last()
            .is_some_and(|last| last.len() == 8 && last.bytes().all(|byte| byte.is_ascii_digit()))
        {
            parts.pop();
        }
        let numeric = |part: &&str| {
            !part.is_empty() && part.len() <= 2 && part.bytes().all(|byte| byte.is_ascii_digit())
        };
        let family =
            |part: &&str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_lowercase());
        // Current IDs put the family first (`opus-4-5`), older ones last
        // (`3-5-sonnet`).
        let (family_name, version) = match parts.as_slice() {
            [name, version @ ..] if family(name) && version.iter().all(numeric) => (*name, version),
            [version @ .., name] if family(name) && version.iter().all(numeric) => (*name, version),
            _ => return None,
        };
        if version.is_empty() {
            return None;
        }
        let mut name = family_name.to_owned();
        name[..1].make_ascii_uppercase();
        Some(format!("{name} {}", version.join(".")))
    };
    named().unwrap_or_else(|| id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendors_read_as_people_write_them() {
        let mut model = Model::new("claude-opus-5-5");
        model.served_by(Some("anthropic".into()));
        assert_eq!(model.provider.as_deref(), Some("anthropic"));
        assert_eq!(model.provider_name.as_deref(), Some("Claude"));
        model.served_by(None);
        assert_eq!(model.provider_name, None);
        assert_eq!(vendor_name("openai-codex"), "OpenAI");
        assert_eq!(vendor_name("google"), "Gemini");
        assert_eq!(vendor_name("openrouter"), "Openrouter");
        assert_eq!(vendor_name(""), "");
    }

    #[test]
    fn claude_ids_get_their_names_and_others_stay_as_given() {
        for (id, name) in [
            ("claude-opus-5-5", "Opus 5.5"),
            ("claude-sonnet-5-5", "Sonnet 5.5"),
            ("claude-fable-5-1", "Fable 5.1"),
            ("claude-opus-5", "Opus 5"),
            ("claude-haiku-4-5-20251001", "Haiku 4.5"),
            ("claude-opus-5-5[1m]", "Opus 5.5"),
            ("claude-3-5-sonnet-20241022", "Sonnet 3.5"),
            ("gpt-6-astra", "gpt-6-astra"),
            ("claude-", "claude-"),
            ("claude-opus", "claude-opus"),
            ("claude-opus-4-5-thinking", "claude-opus-4-5-thinking"),
            (
                "us.anthropic.claude-opus-4-1-v1:0",
                "us.anthropic.claude-opus-4-1-v1:0",
            ),
        ] {
            assert_eq!(model_name(id), name, "{id}");
        }
    }

    #[test]
    fn limit_windows_are_named_like_codex_names_them() {
        assert_eq!(window_name(300), "5-hour");
        assert_eq!(window_name(10080), "weekly");
        assert_eq!(window_name(1440), "daily");
        assert_eq!(window_name(43200), "monthly");
        assert_eq!(window_name(120), "2-hour");
        assert_eq!(window_name(2880), "2-day");
        assert_eq!(window_name(45), "45-minute");
    }
}
