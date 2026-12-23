//! `vendetta config set`, `unset`, and `edit`: one key of `config.toml`
//! changed, every other byte kept. A value is read as its key's type in
//! `config_keys`, and the whole file is checked before it is written.

use super::config_check;
use crate::config_keys::{self, Node, dotted, listed};
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;
use toml_edit::{DocumentMut, Item, TableLike};
use vendetta_base::project_identity::{split_login, without_login};

/// Tables Vendetta writes itself, and the command that does.
const WRITTEN: [(&str, &str); 2] = [
    ("person", "`vendetta people` writes it"),
    (
        "coordinator",
        "`vendetta coordinator join` and `leave` write it",
    ),
];

/// A key `config set` and `unset` may change, and its schema when it has one: the
/// chooser, the deploy scripts, and a plugin Vendetta does not ship read their own.
fn editable(parts: Vec<String>) -> Result<(Vec<String>, Option<Node>)> {
    if let Some((table, who)) = WRITTEN.iter().find(|(table, _)| *table == parts[0]) {
        bail!("[{table}] is not yours to change here: {who}");
    }
    let node = config_keys::node(&parts);
    let plugins_own = matches!(parts.as_slice(), [plugins, name, _, ..]
        if plugins == "plugins" && vendetta_plugins::shipped_manifest(name).is_none());
    ensure!(
        node.is_some() || plugins_own || config_keys::free(&parts),
        "{}",
        config_keys::unknown(&parts)
    );
    Ok((parts, node))
}

/// `words`, as typed after `config set KEY`, as the value `node` takes: a list's
/// items one by one, `on` and `yes` for a boolean, a bare word for a string.
pub(crate) fn value(node: Option<Node>, words: &[String]) -> Result<toml::Value> {
    let toml_value = |text: &str| {
        toml::from_str::<toml::Table>(&format!("v = {text}"))
            .ok()
            .and_then(|mut table| table.remove("v"))
    };
    let one = |node: Option<Node>, word: &str| -> toml::Value {
        let takes = |kind: &str| node.is_none_or(|node| node.takes(kind));
        if takes("boolean")
            && let Some(on) = match word {
                "true" | "on" | "yes" => Some(true),
                "false" | "off" | "no" => Some(false),
                _ => None,
            }
            // Without a schema only TOML's own words are booleans.
            && (node.is_some() || matches!(word, "true" | "false"))
        {
            return on.into();
        }
        match toml_value(word) {
            // `2` for a string key is the string "2".
            Some(parsed) if parsed.is_str() || takes(kind(&parsed)) => parsed,
            _ => word.into(),
        }
    };
    let list = node
        .is_some_and(|node| node.takes("array") && (words.len() != 1 || !node.takes("string")))
        || (node.is_none() && words.len() > 1);
    if list {
        if let [word] = words
            && let Some(parsed @ toml::Value::Array(_)) = toml_value(word)
        {
            return Ok(parsed);
        }
        return Ok(toml::Value::Array(
            words
                .iter()
                .map(|word| one(node.and_then(Node::items), word))
                .collect(),
        ));
    }
    match words {
        [word] => Ok(one(node, word)),
        [] => bail!("Give it a value"),
        _ => bail!(
            "One value, not {}: quote it when it has spaces",
            words.len()
        ),
    }
}

/// A value's type as the schema names it.
fn kind(value: &toml::Value) -> &'static str {
    match value {
        toml::Value::String(_) | toml::Value::Datetime(_) => "string",
        toml::Value::Integer(_) => "integer",
        toml::Value::Float(_) => "number",
        toml::Value::Boolean(_) => "boolean",
        toml::Value::Array(_) => "array",
        toml::Value::Table(_) => "object",
    }
}

/// `text` to change in place, or why it does not parse, without the line at fault.
fn document(text: &str) -> Result<DocumentMut> {
    vendetta_base::config::table(text).context("Your config does not parse")?;
    text.parse().context("Your config does not parse")
}

