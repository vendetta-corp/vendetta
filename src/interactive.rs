//! Settings and plugins picked and changed at a terminal: `vendetta config` and
//! `vendetta plugin` with nothing after them, and the value a command asks for.

use crate::config_keys::{self, Node, dotted};
use crate::plugins::switch;
use crate::worker::{config_edit, config_reload};
use anyhow::{Context, Result, bail, ensure};
use inquire::{InquireError, Password, PasswordDisplayMode, Select, Text, validator::Validation};
use std::path::Path;
use vendetta_base::project_identity::without_login;
use vendetta_base::settings::shared::{Layers, lookup};

/// The settings people change day to day, by what they do. The rest of `config.toml` is
/// the host's own.
const EVERYDAY: [(&str, &str); 15] = [
    ("Default agent", "harnesses.default"),
    (
        "Continue after a usage limit resets",
        "harnesses.resume_after_limit",
    ),
    (
        "Restart idle agents on a new version",
        "harnesses.restart_stale_when_idle",
    ),
    ("Where new agents open", "launch.terminal"),
    ("Delete stopped conversations", "auto_delete.enabled"),
    ("Delete them after", "auto_delete.after"),
    ("Projects never deleted from", "auto_delete.skip_projects"),
    (
        "Alerts show the conversation's title",
        "notifications.include_title",
    ),
    (
        "Alerts show the start of the reply",
        "notifications.include_reply",
    ),
    ("This host's name in alerts", "notifications.label"),
    ("Remind a manager of its team after", "teams.remind_after"),
    ("Tell a manager a member is idle after", "teams.idle_after"),
    (
        "Your name, as other people see it",
        "instances.display_name",
    ),
    ("Icons", "icons"),
    (
        "What every sandbox agent reads first",
        "sandboxes.instructions",
    ),
];

/// Whether someone is at this terminal to answer: not a pipe, and not an agent whose
/// shell has a terminal of its own, told by the worker or, without one, by its program.
pub(crate) fn allowed() -> bool {
    use std::io::{IsTerminal, stderr, stdin, stdout};
    // A question is drawn on stderr.
    if !stdin().is_terminal() || !stdout().is_terminal() || !stderr().is_terminal() {
        return false;
    }
    if agent_runs(std::process::id()) {
        return false;
    }
    let agent = vendetta_protocol_rt::socket_path()
        .and_then(|socket| vendetta_protocol_rt::Client::connect(&socket, "cli"))
        .and_then(|worker| worker.call("agent_key", serde_json::json!({})));
    agent.is_err()
}

/// Whether `pid` is, or is run by, a program Vendetta knows as an agent's.
pub(crate) fn agent_runs(pid: u32) -> bool {
    let mut plugins: Vec<String> = vendetta_plugins::shipped_with_settings()
        .map(str::to_owned)
        .collect();
    if let Ok(config) = vendetta_base::config::Config::load(None) {
        plugins.extend(vendetta_plugins::harness_plugin_names(&config.plugins));
    }
    let agents: Vec<&str> = plugins
        .iter()
        .filter_map(|name| name.strip_prefix("harness-"))
        .collect();
    let is = |word: &str| {
        Path::new(word)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| agents.contains(&name))
    };
    crate::control::methods::ancestors(pid)
        .into_iter()
        .any(|(pid, (_, name))| {
            // By its own name, or as the script a runtime such as node runs.
            let runtime = vendetta_protocol::Runtime::of(&name).is_some();
            is(&name)
                || vendetta_protocol_rt::process::command_line(pid).is_some_and(|line| {
                    line.split(|byte| *byte == 0)
                        .take(if runtime { 2 } else { 1 })
                        .any(|word| std::str::from_utf8(word).is_ok_and(is))
                })
        })
}

