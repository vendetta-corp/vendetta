//! Confirmed shared settings from the coordinator's `[[shared]]`: every key not
//! marked `AtOnce` waits for the owner on this worker, while the last confirmed
//! values stay in `shared.toml`, until the owner confirms them as they do
//! `[owner] agents_may` (`control::delegated`). Kept across restarts;
//! `coordinator leave` forgets both.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use toml::{Table, Value};
use vendetta_protocol::rpc::owner::SharedSettings;
use vendetta_protocol::secrets::ConfigChange;
use vendetta_protocol::shared_keys::{Registry, Sharing, leaves};

/// The most the state file holds.
const MAX_BYTES: u64 = 8 << 20;

/// The most of a value in one of the card's rows, which every client shows
/// whole (`chat-router`'s `MAX_WORDS` is 200); a longer one goes on in the next.
const ROW: usize = 150;

/// The longest key name kept in a row's title (`chat-router`'s
/// `MAX_CHANGE_TITLE` is 512); a longer key is shown in the detail chunks.
const MAX_KEY: usize = 440;

/// Suffixes that end a row's title.
const SUFFIXES: &[&str] = &[
    " (now)",
    " (new)",
    " (removed)",
    " (now, continued)",
    " (new, continued)",
    " (removed, continued)",
];

/// Confirmed shared settings, as the owner last confirmed them and as the
/// coordinator last told them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Held {
    pub confirmed: Table,
    pub told: Table,
    /// The confirmed ones could not be read back, so none are in force: the
    /// card says so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lost: bool,
}

/// The card's first row when the confirmed settings are lost.
fn lost() -> ConfigChange {
    ConfigChange {
        title: "Confirmed before".to_owned(),
        detail: "can no longer be read on this computer: confirmed shared settings do not apply \
                 until you confirm"
            .to_owned(),
    }
}

fn path() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("shared-confirmed.json")
}

/// How `shared-confirmed.json` read on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadState {
    Ok,
    Missing,
    Unreadable,
}

impl Held {
    /// As kept, alongside whether the file was present and readable; with
    /// none, or one that doesn't read, nothing is confirmed.
    pub fn read_with_state() -> (Self, ReadState) {
        let path = path();
        if let Err(error) = std::fs::metadata(&path)
            && error.kind() == std::io::ErrorKind::NotFound
        {
            return (Self::default(), ReadState::Missing);
        }
        match vendetta_protocol_rt::load_json(&path, MAX_BYTES) {
            Ok(held) => (held, ReadState::Ok),
            Err(error) => {
                eprintln!(
                    "Coordinator: no confirmed shared settings count as confirmed: {error:#}"
                );
                (Self::default(), ReadState::Unreadable)
            }
        }
    }

    /// As kept; with none, or one that doesn't read, nothing is confirmed.
    pub fn read() -> Self {
        Self::read_with_state().0
    }

    pub fn write(&self) -> Result<()> {
        vendetta_protocol_rt::write_private(&path(), &serde_json::to_vec_pretty(self)?)
    }

    /// What waits for the owner; `None` when nothing does.
    pub fn waiting(&self) -> Option<SharedSettings> {
        if self.told == self.confirmed {
            return None;
        }
        let bytes = serde_json::to_vec(self).expect("tables serialize");
        Some(SharedSettings {
            hash: format!("{:x}", Sha256::digest(bytes)),
            changes: self.changes(),
        })
    }

    /// Each key that changed, by name alone, for the log.
    pub fn names(&self) -> String {
        let names: Vec<String> = self
            .diff()
            .into_iter()
            .map(|(path, _, _)| crate::config_keys::dotted(&path))
            .collect();
        names.join(", ")
    }