/// `text` with the key at `parts` set to `value`, its comment kept.
fn set_text(text: &str, parts: &[String], value: &toml::Value) -> Result<String> {
    if windows(text) {
        let after = set_text(&text.replace("\r\n", "\n"), parts, value)?;
        return Ok(after.replace('\n', "\r\n"));
    }
    let mut document = document(text)?;
    let (last, tables) = parts.split_last().context("A key has a name")?;
    let mut at: &mut dyn TableLike = document.as_table_mut();
    for (depth, part) in tables.iter().enumerate() {
        let item = at.entry(part).or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            // `[a.b]` alone for a new b in a new a.
            table.set_implicit(depth + 1 < tables.len());
            Item::Table(table)
        });
        at = item.as_table_like_mut().with_context(|| {
            format!(
                "{} is a list of tables or a value: `vendetta config edit` changes it",
                dotted(&parts[..=depth])
            )
        })?;
    }
    let mut new: toml_edit::Value = value
        .to_string()
        .parse()
        .context("A value TOML can't write")?;
    match at.get_mut(last) {
        Some(Item::Value(old)) => {
            *new.decor_mut() = old.decor().clone();
            *old = new;
        }
        Some(_) => bail!("{} is a table: set one of its keys", dotted(parts)),
        None if tables.is_empty() && !text.trim().is_empty() => {
            return first_key(text, last, &new);
        }
        None => {
            at.insert(last, Item::Value(new));
        }
    }
    Ok(document.to_string())
}

/// `text` with a new key outside every table, under the comment the file opens with.
fn first_key(text: &str, key: &str, value: &toml_edit::Value) -> Result<String> {
    let header: usize = text
        .split_inclusive('\n')
        .take_while(|line| line.starts_with('#'))
        .map(str::len)
        .sum();
    // A comment right above a key or table is that one's, not the file's.
    let header = if text[header..].starts_with('\n') {
        header + 1
    } else {
        0
    };
    let after = format!(
        "{}{key} = {}\n{}{}",
        &text[..header],
        value.to_string().trim(),
        if text[header..].starts_with('[') || text[header..].starts_with('#') {
            "\n"
        } else {
            ""
        },
        &text[header..]
    );
    let mut expected = vendetta_base::config::table(text).context("Your config does not parse")?;
    let parsed: toml::Table = after.parse().context("The result does not parse")?;
    expected.insert(
        key.to_owned(),
        parsed.get(key).context("The key was not written")?.clone(),
    );
    ensure!(
        parsed == expected,
        "{key} can't be written alone: `vendetta config edit`"
    );
    Ok(after)
}

/// `text` without the key or table at `parts`; none when it is not there. A comment right
/// above it goes with it; the rest of the comments stay.
fn unset_text(text: &str, parts: &[String]) -> Result<Option<String>> {
    if windows(text) {
        let after = unset_text(&text.replace("\r\n", "\n"), parts)?;
        return Ok(after.map(|after| after.replace('\n', "\r\n")));
    }
    let mut document = document(text)?;
    let (last, tables) = parts.split_last().context("A key has a name")?;
    let mut at: &mut dyn TableLike = document.as_table_mut();
    for part in tables {
        match at.get_mut(part).and_then(Item::as_table_like_mut) {
            Some(table) => at = table,
            None => return Ok(None),
        }
    }
    if at.remove(last).is_none() {
        return Ok(None);
    }
    // The editor drops every comment above what it takes out.
    let without = document.to_string();
    let after = comments_back(text, &without);
    let table = |text: &str| text.parse::<toml::Table>().ok();
    Ok(Some(if table(&after) == table(&without) {
        after
    } else {
        without
    }))
}

/// Whether every line of `text` ends as Windows ends them.
fn windows(text: &str) -> bool {
    text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count()
}

/// `after`, which is `before` with some lines gone, and the comments among them that were
/// not about what went.
fn comments_back(before: &str, after: &str) -> String {
    let mut text = String::new();
    let mut gone: Vec<&str> = Vec::new();
    let diff = similar::TextDiff::from_lines(before, after);
    for change in diff.iter_all_changes() {
        if change.tag() == similar::ChangeTag::Delete {
            gone.push(change.value());
            continue;
        }
        let kept = put_back(&mut text, &std::mem::take(&mut gone));
        // One blank line after it, not its own and the next line's.
        if !(kept && change.value().trim().is_empty() && text.ends_with("\n\n")) {
            text.push_str(change.value());
        }
    }
    if put_back(&mut text, &gone) {
        text.truncate(text.trim_end().len());
        text.push('\n');
    }
    text
}

/// Adds the comments of the lines `gone` that stay to `text`; whether there were any.
fn put_back(text: &mut String, gone: &[&str]) -> bool {
    let mut kept = String::new();
    let mut above: Vec<&str> = Vec::new();
    let mut first = true;
    for line in gone {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            above.push(line);
            continue;
        }
        // Above what went or a table in it; a comment inside a table goes with it.
        if first || line.starts_with('[') {
            kept += &set_apart(&above);
        }
        first = false;
        above.clear();
    }
    if first {
        kept += &above.concat();
    }
    if !kept.contains('#') {
        return false;
    }
    let blank = text.is_empty() || text.ends_with("\n\n");
    text.push_str(if blank {
        kept.trim_start_matches('\n')
    } else {
        &kept
    });
    true
}

