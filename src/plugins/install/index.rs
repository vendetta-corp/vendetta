//! The public plugin index: `plugins.json` on vendetta.sh, kept in
//! `website/site/public/plugins.json`, listing published plugins with their
//! source and tags. `VENDETTA_PLUGIN_INDEX` names another, an https URL or a
//! file, as tests do.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const DEFAULT: &str = "https://vendetta.sh/plugins.json";
pub const ENV: &str = "VENDETTA_PLUGIN_INDEX";
const MAX: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 1000;
const FETCH_TIME: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Entry {
    pub name: String,
    pub description: String,
    /// What `vendetta plugin install` takes.
    pub source: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Deserialize)]
struct Index {
    plugins: Vec<Entry>,
}

/// The index this install reads.
pub fn location() -> String {
    std::env::var(ENV)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT.to_owned())
}

/// The index's entries, checked, each well formed or left out.
pub fn parse(bytes: &[u8]) -> Result<Vec<Entry>> {
    let index: Index = serde_json::from_slice(bytes).context("The plugin index")?;
    ensure!(
        index.plugins.len() <= MAX_ENTRIES,
        "The plugin index lists over {MAX_ENTRIES}"
    );
    let line = |text: &str, max: usize| {
        !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
    };
    Ok(index
        .plugins
        .into_iter()
        .filter(|entry| {
            vendetta_plugins::valid_name(&entry.name)
                && line(&entry.description, 300)
                && super::source::Source::parse(&entry.source, None).is_ok()
                && entry.tags.len() <= 16
                && entry
                    .tags
                    .iter()
                    .all(|tag| vendetta_plugins::valid_name(tag))
        })
        .collect())
}

/// Reads the index at `location`: an https URL, or a file.
pub fn load(location: &str) -> Result<Vec<Entry>> {
    let bytes = if location.starts_with("https://") {
        let output = std::process::Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-time",
                &FETCH_TIME.as_secs().to_string(),
                "--max-filesize",
                &MAX.to_string(),
                "--",
                location,
            ])
            .stdin(std::process::Stdio::null())
            .output()
            .context("Running curl")?;
        ensure!(
            output.status.success(),
            "{location}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        output.stdout
    } else {
        let path = location.strip_prefix("file://").unwrap_or(location);
        ensure!(
            std::fs::metadata(path)
                .with_context(|| path.to_owned())?
                .len()
                <= MAX,
            "{path}: over {MAX} bytes"
        );
        std::fs::read(path)?
    };
    parse(&bytes)
}

/// The entries matching every word (in the name, description, or tags) and
/// `tag`.
pub fn search<'a>(entries: &'a [Entry], words: &[String], tag: Option<&str>) -> Vec<&'a Entry> {
    entries
        .iter()
        .filter(|entry| tag.is_none_or(|tag| entry.tags.iter().any(|have| have == tag)))
        .filter(|entry| {
            let text = format!(
                "{} {} {}",
                entry.name,
                entry.description,
                entry.tags.join(" ")
            )
            .to_lowercase();
            words.iter().all(|word| text.contains(&word.to_lowercase()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_keeps_well_formed_entries_and_searches_them() {
        let index = br#"{"plugins": [
            {"name": "notes", "description": "Your notes", "source": "me/notes", "tags": ["notes"]},
            {"name": "Bad", "description": "x", "source": "me/bad"},
            {"name": "pager", "description": "Pages you", "source": "git.example.com/me/pager", "tags": ["alerts"]}
        ]}"#;
        let entries = parse(index).unwrap();
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["notes", "pager"]
        );
        assert_eq!(search(&entries, &["PAGES".into()], None).len(), 1);
        assert_eq!(search(&entries, &[], Some("alerts"))[0].name, "pager");
        assert!(search(&entries, &["nothing".into()], None).is_empty());
    }

    #[test]
    fn the_published_index_parses() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/website/site/public/plugins.json"
        );
        let text = std::fs::read(path).unwrap();
        let raw: serde_json::Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(
            parse(&text).unwrap().len(),
            raw["plugins"].as_array().unwrap().len(),
            "every entry is well formed"
        );
    }
}