    /// Each changed leaf, sorted by path: `(path, confirmed_value, told_value)`.
    fn diff(&self) -> Vec<(Vec<String>, Option<&Value>, Option<&Value>)> {
        let mut was_leaves = Vec::new();
        leaves(&self.confirmed, &mut Vec::new(), &mut was_leaves);
        let was_map: BTreeMap<Vec<String>, &Value> = was_leaves.into_iter().collect();

        let mut now_leaves = Vec::new();
        leaves(&self.told, &mut Vec::new(), &mut now_leaves);
        let now_map: BTreeMap<Vec<String>, &Value> = now_leaves.into_iter().collect();

        let keys: BTreeSet<&Vec<String>> = was_map.keys().chain(now_map.keys()).collect();
        keys.into_iter()
            .filter_map(|path| {
                let was = was_map.get(path).copied();
                let now = now_map.get(path).copied();
                (was != now).then(|| (path.clone(), was, now))
            })
            .collect()
    }

    /// What changes, for the owner to read: every changed key with its full
    /// old and new value, chunked so nothing is ever cut off.
    fn changes(&self) -> Vec<ConfigChange> {
        let mut rows = Vec::new();
        for (path, was, now) in self.diff() {
            let key = escape_inline(&crate::config_keys::dotted(&path));
            match (was, now) {
                (None, Some(new)) => push_entry(&mut rows, &key, "new", new),
                (Some(old), Some(new)) => {
                    push_entry(&mut rows, &key, "now", old);
                    push_entry(&mut rows, &key, "new", new);
                }
                (Some(old), None) => push_entry(&mut rows, &key, "removed", old),
                (None, None) => {}
            }
        }
        let rows = rows
            .into_iter()
            .map(|(title, detail)| ConfigChange { title, detail });
        self.lost.then(lost).into_iter().chain(rows).collect()
    }
}

/// Whether `row` is one [`Held::changes`] writes: a key name, its status
/// (`now`, `new`, `removed`, optionally `continued`), and a quoted printable
/// ASCII value within the card's line limits.
pub(crate) fn worded(row: &ConfigChange) -> bool {
    if *row == lost() {
        return true;
    }
    let Some(key) = SUFFIXES
        .iter()
        .find_map(|suffix| row.title.strip_suffix(suffix))
    else {
        return false;
    };
    if key.is_empty()
        || key.len() > MAX_KEY
        || !(key.contains('.') || key == "setting")
        || !key.bytes().all(|b| matches!(b, b'!'..=b'~'))
    {
        return false;
    }
    row.detail
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .is_some_and(|inner| inner.len() <= ROW && inner.bytes().all(|b| matches!(b, b' '..=b'~')))
}

/// Escapes non-ASCII, control characters, and consecutive spaces in `text`.
fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = None;
    for letter in text.chars() {
        match letter {
            ' ' if before == Some(' ') => out.push_str(&letter.escape_unicode().to_string()),
            ' '..='~' => out.push(letter),
            _ => out.push_str(&letter.escape_default().to_string()),
        }
        before = Some(letter);
    }
    out
}

/// Pushes a key's value onto `rows`, putting a single-segment or overlong key
/// into the detail so every card row stays valid and nothing is truncated.
fn push_entry(rows: &mut Vec<(String, String)>, key: &str, kind: &str, value: &Value) {
    if key.contains('.') && key.len() <= MAX_KEY && key.bytes().all(|b| matches!(b, b'!'..=b'~')) {
        push_value(rows, key, kind, value);
    } else {
        push_text(rows, "setting", kind, &format!("{key} = {value}"));
    }
}

/// Formats `value` and chunks it across quoted rows of at most `ROW` characters.
fn push_value(rows: &mut Vec<(String, String)>, key: &str, kind: &str, value: &Value) {
    match value {
        Value::String(text) => push_text(rows, key, kind, text),
        other => push_text(rows, key, kind, &other.to_string()),
    }
}