/// The comments of `above`, the lines over a key or table, that are not its own: those a
/// blank line sets apart, or all when they hold settings commented out.
fn set_apart(above: &[&str]) -> String {
    let own = above
        .iter()
        .rposition(|line| line.trim().is_empty())
        .map_or(0, |blank| blank + 1);
    let setting = |line: &&str| {
        let line = line.trim_start().trim_start_matches('#').trim();
        line.starts_with('[')
            || line.split_once('=').is_some_and(|(key, _)| {
                let key = key.trim();
                !key.is_empty()
                    && key
                        .chars()
                        .all(|letter| letter.is_ascii_alphanumeric() || "_-.\"".contains(letter))
            })
    };
    if above[own..].iter().any(setting) {
        return above.concat();
    }
    above[..own].concat()
}

/// `after` as the worker and the chooser would read it at `path`, or why they would
/// not; and nothing new wrong with a plugin's own table, which the worker leaves to it.
fn check(path: &Path, before: &str, after: &str) -> Result<()> {
    vendetta_base::config::layered_with_unknown(path, after)?;
    let table = |text: &str| text.parse::<toml::Table>().unwrap_or_default();
    let (before, after_table) = (table(before), table(after));
    let known = config_check::plugins(&before);
    let new: Vec<String> = config_check::plugins(&after_table)
        .into_iter()
        .filter(|problem| !known.contains(problem))
        .map(|(_, problem)| problem)
        .collect();
    ensure!(new.is_empty(), "{}", new.join("\n"));
    if before.get("tui") != after_table.get("tui") {
        let draft = tempfile::Builder::new().suffix(".toml").tempfile()?;
        std::fs::write(draft.path(), after)?;
        // The chooser names the draft it read; the owner knows the table.
        super::config_reload::check_tui(draft.path()).map_err(|error| {
            let said = format!("{error:#}");
            let why = said
                .split_once("Caused by:")
                .map_or(said.as_str(), |(_, why)| why);
            anyhow::anyhow!(
                "[tui]: {}",
                why.split_whitespace().collect::<Vec<_>>().join(" ")
            )
        })?;
    }
    Ok(())
}

/// Whether plugin `name` runs under the config `text` at `path`, its shared layer counted.
fn runs(path: &Path, text: &str, name: &str) -> bool {
    vendetta_base::config::layered_with_unknown(path, text).is_ok_and(|(_, config, _)| {
        vendetta_plugins::configured(&config.plugins, name).is_some_and(|plugin| plugin.enabled)
    })
}

/// What a change did beside what was asked, to say so.
#[derive(Debug, Default)]
pub(crate) struct Changed {
    /// Other keys of the same table the change replaced: a token's `command` for its `secret`.
    pub(crate) replaced: Vec<String>,
    /// The plugin whose new table was written turned off.
    pub(crate) left_off: Option<String>,
    /// It made the first `[master.start]`: the worker starts a Master now.
    pub(crate) master: bool,
    /// It wrote a credential, and others on this host could read the file until then.
    pub(crate) private: bool,
}

/// `key` as it names a key of the config at `path`, and its schema.
pub(crate) fn resolve(path: &Path, key: &str) -> Result<(Vec<String>, Option<Node>)> {
    let own = vendetta_base::settings::shared::Layers::read(path)
        .map(|layers| layers.effective())
        .unwrap_or_default();
    editable(config_keys::rejoined(config_keys::parts(key)?, &own))
}

/// Whether the key at `parts` turns a plugin on, which is more than a key: the plugin
/// installed, and what it needs set.
pub(crate) fn enables(parts: &[String]) -> bool {
    matches!(parts, [plugins, _, enabled] if plugins == "plugins" && enabled == "enabled")
}

/// Whether the key at `parts` holds a password or token itself, or a reference to one: a
/// variable of a program's environment, or a key of a plugin's own, named as one is.
pub(crate) fn holds_credential(parts: &[String], node: Option<Node>) -> bool {
    let environment = parts.len() > 1 && parts[parts.len() - 2] == "env";
    (environment || node.is_none())
        && parts
            .last()
            .is_some_and(|last| vendetta_base::settings::shared::secret(&[&last.to_lowercase()]))
}

