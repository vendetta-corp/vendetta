//! An installed plugin's `[plugins.NAME]` in the owner's config: added at
//! the end, replaced, switched on or off, or removed, every other byte
//! kept; each edit is checked to change that table alone.

use anyhow::{Context, Result, bail, ensure};
use std::path::Path;

/// The comment above a table `vendetta plugin` wrote.
const MARK: &str = "# Installed by `vendetta plugin install`";

fn is_header(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with('[')
        && trimmed
            .split('#')
            .next()
            .is_some_and(|part| part.trim_end().ends_with(']'))
}

/// The table a header names, its dotted parts unquoted.
fn header_name(line: &str) -> Option<String> {
    let body = line.trim().split('#').next()?.trim();
    let body = body.strip_prefix("[[").map_or(body, |rest| {
        rest.strip_suffix("]]").map_or(rest, |inner| inner)
    });
    let inner = body
        .strip_prefix('[')
        .map_or(body, |rest| rest.strip_suffix(']').unwrap_or(rest));
    Some(
        inner
            .split('.')
            .map(|part| part.trim().trim_matches('"'))
            .collect::<Vec<_>>()
            .join("."),
    )
}

fn ours(line: &str, name: &str) -> bool {
    is_header(line)
        && header_name(line).is_some_and(|header| {
            let table = format!("plugins.{name}");
            header == table || header.starts_with(&format!("{table}."))
        })
}

/// The config's tables, `plugins.NAME` taken out.
fn without(table: &toml::Table, name: &str) -> toml::Table {
    let mut table = table.clone();
    if let Some(toml::Value::Table(plugins)) = table.get_mut("plugins") {
        plugins.remove(name);
        if plugins.is_empty() {
            table.remove("plugins");
        }
    }
    table
}

/// `text` without `[plugins.NAME]` and its subtables, and the mark above it.
pub fn remove_text(text: &str, name: &str) -> Result<String> {
    let before: toml::Table = toml::from_str(text).context("Your config does not parse")?;
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut skipping = false;
    for line in lines {
        if is_header(line) {
            skipping = ours(line, name);
            if skipping {
                while kept
                    .last()
                    .is_some_and(|last| last.trim().is_empty() || last.trim() == MARK)
                {
                    kept.pop();
                }
            }
        }
        if !skipping {
            kept.push(line);
        }
    }
    let mut after = kept.concat();
    if !after.is_empty() && !after.ends_with('\n') {
        after.push('\n');
    }
    let parsed: toml::Table = toml::from_str(&after).context("The result does not parse")?;
    ensure!(
        parsed == without(&before, name),
        "[plugins.{name}] is written so that it can't be changed alone: edit it by hand"
    );
    Ok(after)
}

/// `text` with `[plugins.NAME]` as `table`, at the end, in place of any.
pub fn set_text(text: &str, name: &str, table: &toml::Table) -> Result<String> {
    let before: toml::Table = if text.trim().is_empty() {
        toml::Table::new()
    } else {
        toml::from_str(text).context("Your config does not parse")?
    };
    let mut after = if before
        .get("plugins")
        .and_then(|plugins| plugins.get(name))
        .is_some()
    {
        remove_text(text, name)?
    } else {
        text.to_owned()
    };
    let mut plugins = toml::Table::new();
    plugins.insert(name.to_owned(), toml::Value::Table(table.clone()));
    let mut wrapper = toml::Table::new();
    wrapper.insert("plugins".into(), toml::Value::Table(plugins));
    let written = toml::to_string(&wrapper)?;
    if !after.is_empty() && !after.ends_with('\n') {
        after.push('\n');
    }
    if !after.trim().is_empty() {
        after.push('\n');
    }
    after.push_str(MARK);
    after.push('\n');
    after.push_str(written.trim_start_matches("[plugins]\n"));
    let parsed: toml::Table = toml::from_str(&after).context("The result does not parse")?;
    let mut expected = without(&before, name);
    expected
        .entry("plugins")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .context("Your config's plugins is not a table")?
        .insert(name.to_owned(), toml::Value::Table(table.clone()));
    ensure!(
        parsed == expected,
        "[plugins.{name}] can't be written alone: edit your config by hand"
    );
    Ok(after)
}