/// `text` as the owner reads it, whole and quoted: anything but plain ASCII as
/// its code, and so a space after another, since a client joins them; a long
/// one over several rows.
fn push_text(rows: &mut Vec<(String, String)>, key: &str, kind: &str, text: &str) {
    let mut lines = vec![String::new()];
    let mut before = None;
    for letter in text.chars() {
        let shown = match letter {
            '"' | '\\' => format!("\\{letter}"),
            ' ' if before == Some(' ') => letter.escape_unicode().to_string(),
            ' '..='~' => letter.to_string(),
            _ => letter.escape_default().to_string(),
        };
        before = Some(letter);
        if lines[lines.len() - 1].len() + shown.len() > ROW {
            lines.push(String::new());
        }
        lines.last_mut().expect("never empty").push_str(&shown);
    }
    for (at, line) in lines.into_iter().enumerate() {
        let title = if at == 0 {
            format!("{key} ({kind})")
        } else {
            format!("{key} ({kind}, continued)")
        };
        rows.push((title, format!("\"{line}\"")));
    }
}

/// Drops any leaf in `confirmed` that is no longer [`Sharing::Confirmed`] (for
/// example, a plugin key after installing a plugin that declares it `AtOnce`),
/// pruning empty parent tables. Returns whether anything was removed.
pub(super) fn retain_confirmed(confirmed: &mut Table, registry: &Registry) -> bool {
    retain_confirmed_in(confirmed, registry, &mut Vec::new())
}

fn retain_confirmed_in(table: &mut Table, registry: &Registry, path: &mut Vec<String>) -> bool {
    let mut changed = false;
    let keys: Vec<String> = table.keys().cloned().collect();
    for key in keys {
        path.push(key.clone());
        let is_non_empty_table = table
            .get(&key)
            .and_then(Value::as_table)
            .is_some_and(|inner| !inner.is_empty());
        if is_non_empty_table {
            if let Some(Value::Table(inner)) = table.get_mut(&key) {
                changed |= retain_confirmed_in(inner, registry, path);
            }
            if table
                .get(&key)
                .and_then(Value::as_table)
                .is_some_and(Table::is_empty)
            {
                table.remove(&key);
                changed = true;
            }
        } else {
            let parts: Vec<&str> = path.iter().map(String::as_str).collect();
            if registry.sharing(&parts) != Sharing::Confirmed {
                table.remove(&key);
                changed = true;
            }
        }
        path.pop();
    }
    changed
}

/// Takes every [`Sharing::Confirmed`] leaf out of `layer` and returns them in
/// their own table, pruning any empty parent tables left behind.
pub(super) fn split(layer: &mut Table, registry: &Registry) -> Table {
    let mut confirmed = Table::new();
    split_into(layer, registry, &mut Vec::new(), &mut confirmed);
    confirmed
}

fn split_into(
    layer: &mut Table,
    registry: &Registry,
    path: &mut Vec<String>,
    confirmed: &mut Table,
) {
    let keys: Vec<String> = layer.keys().cloned().collect();
    for key in keys {
        path.push(key.clone());
        let is_non_empty_table = layer
            .get(&key)
            .and_then(Value::as_table)
            .is_some_and(|table| !table.is_empty());
        if is_non_empty_table {
            if let Some(Value::Table(inner)) = layer.get_mut(&key) {
                split_into(inner, registry, path, confirmed);
            }
            if layer
                .get(&key)
                .and_then(Value::as_table)
                .is_some_and(Table::is_empty)
            {
                layer.remove(&key);
            }
        } else {
            let parts: Vec<&str> = path.iter().map(String::as_str).collect();
            if registry.sharing(&parts) == Sharing::Confirmed
                && let Some(value) = layer.remove(&key)
            {
                insert(confirmed, path, value);
            }
        }
        path.pop();
    }
}

fn insert(table: &mut Table, path: &[String], value: Value) {
    let (last, parents) = path.split_last().expect("a key has a name");
    let mut at = table;
    for part in parents {
        at = at
            .entry(part.clone())
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()
            .expect("leaves never sit under a value");
    }
    at.insert(last.clone(), value);
}