/// Whether `text` at `parts` is how many tokens a model may use: `max_tokens = 4096`.
fn counts_tokens(parts: &[String], text: &str) -> bool {
    let named = parts
        .last()
        .is_some_and(|last| last.to_lowercase().ends_with("tokens"));
    named
        && !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'_')
}

/// Whether `value` for the key at `parts` is or holds a credential, not a reference to one.
pub(crate) fn credential(parts: &[String], node: Option<Node>, value: &toml::Value) -> bool {
    if no_reference(parts, value).is_some() {
        return true;
    }
    let source = node.is_some_and(Node::is_source);
    match value {
        toml::Value::Table(table) if source => config_check::no_reference(table).is_some(),
        toml::Value::Table(table) => table.iter().any(|(key, value)| {
            let mut parts = parts.to_vec();
            parts.push(key.clone());
            credential(&parts, node.and_then(|node| node.child(key)), value)
        }),
        toml::Value::Array(items) => items
            .iter()
            .any(|item| credential(parts, node.and_then(Node::items), item)),
        toml::Value::String(text) if text.contains("://") => unclear_login(text),
        // `auth = true` says whether, not what.
        toml::Value::Boolean(_) if !source => false,
        // A token where the table that says where one is belongs.
        _ if source => true,
        value => {
            holds_credential(parts, node)
                && !counts_tokens(parts, value.to_string().trim_matches('"'))
        }
    }
}

/// Whether `text` is a URL whose login [`without_login`] doesn't take out whole,
/// such as one with white space in it.
fn unclear_login(text: &str) -> bool {
    let scheme = text.split("://").next().unwrap_or_default();
    let url = scheme
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte));
    url && split_login(text).0 != without_login(text)
}

/// Why `value` for the key at `parts` of a token's `{ secret }` or `{ env }` names no
/// place one is kept.
fn no_reference(parts: &[String], value: &toml::Value) -> Option<String> {
    let (last, source) = parts.split_last()?;
    config_keys::node(source).filter(|node| node.is_source())?;
    let table = toml::Table::from_iter([(last.clone(), value.clone())]);
    config_check::no_reference(&table).map(|problem| format!("{}.{problem}", dotted(source)))
}

/// `words` as the value of the key at `parts`: a credential as it is typed, whatever
/// TOML would make of it; an error for one where a reference belongs.
pub(crate) fn read(parts: &[String], node: Option<Node>, words: &[String]) -> Result<toml::Value> {
    if let Some(node) = node.filter(|node| node.is_table()) {
        bail!("{} is a table{}", dotted(parts), keys_of(node, parts));
    }
    let value = match words {
        [word]
            if holds_credential(parts, node)
                && !counts_tokens(parts, word)
                && !matches!(word.as_str(), "true" | "false") =>
        {
            word.as_str().into()
        }
        _ => value(node, words)?,
    };
    if let Some(problem) = no_reference(parts, &value) {
        bail!("{problem}");
    }
    Ok(value)
}

/// Keeps others on this host from reading the file at `path`; whether they could.
fn keep_private(path: &Path) -> Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let mode = match std::fs::metadata(path) {
        Ok(file) => file.permissions().mode(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| path.display().to_string()),
    };
    if mode & 0o077 == 0 {
        return Ok(false);
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o700))
        .with_context(|| format!("Keep {} private", path.display()))?;
    Ok(true)
}