/// `text` with `[plugins.NAME] enabled` set to `on`, every other line kept.
pub fn enable_text(text: &str, name: &str, on: bool) -> Result<String> {
    let before: toml::Table = toml::from_str(text).context("Your config does not parse")?;
    ensure!(
        before
            .get("plugins")
            .and_then(|plugins| plugins.get(name))
            .is_some_and(toml::Value::is_table),
        "Your config has no [plugins.{name}]"
    );
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let start = lines
        .iter()
        .position(|line| is_header(line) && header_name(line) == Some(format!("plugins.{name}")))
        .with_context(|| format!("[plugins.{name}] is written inline: edit it by hand"))?;
    let end = lines[start + 1..]
        .iter()
        .position(|line| is_header(line))
        .map_or(lines.len(), |at| start + 1 + at);
    let line = format!("enabled = {on}\n");
    let mut out: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
    if !out[start].ends_with('\n') {
        out[start].push('\n');
    }
    match (start + 1..end).find(|&at| {
        let key = lines[at].trim_start();
        key.strip_prefix("enabled")
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    }) {
        Some(at) => out[at] = line,
        None => out.insert(start + 1, line),
    }
    let after = out.concat();
    let parsed: toml::Table = toml::from_str(&after).context("The result does not parse")?;
    let mut expected = before.clone();
    if let Some(table) = expected
        .get_mut("plugins")
        .and_then(|plugins| plugins.get_mut(name))
        .and_then(toml::Value::as_table_mut)
    {
        table.insert("enabled".into(), on.into());
    }
    ensure!(
        parsed == expected,
        "[plugins.{name}] can't be switched alone: edit your config by hand"
    );
    Ok(after)
}

/// The owner's `[plugins.NAME]`, if any.
pub fn table(path: &Path, name: &str) -> Result<Option<toml::Table>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| path.display().to_string()),
    };
    let table: toml::Table = toml::from_str(&text).context("Your config does not parse")?;
    Ok(table
        .get("plugins")
        .and_then(|plugins| plugins.get(name))
        .and_then(toml::Value::as_table)
        .cloned())
}

/// Edits the config at `path` with `edit`, written whole through a file
/// beside it, its mode kept. The worker applies it on its own.
pub fn edit(path: &Path, edit: impl FnOnce(&str) -> Result<String>) -> Result<()> {
    use std::{
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
    };
    let (text, mode) = match std::fs::read_to_string(path) {
        Ok(text) => (text, std::fs::metadata(path)?.permissions().mode() & 0o777),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (String::new(), 0o600),
        Err(error) => return Err(error).with_context(|| path.display().to_string()),
    };
    let after = edit(&text)?;
    let folder = path.parent().context("The config has no folder")?;
    std::fs::create_dir_all(folder)?;
    let temporary = folder.join(format!(
        ".{}.plugin-{}",
        path.file_name()
            .context("The config has no name")?
            .to_string_lossy(),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)?;
    file.write_all(after.as_bytes())?;
    file.sync_all()?;
    drop(file);
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        bail!("Writing {}: {error}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "# mine\n[master]\nharness = \"claude\"\n\n[plugins.terminal-tmux]\n\n[plugins.other]\ncommand = [\"x\"]\n";

    fn table() -> toml::Table {
        toml::from_str(
            "enabled = false\ncommand = [\"/p/notes\"]\npath = \"~/n\"\n[[commands]]\nname = \"notes\"\ndescription = \"d\"\n[keys]\na = 1\n",
        )
        .unwrap()
    }

    #[test]
    fn a_table_is_added_replaced_and_removed_alone() {
        let added = set_text(CONFIG, "notes", &table()).unwrap();
        assert!(added.starts_with(CONFIG), "{added}");
        assert!(added.contains("[plugins.notes]\n"), "{added}");
        assert!(added.contains("[[plugins.notes.commands]]"), "{added}");
        let mut changed = table();
        changed.insert("path".into(), "~/elsewhere".into());
        let replaced = set_text(&added, "notes", &changed).unwrap();
        assert_eq!(replaced.matches(MARK).count(), 1, "{replaced}");
        assert!(replaced.contains("~/elsewhere"));
        assert_eq!(remove_text(&replaced, "notes").unwrap(), CONFIG);
        // From nothing.
        let fresh = set_text("", "notes", &table()).unwrap();
        assert!(fresh.starts_with(MARK), "{fresh}");
    }

    #[test]
    fn switching_a_plugin_changes_its_enabled_line_alone() {
        let added = set_text(CONFIG, "notes", &table()).unwrap();
        let on = enable_text(&added, "notes", true).unwrap();
        assert_eq!(on.replace("enabled = true", "enabled = false"), added);
        let other = enable_text(CONFIG, "other", false).unwrap();
        assert!(other.contains("[plugins.other]\nenabled = false\ncommand"));
        assert!(enable_text(CONFIG, "absent", true).is_err());
    }

    #[test]
    fn an_inline_table_is_left_for_the_owner() {
        let inline = "[plugins]\nnotes = { command = [\"x\"] }\n";
        assert!(remove_text(inline, "notes").is_err());
        assert!(enable_text(inline, "notes", true).is_err());
    }
}