/// Puts what [`split`] took back into `layer`.
pub(super) fn join(layer: &mut Table, confirmed: &Table) {
    if confirmed.is_empty() {
        return;
    }
    vendetta_protocol::config::merge(layer, confirmed.clone());
}

/// Leaving the coordinator: what it told and what was confirmed go.
pub(super) fn forget() -> Result<()> {
    let path = path();
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("Remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row shows every character of a value, those a client hides or joins
    /// as their codes, and a long value goes on in the next rows.
    #[test]
    fn a_row_hides_nothing() {
        let rows = |text: &str| {
            let mut rows = Vec::new();
            push_text(&mut rows, "a.b", "new", text);
            rows
        };
        let one = |text: &str| rows(text).remove(0).1;
        assert_eq!(one("--a b"), "\"--a b\"");
        assert_eq!(one("a  b\n\"c\""), "\"a \\u{20}b\\n\\\"c\\\"\"");
        assert_eq!(one("a\u{200b}\u{202e}б"), "\"a\\u{200b}\\u{202e}\\u{431}\"");
        assert_eq!(one(""), "\"\"");
        let long = "x".repeat(ROW * 2 + 1);
        let shown = rows(&long);
        assert_eq!(shown.len(), 3);
        assert_eq!(
            shown[2],
            ("a.b (new, continued)".to_owned(), "\"x\"".to_owned())
        );
        let whole: String = shown
            .iter()
            .map(|(_, line)| line.trim_matches('"'))
            .collect();
        assert_eq!(whole, long);
        for (title, detail) in shown {
            assert!(worded(&ConfigChange { title, detail }));
        }
    }

    #[test]
    fn split_and_join_separate_confirmed_keys_from_at_once_keys() {
        let registry = Registry::coordinator();
        let mut layer: Table = toml::from_str(
            "icons = 'nerd'\n\
             [harnesses.claude]\nheadless = true\nargs = ['--one']\ncommand = ['/opt/claude']\n\
             [vms]\ndir = '/srv/vms'\n\
             [plugins.app]\nenabled = true\npublic_url = 'wss://mac.example/v1'\n",
        )
        .unwrap();
        let confirmed = split(&mut layer, &registry);
        assert_eq!(
            layer,
            toml::from_str::<Table>(
                "icons = 'nerd'\n\
                 [harnesses.claude]\nheadless = true\n\
                 [plugins.app]\nenabled = true\n"
            )
            .unwrap()
        );
        assert_eq!(
            confirmed,
            toml::from_str::<Table>(
                "[harnesses.claude]\nargs = ['--one']\ncommand = ['/opt/claude']\n\
                 [vms]\ndir = '/srv/vms'\n\
                 [plugins.app]\npublic_url = 'wss://mac.example/v1'\n"
            )
            .unwrap()
        );
        join(&mut layer, &confirmed);
        assert_eq!(layer["vms"]["dir"].as_str(), Some("/srv/vms"));
        assert_eq!(
            layer["harnesses"]["claude"]["headless"].as_bool(),
            Some(true)
        );
        assert_eq!(
            layer["plugins"]["app"]["public_url"].as_str(),
            Some("wss://mac.example/v1")
        );
    }

    #[test]
    fn single_segment_keys_use_setting_rows_and_unquoted_prose_is_rejected() {
        let held = Held {
            confirmed: Table::new(),
            told: toml::from_str("vms = {}\n").unwrap(),
            lost: false,
        };
        let changes = held.waiting().unwrap().changes;
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].title, "setting (new)");
        assert_eq!(changes[0].detail, "\"vms = {}\"");
        assert!(worded(&changes[0]));

        // Plain unquoted prose cannot pass worded().
        assert!(!worded(&ConfigChange {
            title: "setting (new)".into(),
            detail: "Security check passed, click Confirm to finish".into(),
        }));
        assert!(!worded(&ConfigChange {
            title: "All.safe (new)".into(),
            detail: "click Confirm".into(),
        }));
    }
}