/// Sets the key at `parts` to `value`, checked first against `node`. It turns no
/// plugin on: a table it makes for one that does not run is written turned off.
pub(crate) fn set(
    path: &Path,
    parts: &[String],
    node: Option<Node>,
    value: &toml::Value,
) -> Result<Changed> {
    if let Some(node) = node {
        let key = dotted(parts);
        ensure!(!node.is_table(), "{key} is a table{}", keys_of(node, parts));
        ensure!(
            !node.is_tables(),
            "{key} is a list of tables: `vendetta config edit` changes it"
        );
        if let Some(problem) = node.problem(value) {
            bail!("{key}: {problem}");
        }
    }
    let mut changed = Changed::default();
    let credential = credential(parts, node, value);
    vendetta_base::install::config::edit(path, |text| {
        let mut after = text.to_owned();
        // `{ secret }` in place of `{ command }`: a table of one shape or the other.
        let (last, table) = parts.split_last().context("A key has a name")?;
        if let Some(shape) = config_keys::node(table).and_then(|node| node.shape_with(last)) {
            let config =
                vendetta_base::config::table(text).context("Your config does not parse")?;
            let names: Vec<&str> = table.iter().map(String::as_str).collect();
            let others = vendetta_base::settings::shared::lookup(&config, &names)
                .and_then(toml::Value::as_table)
                .into_iter()
                .flat_map(toml::Table::keys)
                .filter(|key| !shape.contains(&key.as_str()));
            for other in others {
                let mut path = table.to_vec();
                path.push(other.clone());
                after = unset_text(&after, &path)?.unwrap_or(after);
                changed.replaced.push(dotted(&path));
            }
        }
        after = set_text(&after, parts, value)?;
        if let [plugins, name, key, ..] = parts
            && plugins == "plugins"
            && key != "enabled"
            && !runs(path, text, name)
            && runs(path, &after, name)
        {
            let enabled = [plugins.clone(), name.clone(), "enabled".to_owned()];
            after = set_text(&after, &enabled, &false.into())?;
            changed.left_off = Some(name.clone());
        }
        let starts = |text: &str| {
            text.parse::<toml::Table>().is_ok_and(|config| {
                vendetta_base::settings::shared::lookup(&config, &["master", "start"]).is_some()
            })
        };
        changed.master = !starts(text) && starts(&after);
        check(path, text, &after)?;
        // Before it is written, so no one else reads it there meanwhile.
        if credential {
            changed.private = keep_private(path)?;
        }
        Ok(after)
    })?;
    Ok(changed)
}

fn keys_of(node: Node, parts: &[String]) -> String {
    let names: Vec<&str> = node.children().into_iter().map(|(name, _)| name).collect();
    if names.is_empty() {
        return format!(": set a key in it, as {}.NAME", dotted(parts));
    }
    format!("; its keys are {}", listed(&names))
}

/// Takes the key or table at `parts` out; whether it was there.
pub(crate) fn unset(path: &Path, parts: &[String]) -> Result<bool> {
    ensure!(
        parts != ["plugins"],
        "[plugins] is every plugin's settings: name one, as plugins.ntfy"
    );
    let mut found = false;
    // A key that is not there leaves the file as it is.
    if !path.exists() {
        return Ok(false);
    }
    vendetta_base::install::config::edit(path, |text| {
        let Some(after) = unset_text(text, parts)? else {
            return Ok(text.to_owned());
        };
        if let [plugins, name, ..] = parts
            && plugins == "plugins"
        {
            ensure!(
                runs(path, text, name) || !runs(path, &after, name),
                "Without {} the plugin {name} would start: turn it on with `vendetta plugin enable {name}`",
                dotted(parts)
            );
        }
        found = true;
        check(path, text, &after)?;
        Ok(after)
    })?;
    Ok(found)
}

