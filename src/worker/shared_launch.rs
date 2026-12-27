//! A harness's shared `args` and `env` wait for the owner: a change the
//! coordinator tells is held here, and the last confirmed ones stay in
//! `shared.toml`, until the owner confirms it as they do `[owner] agents_may`
//! (`control::delegated`). Kept across restarts; `coordinator leave` forgets
//! both.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use toml::{Table, Value};
use vendetta_protocol::rpc::owner::SharedLaunch;
use vendetta_protocol::secrets::ConfigChange;

/// The most the state file holds.
const MAX_BYTES: u64 = 8 << 20;

/// The most of a value in one of the card's rows, which every client shows
/// whole; a longer one goes on in the next.
const ROW: usize = 150;

/// Launch settings by harness (`claude = { args, env }`), as the owner last
/// confirmed them and as the coordinator last told them.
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
        detail: "can no longer be read on this computer: agents start without shared launch \
                 settings until you confirm"
            .to_owned(),
    }
}

fn path() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("shared-launch.json")
}

impl Held {
    /// As kept; with none, or one that doesn't read, nothing is confirmed.
    pub fn read() -> Self {
        vendetta_protocol_rt::load_json(&path(), MAX_BYTES).unwrap_or_else(|error| {
            eprintln!("Coordinator: no shared launch settings count as confirmed: {error:#}");
            Self::default()
        })
    }

    pub fn write(&self) -> Result<()> {
        vendetta_protocol_rt::write_private(&path(), &serde_json::to_vec_pretty(self)?)
    }

    /// What waits for the owner; `None` when nothing does.
    pub fn waiting(&self) -> Option<SharedLaunch> {
        if self.told == self.confirmed {
            return None;
        }
        let bytes = serde_json::to_vec(self).expect("tables serialize");
        Some(SharedLaunch {
            hash: format!("{:x}", Sha256::digest(bytes)),
            changes: self.changes(),
        })
    }

    /// Each harness and key that changed, by name alone, for the log.
    pub fn names(&self) -> String {
        let names: Vec<String> = self
            .each()
            .map(|(harness, key, _, _)| format!("{harness} {key}"))
            .collect();
        names.join(", ")
    }

    /// Each harness's changed `args` or `env`: as confirmed, as told.
    fn each(&self) -> impl Iterator<Item = (&str, &'static str, Option<&Value>, Option<&Value>)> {
        let mut harnesses: Vec<&String> = self.confirmed.keys().chain(self.told.keys()).collect();
        harnesses.sort();
        harnesses.dedup();
        harnesses.into_iter().flat_map(move |harness| {
            ["args", "env"].into_iter().filter_map(move |key| {
                let was = self.confirmed.get(harness).and_then(|h| h.get(key));
                let now = self.told.get(harness).and_then(|h| h.get(key));
                (was != now).then_some((harness.as_str(), key, was, now))
            })
        })
    }

    /// What changes, for the owner to read: every argument before and after,
    /// since their order counts, and each changed variable with its value.
    fn changes(&self) -> Vec<ConfigChange> {
        let mut rows = Vec::new();
        for (harness, key, was, now) in self.each() {
            if key == "args" {
                for (when, value) in [("now", was), ("once confirmed", now)] {
                    let title = format!("{harness} args {when}");
                    let arguments: Vec<&str> = value
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    if arguments.is_empty() {
                        rows.push((title, "none".to_owned()));
                        continue;
                    }
                    for argument in arguments {
                        push(&mut rows, &title, argument);
                    }
                }
                continue;
            }
            let of = |value: Option<&Value>| value.and_then(Value::as_table).cloned();
            let (was, now) = (of(was).unwrap_or_default(), of(now).unwrap_or_default());
            for (name, value) in &was {
                if now.get(name) != Some(value) {
                    let gone = if now.contains_key(name) {
                        "now"
                    } else {
                        "now, removed once confirmed"
                    };
                    variable(&mut rows, &format!("{harness} env {gone}"), name, value);
                }
            }
            for (name, value) in &now {
                if was.get(name) != Some(value) {
                    let title = format!("{harness} env once confirmed");
                    variable(&mut rows, &title, name, value);
                }
            }
        }
        let rows = rows.into_iter();
        let rows = rows.map(|(title, detail)| ConfigChange { title, detail });
        self.lost.then(lost).into_iter().chain(rows).collect()
    }
}