/// A prompt's answer; none once the owner leaves it (Esc, Ctrl+C).
fn answer<T>(result: Result<T, InquireError>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(InquireError::OperationCanceled | InquireError::OperationInterrupted) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// This terminal's width.
fn columns() -> usize {
    rustix::termios::tcgetwinsize(std::io::stdout())
        .map(|size| usize::from(size.ws_col))
        .ok()
        .filter(|columns| *columns > 20)
        .unwrap_or(80)
}

/// `text` on one line of `width`.
fn cut(text: &str, width: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if text.width() <= width {
        return text.to_owned();
    }
    let mut used = 1;
    let kept: String = text
        .chars()
        .take_while(|letter| {
            used += letter.width().unwrap_or(0);
            used <= width
        })
        .collect();
    format!("{}…", kept.trim_end())
}

/// `text` on lines no wider than `width`, broken between words.
fn wrapped(text: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let line = lines.last_mut().expect("There is always a line");
        if !line.is_empty() && line.width() + 1 + word.width() > width {
            lines.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines.join("\n")
}

/// A list to pick from, starting at `cursor`; the place of the one picked.
fn pick(title: &str, rows: Vec<String>, cursor: usize, help: &str) -> Result<Option<usize>> {
    let width = columns() - 3;
    let rows: Vec<String> = rows.iter().map(|row| cut(row, width)).collect();
    let help = &wrapped(help, width);
    let cursor = cursor.min(rows.len().saturating_sub(1));
    let picked = answer(
        Select::new(title, rows)
            .with_starting_cursor(cursor)
            .with_page_size(20)
            .with_help_message(help)
            .raw_prompt(),
    )?;
    Ok(picked.map(|row| row.index))
}

/// A value in the words a person uses: `on` for true, a list's entries with commas.
fn shown(value: &toml::Value) -> String {
    match value {
        toml::Value::Boolean(true) => "on".to_owned(),
        toml::Value::Boolean(false) => "off".to_owned(),
        toml::Value::String(text) => text.clone(),
        toml::Value::Array(items) => items.iter().map(shown).collect::<Vec<_>>().join(", "),
        value => value.to_string(),
    }
}

/// `value` of the key at `parts` in the same words: a command as a shell takes it, and
/// nothing of a password or token, or of a URL's login.
fn said(parts: &[String], node: Option<Node>, value: &toml::Value) -> String {
    if config_edit::credential(parts, node, value) {
        return "set, hidden".to_owned();
    }
    without_login(&match value {
        toml::Value::Array(words) if command_line(parts) => {
            let words: Vec<String> = words.iter().map(shown).collect();
            shlex::try_join(words.iter().map(String::as_str)).unwrap_or_else(|_| shown(value))
        }
        value => shown(value),
    })
}

/// Whether `value` of the key at `parts` is never shown whole: a password or token, or a
/// URL with its login.
fn hidden(parts: &[String], node: Option<Node>, value: &toml::Value) -> bool {
    let text = value.to_string();
    config_edit::credential(parts, node, value) || without_login(&text) != text
}

/// Whether the key at `parts` is a program and its arguments, or arguments alone.
fn command_line(parts: &[String]) -> bool {
    let argv = ["command", "args", "arguments"];
    parts
        .last()
        .is_some_and(|last| argv.contains(&last.as_str()))
        || ["launch.window", "plugins.tailscale.tailscale"].contains(&dotted(parts).as_str())
}

/// `value` as it is typed again: in a person's words, or as TOML writes it where those
/// would read as something else (an entry with a comma, a string `true`).
fn typed(parts: &[String], node: Option<Node>, value: &toml::Value) -> String {
    let text = said(parts, node, value);
    let same = words(parts, node, Some(value), &text)
        .and_then(|words| config_edit::value(node, &words))
        .is_ok_and(|read| read == *value);
    if same { text } else { value.to_string() }
}

/// `text`, typed for the key at `parts`, which is `now`, as `vendetta config set` takes it:
/// a command as a shell splits it, any other list at its commas or as TOML writes one.
fn words(
    parts: &[String],
    node: Option<Node>,
    now: Option<&toml::Value>,
    text: &str,
) -> Result<Vec<String>> {
    let list = match node {
        Some(node) => node.takes("array"),
        None => now.is_some_and(toml::Value::is_array),
    };
    if !list {
        return match (node, now) {
            (None, Some(now)) => Ok(vec![alike(now, text)?.to_string()]),
            _ => Ok(vec![text.to_owned()]),
        };
    }
    // A pattern that goes on after its brackets (`[a-z]+`) is an entry; `[a, b]` is a list
    // short of its quotes.
    let opened = text.trim_start().strip_prefix('[');
    let words: Vec<String> = match (toml_value(text), opened) {
        (Some(toml::Value::Array(_)), _) => vec![text.to_owned()],
        (_, Some(rest))
            if rest.trim_start().starts_with(['"', '\''])
                || (text.trim() != "["
                    && rest
                        .find(']')
                        .is_none_or(|end| rest[end + 1..].trim().is_empty())) =>
        {
            bail!("Write a list as [\"a\", \"b\"], or its entries alone")
        }
        _ if command_line(parts) => shlex::split(text).context("A quote is left open")?,
        _ => {
            let entries = text.split(',').map(|word| word.trim().to_owned());
            entries.filter(|word| !word.is_empty()).collect()
        }
    };
    let (None, Some(toml::Value::Array(entries))) = (node, now) else {
        return Ok(words);
    };
    if let Some(list) = toml_value(text).filter(toml::Value::is_array) {
        return Ok(vec![list.to_string()]);
    }
    // Entries that are all of one type stay of it.
    let first = entries.first().filter(|first| {
        let mut entries = entries.iter();
        entries.all(|entry| entry.type_str() == first.type_str())
    });
    let read = words.iter().map(|word| match first {
        Some(first) => alike(first, word),
        None => config_edit::value(None, std::slice::from_ref(word)),
    });
    let list = toml::Value::Array(read.collect::<Result<_>>()?);
    Ok(vec![list.to_string()])
}

/// `text` as TOML reads a value.
fn toml_value(text: &str) -> Option<toml::Value> {
    let table = toml::from_str::<toml::Table>(&format!("v = {text}"));
    table.ok()?.remove("v")
}

/// `text` as a value of the type of `now`, for a key without a schema to say its type.
fn alike(now: &toml::Value, text: &str) -> Result<toml::Value> {
    let read = match text {
        "on" | "yes" if now.is_bool() => Some(true.into()),
        "off" | "no" if now.is_bool() => Some(false.into()),
        // As it is typed, but for one that is in quotes.
        _ if now.is_str() => toml_value(text)
            .filter(toml::Value::is_str)
            .or_else(|| Some(text.into())),
        _ => {
            let number = |value: &toml::Value| value.is_integer() || value.is_float();
            toml_value(text)
                .filter(|read| read.type_str() == now.type_str() || (number(read) && number(now)))
        }
    };
    read.with_context(|| {
        let kind = match now {
            toml::Value::Boolean(_) => "on or off",
            toml::Value::Integer(_) | toml::Value::Float(_) => "a number",
            toml::Value::Datetime(_) => "a date",
            toml::Value::Table(_) => "a table, as in { a = 1 }",
            _ => "a list, as in [1, 2]",
        };
        format!("It takes {kind}")
    })
}

/// `node`'s default in the same words.
fn default_shown(node: Option<Node>) -> String {
    node.and_then(Node::default)
        .and_then(|text| toml_value(&text))
        .map(|value| shown(&value))
        .unwrap_or_default()
}

/// Asks for the value of the key at `parts`, which is `current` now, as `vendetta config
/// set` takes it; none to leave it as it is.
fn value(
    parts: &[String],
    node: Option<Node>,
    current: Option<&toml::Value>,
) -> Result<Option<Vec<String>>> {
    let key = &dotted(parts);
    // On or off, or a count of tokens, under a name like a password's is asked for as any other.
    let plain = current
        .is_some_and(|value| !value.is_str() && !config_edit::credential(parts, node, value));
    if config_edit::holds_credential(parts, node) && !plain {
        ensure!(
            current.is_none_or(toml::Value::is_str),
            "{key} is no text: `vendetta config edit` changes it"
        );
        let help = match current {
            Some(_) => "One is set: Enter keeps it",
            None => "It is not shown as you type",
        };
        let text = answer(
            Password::new(&format!("{key}:"))
                .without_confirmation()
                .with_display_mode(PasswordDisplayMode::Masked)
                .with_help_message(help)
                .prompt(),
        )?;
        return Ok(text.filter(|text| !text.is_empty()).map(|text| vec![text]));
    }
    // One with a password, token or login inside is not offered again.
    let hidden = current.is_some_and(|value| hidden(parts, node, value));
    let help = match hidden {
        true => "One is set: Enter keeps it.".to_owned(),
        false => node.map_or("Esc leaves it as it is.".to_owned(), Node::description),
    };
    let now = match current {
        _ if hidden => String::new(),
        Some(value) => typed(parts, node, value),
        None => default_shown(node),
    };
    let mut choices: Vec<String> = match (key.as_str(), node) {
        ("harnesses.default", _) => here("harness-"),
        ("launch.terminal", _) => here("terminal-"),
        (_, Some(node)) if node.takes("boolean") => vec!["on".into(), "off".into()],
        (_, None) if current.is_some_and(toml::Value::is_bool) => vec!["on".into(), "off".into()],
        (_, Some(node)) => node.choices().into_iter().map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    if !choices.is_empty() {
        if !now.is_empty() && !choices.contains(&now) {
            choices.push(now.clone());
        }
        let cursor = choices
            .iter()
            .position(|choice| *choice == now)
            .unwrap_or(0);
        // With no default to fall back to, no value is a choice too, and the one there is.
        let unset = default_shown(node).is_empty() && !config_edit::enables(parts);
        let mut rows = choices.clone();
        if unset {
            rows.insert(0, "not set".to_owned());
        }
        let cursor = match now.is_empty() {
            true => 0,
            false => cursor + usize::from(unset),
        };
        let Some(at) = pick(key, rows, cursor, &help)? else {
            return Ok(None);
        };
        return match at.checked_sub(usize::from(unset)) {
            Some(at) => words(parts, node, current, &choices[at]).map(Some),
            None => Ok(Some(vec![String::new()])),
        };
    }
    let list = node.map_or(current.is_some_and(toml::Value::is_array), |node| {
        node.takes("array")
    });
    let help = match (list, command_line(parts)) {
        (true, true) => format!("{help} Quote what has spaces."),
        (true, false) => format!("{help} Separate them with commas."),
        _ => help,
    };
    let help = wrapped(&help, columns() - 3);
    let (at, was) = (parts.to_vec(), current.cloned());
    let text = answer(
        Text::new(&format!("{key}:"))
            .with_initial_value(&now)
            .with_help_message(&help)
            .with_validator(move |text: &str| {
                let read = words(&at, node, was.as_ref(), text)
                    .and_then(|words| config_edit::value(node, &words));
                let problem = match read {
                    // Nothing typed takes the key out.
                    _ if text.is_empty() => None,
                    Ok(value) => node.and_then(|node| node.problem(&value)),
                    Err(error) => Some(error.to_string()),
                };
                Ok(match problem {
                    Some(problem) => Validation::Invalid(problem.into()),
                    None => Validation::Valid,
                })
            })
            .prompt(),
    )?;
    let text = match text {
        Some(text) if text.is_empty() && !list => {
            return Ok((!hidden).then(|| vec![text]));
        }
        text => text.filter(|text| !(hidden && text.is_empty())),
    };
    text.map(|text| words(parts, node, current, &text))
        .transpose()
}

/// The plugins of a kind that are on here, their kind taken off: `claude`, `codex`.
fn here(kind: &str) -> Vec<String> {
    switch::rows(&vendetta_base::config::default_path())
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.on)
        .filter_map(|row| row.name.strip_prefix(kind).map(str::to_owned))
        .collect()
}

/// What became of a key the owner was asked for.
pub(crate) enum Answer {
    /// They left the question.
    Left,
    /// It has the value it had.
    Same,
    /// It is taken out, or its plugin turned on or off, and that was said.
    Done,
    Set(config_edit::Changed),
}

/// Asks for the key at `parts` and sets it, or takes it out when nothing is typed.
pub(crate) fn setting(path: &Path, parts: &[String]) -> Result<Answer> {
    let mut parts = parts.to_vec();
    let mut node = config_keys::node(&parts);
    let layers = Layers::read(path)?;
    let effective = layers.effective();
    // A token comes from one of a few places: which, then where there.
    while let Some(table) = node.filter(|node| node.is_table()) {
        let kinds = table.children();
        if kinds.is_empty() {
            bail!(
                "{} takes keys you name: `vendetta config edit`",
                dotted(&parts)
            );
        }
        let rows = kinds
            .iter()
            .map(|(name, node)| format!("{name:10} {}", node.description()))
            .collect();
        let Some(at) = pick(&dotted(&parts), rows, kinds.len() - 1, "Esc goes back")? else {
            return Ok(Answer::Left);
        };
        parts.push(kinds[at].0.to_owned());
        node = Some(kinds[at].1);
    }
    let names: Vec<&str> = parts.iter().map(String::as_str).collect();
    // A plugin's is whether it is on, which its table alone does not say.
    let on = match config_edit::enables(&parts) {
        true => {
            let rows = switch::rows(path)?;
            let on = rows.iter().any(|row| row.name == parts[1] && row.on);
            Some(toml::Value::from(on))
        }
        false => None,
    };
    let current = on.as_ref().or_else(|| lookup(&effective, &names));
    loop {
        let Some(words) = value(&parts, node, current)? else {
            return Ok(Answer::Left);
        };
        if config_edit::enables(&parts) {
            // An agent's plugin that is off for want of its program may turn on with it.
            if Some(config_edit::value(node, &words)?) == on {
                return Ok(Answer::Same);
            }
            switch::set(&parts[1], &words, path)?;
            return Ok(Answer::Done);
        }
        // Nothing typed is no value, but for a list, where it is an empty one.
        if words == [""] {
            let empty = current.is_none_or(|current| current.as_str() == Some(""));
            if empty {
                return Ok(Answer::Same);
            }
            if !config_edit::unset(path, &parts)? {
                println!("{} is set by the coordinator, not here", dotted(&parts));
                return Ok(Answer::Done);
            }
            println!("{} is unset", dotted(&parts));
            config_reload::applied(path, &parts);
            return Ok(Answer::Done);
        }
        let set = config_edit::read(&parts, node, &words).and_then(|value| {
            // The value it has stays where it is set: its default, or the coordinator's.
            let same = match current {
                Some(current) => *current == value,
                None => shown(&value) == default_shown(node),
            };
            Ok(match same {
                true => Answer::Same,
                false => Answer::Set(config_edit::set(path, &parts, node, &value)?),
            })
        });
        match set {
            Ok(answer) => {
                if matches!(answer, Answer::Set(_)) {
                    config_reload::applied(path, &parts);
                }
                return Ok(answer);
            }
            // What only the whole file shows: said, and asked again.
            Err(error) => eprintln!("{error:#}"),
        }
    }
}

/// [`setting`], and what it changed beside, where the plugin is seen to be on or off.
pub(crate) fn setting_shown(path: &Path, parts: &[String]) -> Result<()> {
    if let Answer::Set(changed) = setting(path, parts)? {
        config_reload::say(&config_edit::Changed {
            left_off: None,
            ..changed
        });
    }
    Ok(())
}

/// `vendetta config` at a terminal: the everyday settings.
pub(crate) fn everyday(path: &Path) -> Result<()> {
    let mut cursor = 0;
    loop {
        let effective = Layers::read(path)?.effective();
        let mut rows: Vec<String> = EVERYDAY
            .iter()
            .map(|(label, key)| {
                let parts = config_keys::parts(key).unwrap_or_default();
                let names: Vec<&str> = parts.iter().map(String::as_str).collect();
                let node = config_keys::node(&parts);
                let now = lookup(&effective, &names)
                    .map_or_else(|| default_shown(node), |value| said(&parts, node, value));
                let now = now.lines().next().unwrap_or_default();
                format!("{label:40}{now}").trim_end().to_owned()
            })
            .collect();
        rows.push("Plugins…".to_owned());
        rows.push("Host settings: open config.toml in your editor…".to_owned());
        let Some(at) = pick(
            "Settings",
            rows,
            cursor,
            "Enter changes one, type to filter, Esc leaves",
        )?
        else {
            return Ok(());
        };
        cursor = at;
        match EVERYDAY.get(at) {
            Some((_, key)) => {
                setting_shown(path, &config_keys::parts(key)?)?;
            }
            None if at == EVERYDAY.len() => plugins(path)?,
            None => {
                config_reload::command(Some(path.to_owned()), Some(config_reload::Command::Edit))
                    .unwrap_or_else(|error| eprintln!("{error:#}"))
            }
        }
    }
}

/// `vendetta plugin` at a terminal: turn plugins on and off, and set them up.
pub(crate) fn plugins(path: &Path) -> Result<()> {
    let mut cursor = 0;
    loop {
        let rows = switch::rows(path)?;
        let width = rows.iter().map(|row| row.name.len()).max().unwrap_or(0);
        let lines = rows
            .iter()
            .map(|row| {
                let state = match (row.on, row.installed) {
                    (false, false) => "not installed",
                    // `off: no codex`: the column has no room for the rest.
                    _ => row
                        .state
                        .strip_suffix(" on your PATH")
                        .unwrap_or(&row.state),
                };
                format!("{:width$}  {state:16}  {}", row.name, row.summary)
            })
            .collect();
        let Some(at) = pick(
            "Plugins",
            lines,
            cursor,
            "Enter opens one, type to filter, Esc goes back",
        )?
        else {
            return Ok(());
        };
        cursor = at;
        if let Err(error) = plugin(path, &rows[at]) {
            eprintln!("{error:#}");
        }
    }
}

/// One plugin: on or off, and its settings.
fn plugin(path: &Path, row: &switch::Row) -> Result<()> {
    let name = &row.name;
    let table = ["plugins".to_owned(), name.clone()];
    let mut cursor = 0;
    loop {
        let on = switch::rows(path)?
            .iter()
            .any(|row| row.name == *name && row.on);
        let effective = Layers::read(path)?.effective();
        // Its own keys that hold one value; the rest are in the file.
        let keys: Vec<(&str, Node)> = config_keys::node(&table)
            .filter(|_| vendetta_plugins::shipped_manifest(name).is_some())
            .map(Node::children)
            .unwrap_or_default()
            .into_iter()
            .filter(|(key, node)| {
                !["enabled", "command", "source", "commit"].contains(key)
                    && !node.is_tables()
                    && (!node.is_table() || node.is_source())
            })
            .collect();
        let mut rows = vec![if on { "Turn it off" } else { "Turn it on" }.to_owned()];
        rows.extend(keys.iter().map(|(key, node)| {
            let parts = [&table[..], &[(*key).to_owned()]].concat();
            let now = match lookup(&effective, &["plugins", name, key]) {
                Some(toml::Value::Table(source)) => {
                    source.keys().cloned().collect::<Vec<_>>().join(", ")
                }
                Some(value) => said(&parts, Some(*node), value),
                None => default_shown(Some(*node)),
            };
            format!("{key:24}{now}").trim_end().to_owned()
        }));
        let Some(at) = pick(name, rows, cursor, "Esc goes back")? else {
            return Ok(());
        };
        cursor = at;
        let done = match at.checked_sub(1) {
            None if on => switch::disable(name, path),
            None => switch::enable(name, path),
            Some(at) => {
                let mut parts = table.to_vec();
                parts.push(keys[at].0.to_owned());
                setting_shown(path, &parts)
            }
        };
        if let Err(error) = done {
            eprintln!("{error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyday_settings_are_keys_the_config_takes() {
        for (label, key) in EVERYDAY {
            let node = config_keys::node(&config_keys::parts(key).unwrap()).expect(label);
            assert!(!node.is_table() && !node.is_tables(), "{key}");
            assert!(!node.description().is_empty(), "{key}");
        }
    }

    #[test]
    fn rows_and_help_fit_the_terminal() {
        assert_eq!(cut("abc", 3), "abc");
        assert_eq!(cut("ab cdef", 4), "ab…");
        assert_eq!(cut("日本語", 4), "日…");
        assert_eq!(wrapped("one two three", 8), "one two\nthree");
        assert_eq!(wrapped("", 8), "");
    }

    #[test]
    fn a_typed_list_splits_at_commas_and_a_command_as_a_shell_splits_it() {
        let read = |key: &str, text: &str| {
            let parts = config_keys::parts(key).unwrap();
            words(&parts, config_keys::node(&parts), None, text)
        };
        let (list, command) = ("auto_delete.projects", "plugins.telegram.token.command");
        assert_eq!(read(list, "a, b c,").unwrap(), ["a", "b c"]);
        assert_eq!(
            read(command, "pass show 'my bot'").unwrap(),
            ["pass", "show", "my bot"]
        );
        assert!(read(command, "pass 'open").is_err());
        assert_eq!(read(command, "[\"a\"]").unwrap(), ["[\"a\"]"]);
        assert!(read(list, "[\"a\"").is_err());
        // A pattern is an entry.
        assert_eq!(read(list, "[a-z]+-tmp, b").unwrap(), ["[a-z]+-tmp", "b"]);
        assert_eq!(read(list, "[").unwrap(), ["["]);
        for short in ["[shop, web]", "[shop", "[shop]", "['a', b]"] {
            assert!(read(list, short).is_err(), "{short}");
        }
    }

    #[test]
    fn a_key_without_a_schema_keeps_its_type() {
        let parts = config_keys::parts("plugins.mine.key").unwrap();
        let read = |now: &str, text: &str| {
            let now = toml_value(now).unwrap();
            words(&parts, None, Some(&now), text)
                .and_then(|words| config_edit::value(None, &words))
                .map(|value| value.to_string())
                .ok()
        };
        let is = |now: &str, text: &str, after: &str| {
            assert_eq!(read(now, text).as_deref(), Some(after), "{now} to {text}");
        };
        is("true", "off", "false");
        is("false", "on", "true");
        is("'a'", "true", "\"true\"");
        is("'a'", "3", "\"3\"");
        is("'a'", "\"b\"", "\"b\"");
        is("3", "4", "4");
        is("3", "1.5", "1.5");
        is("[1, 2]", "1.5", "[1.5]");
        is("['a', 'b']", "a, 2", "[\"a\", \"2\"]");
        is("['a', 'b']", "a", "[\"a\"]");
        is("['a', 'b']", "", "[]");
        is("['a', 'b']", "[\"c, d\"]", "[\"c, d\"]");
        is("[1]", "2, 3", "[2, 3]");
        is("{ a = 1 }", "{ a = 2 }", "{ a = 2 }");
        for (now, text) in [
            ("true", "maybe"),
            ("3", "three"),
            ("{ a = 1 }", "{ a = 1"),
            ("['a']", "[\"a\""),
            ("[1]", "a"),
        ] {
            assert_eq!(read(now, text), None, "{now} to {text}");
        }
    }

    #[test]
    fn a_value_offered_again_reads_as_itself() {
        let again = |key: &str, value: &str| {
            let parts = config_keys::parts(key).unwrap();
            let node = config_keys::node(&parts);
            let value = toml_value(value).unwrap();
            let text = typed(&parts, node, &value);
            let words = words(&parts, node, Some(&value), &text).unwrap();
            assert_eq!(
                config_edit::value(node, &words).unwrap(),
                value,
                "{key}: {text}"
            );
            text
        };
        assert_eq!(again("auto_delete.projects", "['a', 'b c']"), "a, b c");
        assert_eq!(again("auto_delete.projects", "['a{1,2}']"), "[\"a{1,2}\"]");
        assert_eq!(
            again("plugins.tailscale.tailscale", "['sudo', 'tailscale']"),
            "sudo tailscale"
        );
        assert_eq!(again("auto_delete.enabled", "true"), "on");
        // A key with no schema: a plugin's that Vendetta does not ship.
        assert_eq!(again("plugins.mine.verbose", "true"), "on");
        assert_eq!(again("plugins.mine.word", "'true'"), "true");
        assert_eq!(again("plugins.mine.count", "3"), "3");
        assert_eq!(again("plugins.mine.names", "['a', 'b']"), "a, b");
        assert_eq!(again("plugins.mine.names", "['a']"), "a");
    }

    #[test]
    fn a_urls_login_is_neither_said_nor_offered_again() {
        let parts = config_keys::parts("plugins.notes.source").unwrap();
        let node = config_keys::node(&parts);
        let written = toml::Value::from("https://me:pw@h.dev/o/notes");
        assert_eq!(said(&parts, node, &written), "https://h.dev/o/notes");
        assert!(hidden(&parts, node, &written));
        assert!(!hidden(&parts, node, &"git@h.dev:o/notes".into()));
        let spaced = toml::Value::from("https://me:p w@h.dev/o/notes");
        assert_eq!(said(&parts, node, &spaced), "set, hidden");
    }

    #[test]
    fn values_read_as_a_person_says_them() {
        assert_eq!(shown(&true.into()), "on");
        assert_eq!(
            shown(&toml::Value::Array(vec!["a".into(), "b".into()])),
            "a, b"
        );
        let node = |key: &str| config_keys::node(&config_keys::parts(key).unwrap());
        let row = |key: &str, value: toml::Value| {
            said(&config_keys::parts(key).unwrap(), node(key), &value)
        };
        let argv = vec!["pass".into(), "show it".into()];
        assert_eq!(
            row("plugins.telegram.token.command", toml::Value::Array(argv)),
            "pass 'show it'"
        );
        // A token where its place belongs.
        for key in ["plugins.telegram.token", "plugins.telegram.token.secret"] {
            assert_eq!(row(key, "tk_1".into()), "set, hidden", "{key}");
        }
        assert_eq!(default_shown(node("auto_delete.after")), "72h");
        assert_eq!(default_shown(node("auto_delete.enabled")), "off");
    }
}