/// Opens the config in the owner's editor on a copy, and puts the copy in place once it
/// is valid; an invalid one is opened again or left where it is.
pub(crate) fn edit(path: &Path) -> Result<bool> {
    ensure!(
        crate::interactive::allowed(),
        "Your editor opens at a terminal of yours: change one key with `vendetta config set KEY VALUE`"
    );
    let editor = ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|name| {
            vendetta_instance::var(name)
                .ok()
                .filter(|text| !text.trim().is_empty())
        })
        .or_else(|| {
            ["nano", "vim", "vi"]
                .iter()
                .find(|program| vendetta_protocol_rt::programs::on_path(program).is_ok())
                .map(|program| (*program).to_owned())
        })
        .context("Set $EDITOR to the editor to open it in")?;
    let before = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| path.display().to_string()),
    };
    // Beside the config, private as it is, and named for an editor's TOML mode.
    let folder = path.parent().context("The config has no folder")?;
    std::fs::create_dir_all(folder)?;
    let draft = tempfile::Builder::new()
        .prefix("config-draft-")
        .suffix(".toml")
        .tempfile_in(folder)?;
    std::fs::write(draft.path(), &before)?;
    loop {
        let status = vendetta_instance::command("sh")
            .arg("-c")
            .arg(format!("{editor} \"$1\""))
            .arg("sh")
            .arg(draft.path())
            .status()
            .with_context(|| format!("Run {editor}"))?;
        ensure!(
            status.success(),
            "{editor} failed; your config is unchanged"
        );
        let after = std::fs::read_to_string(draft.path())?;
        if after == before {
            return Ok(false);
        }
        let why = match check(path, &before, &after) {
            Ok(()) => {
                let mut moved = false;
                vendetta_base::install::config::edit(path, |now| {
                    moved = now != before;
                    Ok(if moved { now.to_owned() } else { after.clone() })
                })?;
                if !moved {
                    return Ok(true);
                }
                "Something else changed the config while you edited it".to_owned()
            }
            Err(error) => {
                eprintln!("{error:#}");
                if crate::plugins::install::cli::confirm("Edit it again?", false)? {
                    continue;
                }
                "Your config is unchanged".to_owned()
            }
        };
        let (_, kept) = draft.keep()?;
        bail!("{why}; your version is in {}", kept.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(key: &str, words: &[&str]) -> String {
        let parts = config_keys::parts(key).unwrap();
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        value(config_keys::node(&parts), &words)
            .unwrap()
            .to_string()
    }

    fn set_key(path: &Path, key: &str, word: &str) -> Result<Changed> {
        let (parts, node) = resolve(path, key)?;
        let value = read(&parts, node, &[word.to_owned()])?;
        set(path, &parts, node, &value)
    }

    fn unset_key(path: &Path, key: &str) -> Result<bool> {
        unset(path, &resolve(path, key)?.0)
    }

    #[test]
    fn a_word_is_read_as_its_key_takes_it() {
        assert_eq!(typed("icons", &["text"]), "\"text\"");
        assert_eq!(typed("auto_delete.enabled", &["on"]), "true");
        assert_eq!(typed("auto_delete.after", &["3d"]), "\"3d\"");
        assert_eq!(typed("tui.refresh_ms", &["500"]), "500");
        // A string key keeps a number or a boolean as its text.
        assert_eq!(typed("notifications.label", &["2"]), "\"2\"");
        assert_eq!(typed("notifications.label", &["true"]), "\"true\"");
        assert_eq!(
            typed("auto_delete.projects", &["a", "b c"]),
            "[\"a\", \"b c\"]"
        );
        assert_eq!(typed("auto_delete.projects", &["a"]), "[\"a\"]");
        assert_eq!(typed("auto_delete.projects", &["[\"a\"]"]), "[\"a\"]");
        assert_eq!(typed("plugins.mine.count", &["2"]), "2");
        assert_eq!(typed("plugins.mine.word", &["on"]), "\"on\"");
    }

    #[test]
    fn one_key_changes_and_every_other_byte_stays() {
        let text = "# mine\nicons = \"auto\" # glyphs\n\n[teams]\n# wait\nidle_after = \"2h\"\n";
        let at = |key: &str| config_keys::parts(key).unwrap();
        assert_eq!(
            set_text(text, &at("icons"), &"text".into()).unwrap(),
            text.replace("\"auto\"", "\"text\"")
        );
        assert_eq!(
            set_text(text, &at("teams.remind_after"), &"5m".into()).unwrap(),
            format!("{text}remind_after = \"5m\"\n")
        );
        let added = set_text(text, &at("plugins.ntfy.url"), &"https://n/t".into()).unwrap();
        assert_eq!(
            added,
            format!("{text}\n[plugins.ntfy]\nurl = \"https://n/t\"\n")
        );
        assert_eq!(
            unset_text(&added, &at("plugins.ntfy")).unwrap().unwrap(),
            text
        );
        assert!(
            unset_text(text, &at("teams.remind_after"))
                .unwrap()
                .is_none()
        );
        assert!(set_text(text, &at("teams"), &"x".into()).is_err());
        // A new key outside every table goes under what the file opens with.
        let text = "# About\n# this file.\n\n[teams]\nidle_after = \"2h\"\n";
        assert_eq!(
            set_text(text, &at("icons"), &"text".into()).unwrap(),
            "# About\n# this file.\n\nicons = \"text\"\n\n[teams]\nidle_after = \"2h\"\n"
        );
        assert_eq!(
            set_text("# teams\n[teams]\n", &at("icons"), &"text".into()).unwrap(),
            "icons = \"text\"\n\n# teams\n[teams]\n"
        );
    }

    #[test]
    fn taking_a_key_out_leaves_the_comments_that_are_not_its_own() {
        let at = |key: &str| config_keys::parts(key).unwrap();
        let unset = |text: &str, key: &str| unset_text(text, &at(key)).unwrap().unwrap();
        // The file's opening comment, above its first key or table.
        assert_eq!(
            unset(
                "# About.\n\n# glyphs\nicons = \"text\"\n\n[teams]\n",
                "icons"
            ),
            "# About.\n\n[teams]\n"
        );
        assert_eq!(
            unset(
                "# About.\n\n[plugins.ntfy]\n[plugins.diff]\n",
                "plugins.ntfy"
            ),
            "# About.\n\n[plugins.diff]\n"
        );
        // Another table's, commented out between two; with the last table, at the end.
        let text = "[a]\nx = 1\n\n# [b]\n# y = 2\n\n# c\n[c]\nz = 3\n\n[c.d]\nw = 4\n";
        assert_eq!(unset(text, "c"), "[a]\nx = 1\n\n# [b]\n# y = 2\n");
        assert_eq!(
            unset("[a]\n# one\n\n# two\nx = 1\ny = 2\n", "a.x"),
            "[a]\n# one\n\ny = 2\n"
        );
        assert_eq!(
            unset("[a]\n# one\n\nx = 1\n\n[b]\n", "a.x"),
            "[a]\n# one\n\n[b]\n"
        );
        // Settings commented out right above another table are not about it.
        assert_eq!(
            unset(
                "# [plugins.ntfy]\n# url = \"x\"\n[plugins.diff]\n[plugins.apps]\n",
                "plugins.diff"
            ),
            "# [plugins.ntfy]\n# url = \"x\"\n[plugins.apps]\n"
        );
        assert_eq!(
            unset("# About\n\ntui.refresh_ms = 500\nicons = \"text\"\n", "tui"),
            "# About\n\nicons = \"text\"\n"
        );
        assert_eq!(
            unset("# About\r\n\r\nicons = \"text\"\r\n[teams]\r\n", "icons"),
            "# About\r\n\r\n[teams]\r\n"
        );
        // Every comment outside the plugin's own table in the example config.
        let example = include_str!("../../config.example.toml");
        for name in ["dashboard", "diff"] {
            let after = unset(example, &format!("plugins.{name}"));
            for other in [
                "# [plugins.ntfy]",
                "# [plugins.usage]",
                "# [plugins.forges]",
            ] {
                assert_eq!(
                    after.matches(other).count(),
                    example.matches(other).count(),
                    "{name}: {other}"
                );
            }
        }
        // Every comment of the config an install starts from outlives each of its tables.
        let start = include_str!("../../integrations/config.toml");
        let opening = start.split_once("\n\n[").unwrap().0;
        for name in ["terminal-tmux", "dashboard", "apps"] {
            let after = unset(start, &format!("plugins.{name}"));
            assert!(after.starts_with(opening), "{after}");
            assert!(!after.contains(name), "{after}");
        }
    }

    #[test]
    fn a_bad_key_or_value_changes_nothing_and_says_what_fits() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        std::fs::write(&path, "icons = \"auto\"\n").unwrap();
        let refused = |key: &str, word: &str| {
            let error = set_key(&path, key, word).unwrap_err();
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "icons = \"auto\"\n"
            );
            format!("{error:#}")
        };
        assert!(refused("icons", "nerds").contains("it takes auto, nerd, or text"));
        assert!(refused("auto_delete.enabled", "maybe").contains("it takes on or off"));
        assert!(refused("auto_delete.after", "soon").contains("after"));
        assert!(refused("auto_delete.afer", "3d").contains("did you mean auto_delete.after?"));
        assert!(refused("plugins.telegram.tokn", "x").contains("plugins.telegram.token"));
        assert!(refused("plugins.telegram.token", "x").contains("env, command, or secret"));
        assert!(refused("teams", "x").contains("its keys are"));
        assert!(refused("coordinator.url", "x").contains("coordinator join"));
        assert!(!unset_key(&path, "teams.idle_after").unwrap());
        set_key(&path, "teams.idle_after", "1h").unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("idle_after = \"1h\"")
        );
        assert!(unset_key(&path, "teams.idle_after").unwrap());
    }

    #[test]
    fn a_setting_turns_no_plugin_on() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let text = || std::fs::read_to_string(&path).unwrap();
        let changed = set_key(&path, "plugins.telegram.owner_id", "7").unwrap();
        assert_eq!(changed.left_off.as_deref(), Some("telegram"));
        assert!(text().contains("enabled = false"), "{}", text());
        // Without its `enabled` the table would start it.
        assert!(unset_key(&path, "plugins.telegram.enabled").is_err());
        assert!(unset_key(&path, "plugins").is_err());
        assert!(text().contains("enabled = false"), "{}", text());
        // One that runs stays on.
        std::fs::write(&path, "[plugins.ntfy]\nurl = \"https://n/a\"\n").unwrap();
        let changed = set_key(&path, "plugins.ntfy.url", "https://n/b").unwrap();
        assert_eq!(changed.left_off, None);
        assert_eq!(text(), "[plugins.ntfy]\nurl = \"https://n/b\"\n");
    }

    #[test]
    fn a_password_or_token_is_told_from_a_reference_to_one() {
        let is = |key: &str, word: &str| {
            let parts = config_keys::parts(key).unwrap();
            credential(&parts, config_keys::node(&parts), &word.into())
        };
        assert!(is("harnesses.claude.env.ANTHROPIC_API_KEY", "sk-1"));
        assert!(is("plugins.mine.token", "abc"));
        assert!(!is("plugins.mine.token", "local://V/mine/token"));
        assert!(!is("harnesses.claude.env.LANG", "C"));
        assert!(!is("plugins.telegram.token.env", "TELEGRAM_TOKEN"));
        assert!(!is("tui.keys.actions", "a"));
        // A URL with a login no reader can take out, not a text that names one.
        assert!(is("plugins.mine.url", "https://me:p w@h.dev/o"));
        assert!(!is("plugins.mine.url", "https://me:pw@h.dev/o"));
        assert!(!is(
            "plugins.mine.note",
            "Docs at https://h.dev, ask me@h.dev"
        ));
        // Digits are a password too, kept as they are typed.
        let parts = config_keys::parts("plugins.mine.password").unwrap();
        let value = read(&parts, None, &["0x1F".to_owned()]).unwrap();
        assert_eq!(value.as_str(), Some("0x1F"));
        assert!(credential(&parts, None, &31.into()));
        // Whether there is one is not one.
        let parts = config_keys::parts("plugins.mine.auth").unwrap();
        assert!(!credential(&parts, None, &true.into()));
        let value = read(&parts, None, &["false".to_owned()]).unwrap();
        assert_eq!(value.as_bool(), Some(false));
        // How many tokens is not one.
        for key in [
            "harnesses.claude.env.CLAUDE_CODE_MAX_OUTPUT_TOKENS",
            "plugins.mine.max_tokens",
        ] {
            assert!(!is(key, "32000"), "{key}");
        }
        let parts = config_keys::parts("plugins.mine.max_tokens").unwrap();
        let value = read(&parts, None, &["4096".to_owned()]).unwrap();
        assert_eq!(value.as_integer(), Some(4096));
        // One inside a table or a list of them; a source's reference is none.
        let inside = |text: &str| {
            let config: toml::Table = text.parse().unwrap();
            credential(&[], config_keys::node::<&str>(&[]), &config.into())
        };
        assert!(inside("[[plugins.mine.accounts]]\ntoken = 'abc'\n"));
        assert!(inside("[plugins.git-proxy.hosts.h]\ntoken = 'ghp_x'\n"));
        assert!(inside("[plugins.git-proxy.hosts.h.env]\nAPI_KEY = 'x'\n"));
        assert!(inside(
            "[plugins.speech.narration.token]\nsecret = 'sk-1'\n"
        ));
        assert!(!inside(
            "[plugins.speech.narration.token]\nsecret = 'local://V/s/t'\n"
        ));
    }

    #[test]
    fn a_token_is_no_reference_and_a_file_that_holds_one_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        std::fs::write(&path, "icons = \"auto\"\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        for key in [
            "plugins.telegram.token.secret",
            "plugins.telegram.token.env",
            "plugins.speech.transcription.token.secret",
        ] {
            let error = format!("{:#}", set_key(&path, key, "123456:ABC").unwrap_err());
            assert!(error.contains("not the token itself"), "{error}");
            assert!(!error.contains("ABC"), "{error}");
        }
        let mode = || std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert!(!set_key(&path, "teams.idle_after", "1h").unwrap().private);
        assert!(set_key(&path, "plugins.nosuch.token", "sk-1").is_err());
        assert_eq!(mode(), 0o644);
        let changed = set_key(&path, "harnesses.claude.env.API_KEY", "sk-1").unwrap();
        assert!(changed.private);
        assert_eq!(mode(), 0o600);
    }

    #[test]
    fn a_token_takes_one_source_in_place_of_another() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        std::fs::write(
            &path,
            "[plugins.ntfy]\nurl = \"https://n/a\"\ntoken = { command = [\"pass\"] }\n",
        )
        .unwrap();
        let changed = set_key(&path, "plugins.ntfy.token.secret", "local://V/ntfy/token").unwrap();
        assert_eq!(changed.replaced, ["plugins.ntfy.token.command"]);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("command"), "{text}");
        assert!(text.contains("secret = \"local://V/ntfy/token\""), "{text}");
    }
}