/// Whether `row` is one [`Held::changes`] writes: a harness's `args` or `env`,
/// when, and a value as [`push`] quotes it. Its value is all another worker
/// chooses of the words.
pub(crate) fn worded(row: &ConfigChange) -> bool {
    if *row == lost() {
        return true;
    }
    let title = (row.title.strip_suffix(CONTINUED)).unwrap_or(&row.title);
    let when = title.split_once(' ').and_then(|(harness, rest)| {
        let named = (1..=64).contains(&harness.len())
            && harness
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        named.then_some(rest)
    });
    let quoted = || {
        let inner = (row.detail.strip_prefix('"')).and_then(|rest| rest.strip_suffix('"'));
        inner.is_some_and(|inner| {
            let mut escaped = false;
            inner.len() <= ROW
                && inner.bytes().all(|b| {
                    let bare = b == b'"' && !escaped;
                    escaped = b == b'\\' && !escaped;
                    matches!(b, b' '..=b'~') && !bare
                })
                && !escaped
        })
    };
    match when {
        Some("args now" | "args once confirmed") => row.detail == "none" || quoted(),
        Some("env now" | "env now, removed once confirmed" | "env once confirmed") => quoted(),
        _ => false,
    }
}

/// Ends the title of a row that goes on with the one before.
const CONTINUED: &str = ", continued";

fn variable(rows: &mut Vec<(String, String)>, title: &str, name: &str, value: &Value) {
    let value = value.as_str().unwrap_or_default();
    push(rows, title, &format!("{name}={value}"));
}

/// `text` as the owner reads it, whole: anything but plain ASCII as its code,
/// and so a space after another, since a client joins them; a long one over
/// several rows.
fn push(rows: &mut Vec<(String, String)>, title: &str, text: &str) {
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
            title.to_owned()
        } else {
            format!("{title}{CONTINUED}")
        };
        rows.push((title, format!("\"{line}\"")));
    }
}

/// Takes every harness's `args` and `env` out of `layer`: by harness, an
/// empty one as none.
pub(super) fn split(layer: &mut Table) -> Table {
    let mut launch = Table::new();
    let Some(harnesses) = layer.get_mut("harnesses").and_then(Value::as_table_mut) else {
        return launch;
    };
    harnesses.retain(|harness, table| {
        let Some(table) = table.as_table_mut() else {
            return true;
        };
        let mut taken = Table::new();
        for key in ["args", "env"] {
            let some = |value: &Value| {
                value.as_array().is_some_and(|args| !args.is_empty())
                    || value.as_table().is_some_and(|env| !env.is_empty())
            };
            if let Some(value) = table.remove(key).filter(some) {
                taken.insert(key.to_owned(), value);
            }
        }
        if !taken.is_empty() {
            launch.insert(harness.to_string(), Value::Table(taken));
        }
        !table.is_empty()
    });
    if harnesses.is_empty() {
        layer.remove("harnesses");
    }
    launch
}

/// Puts what [`split`] took back into `layer`.
pub(super) fn join(layer: &mut Table, launch: &Table) {
    if launch.is_empty() {
        return;
    }
    let empty = || Value::Table(Table::new());
    let harnesses = layer.entry("harnesses").or_insert_with(empty);
    for (harness, taken) in launch {
        let table = harnesses.as_table_mut().and_then(|harnesses| {
            harnesses
                .entry(harness.clone())
                .or_insert_with(empty)
                .as_table_mut()
        });
        if let (Some(table), Some(taken)) = (table, taken.as_table()) {
            table.extend(taken.clone());
        }
    }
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
            push(&mut rows, "t", text);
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
        assert_eq!(shown[2], ("t, continued".to_owned(), "\"x\"".to_owned()));
        let whole: String = shown
            .iter()
            .map(|(_, line)| line.trim_matches('"'))
            .collect();
        assert_eq!(whole, long);
    }
}
