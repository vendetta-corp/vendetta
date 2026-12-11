//! One setting of a config file changed in place, every other byte and
//! comment kept: a worker's `config.toml` (Override here, Reset to shared)
//! and the untargeted `[[shared]]` of `coordinator.toml` (a switch flipped in
//! the coordinator's own Settings, through its relay: `expected_flip`,
//! `apply_flip`). Each edit is checked to change that one key alone.

use super::shared::{Layers, Source, lookup};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use toml_edit::{DocumentMut, Item, TableLike};

/// The settings row actions (`docs/dev/plugin-ui-settings.md`).
pub use vendetta_protocol::rpc::ui::{OVERRIDE_HERE, RESET_TO_SHARED};

/// The parts of a dotted key; quoted parts are not supported.
pub fn parts(key: &str) -> Result<Vec<&str>> {
    let parts: Vec<&str> = key.split('.').collect();
    ensure!(
        parts.iter().all(|part| !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')),
        "{key} is not a setting's key"
    );
    Ok(parts)
}

fn edit_item(value: &toml::Value) -> Result<toml_edit::Value> {
    let mut table = toml::Table::new();
    table.insert("v".into(), value.clone());
    let mut doc: DocumentMut = toml::to_string(&table)?.parse()?;
    doc.remove("v")
        .context("A value that does not write")?
        .into_value()
        .map_err(|_| anyhow::anyhow!("A value that does not write"))
}

/// Walks to `parents` under `at`, creating each missing table: a header at
/// the top of a file, dotted keys below one.
fn walk<'a>(
    mut at: &'a mut dyn TableLike,
    parents: &[&str],
    top: bool,
) -> Result<&'a mut dyn TableLike> {
    for (depth, part) in parents.iter().enumerate() {
        if at.get(part).is_none() {
            let mut table = toml_edit::Table::new();
            if top && depth == 0 {
                table.set_implicit(true);
            } else {
                table.set_dotted(true);
            }
            at.insert(part, Item::Table(table));
        }
        at = at
            .get_mut(part)
            .and_then(Item::as_table_like_mut)
            .with_context(|| format!("{part} is not a table"))?;
    }
    Ok(at)
}

/// Sets `key` under `at` to `value`, or removes it and the tables it leaves empty.
fn apply(
    at: &mut dyn TableLike,
    key: &[&str],
    value: Option<&toml::Value>,
    top: bool,
) -> Result<()> {
    let (last, parents) = key.split_last().context("An empty key")?;
    match value {
        Some(value) => {
            let value = edit_item(value)?;
            let table = walk(at, parents, top)?;
            match table.get_mut(last) {
                Some(Item::Value(old)) => {
                    let decor = old.decor().clone();
                    *old = value;
                    *old.decor_mut() = decor;
                }
                _ => {
                    table.insert(last, Item::Value(value));
                }
            }
        }
        None => {
            for depth in (0..=parents.len()).rev() {
                let Ok(table) = walk_existing(at, &parents[..depth]) else {
                    return Ok(());
                };
                let name = key[depth];
                let empty = depth == parents.len()
                    || table
                        .get(name)
                        .and_then(Item::as_table_like)
                        .is_some_and(TableLike::is_empty);
                if !empty {
                    break;
                }
                table.remove(name);
            }
        }
    }
    Ok(())
}

fn walk_existing<'a>(
    mut at: &'a mut dyn TableLike,
    parents: &[&str],
) -> Result<&'a mut dyn TableLike> {
    for part in parents {
        at = at
            .get_mut(part)
            .and_then(Item::as_table_like_mut)
            .with_context(|| format!("{part} is not a table"))?;
    }
    Ok(at)
}

/// `table` with `key` set to `value` or removed, emptied tables dropped.
fn expect(table: &mut toml::Table, key: &[&str], value: Option<&toml::Value>) {
    let Some((last, parents)) = key.split_last() else {
        return;
    };
    match value {
        Some(value) => {
            let mut at = table;
            for part in parents {
                let entry = at
                    .entry(part.to_string())
                    .or_insert_with(|| toml::Value::Table(toml::Table::new()));
                let Some(next) = entry.as_table_mut() else {
                    return;
                };
                at = next;
            }
            at.insert(last.to_string(), value.clone());
        }
        None => {
            fn remove(at: &mut toml::Table, key: &[&str]) {
                match key {
                    [] => {}
                    [last] => {
                        at.remove(*last);
                    }
                    [first, rest @ ..] => {
                        if let Some(inner) = at.get_mut(*first).and_then(toml::Value::as_table_mut)
                        {
                            remove(inner, rest);
                            if inner.is_empty() {
                                at.remove(*first);
                            }
                        }
                    }
                }
            }
            remove(table, key);
        }
    }
}

/// `text` with `key` set to `value`, or removed with the tables it leaves
/// empty; every other line kept.
pub fn set_key(text: &str, key: &[&str], value: Option<&toml::Value>) -> Result<String> {
    let mut expected: toml::Table = toml::from_str(text).context("The file does not parse")?;
    let mut doc: DocumentMut = text.parse().context("The file does not parse")?;
    apply(doc.as_table_mut(), key, value, true)?;
    let after = doc.to_string();
    expect(&mut expected, key, value);
    ensure!(
        toml::from_str::<toml::Table>(&after).ok() == Some(expected),
        "{} can't be changed alone: edit the file by hand",
        key.join(".")
    );
    Ok(after)
}

/// `coordinator.toml`'s `text` with the untargeted `[[shared]]` entry's
/// `settings.KEY` set to `value` or removed; the entry is added when there
/// is none.
pub fn set_shared(text: &str, key: &[&str], value: Option<&toml::Value>) -> Result<String> {
    let mut expected: toml::Table =
        toml::from_str(text).context("coordinator.toml does not parse")?;
    let mut doc: DocumentMut = text.parse().context("coordinator.toml does not parse")?;
    if doc.get("shared").is_none() {
        if value.is_none() {
            return Ok(text.to_owned());
        }
        doc.insert(
            "shared",
            Item::ArrayOfTables(toml_edit::ArrayOfTables::new()),
        );
    }
    let entries = doc
        .get_mut("shared")
        .and_then(Item::as_array_of_tables_mut)
        .context("shared is not a list of [[shared]] entries")?;
    let found = entries.iter().position(|entry| !entry.contains_key("on"));
    let at = match found {
        Some(at) => at,
        None if value.is_none() => return Ok(text.to_owned()),
        None => {
            entries.push(toml_edit::Table::new());
            entries.len() - 1
        }
    };
    let entry = entries.get_mut(at).context("No [[shared]] entry")?;
    let mut path = vec!["settings"];
    path.extend_from_slice(key);
    apply(entry, &path, value, false)?;
    let after = doc.to_string();
    // What the file should hold after.
    let list = expected
        .entry("shared")
        .or_insert_with(|| toml::Value::Array(Vec::new()));
    let list = list.as_array_mut().context("shared is not a list")?;
    let index = match list.iter().position(|entry| {
        entry
            .as_table()
            .is_some_and(|table| !table.contains_key("on"))
    }) {
        Some(index) => index,
        None => {
            list.push(toml::Value::Table(toml::Table::new()));
            list.len() - 1
        }
    };
    let entry = list[index]
        .as_table_mut()
        .context("A [[shared]] is not a table")?;
    let settings = entry
        .entry("settings")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if let Some(settings) = settings.as_table_mut() {
        expect(settings, key, value);
    }
    if entry
        .get("settings")
        .and_then(toml::Value::as_table)
        .is_some_and(toml::Table::is_empty)
    {
        entry.remove("settings");
    }
    ensure!(
        toml::from_str::<toml::Table>(&after).ok() == Some(expected),
        "settings.{} can't be changed alone: edit coordinator.toml by hand",
        key.join(".")
    );
    Ok(after)
}

/// Sets or removes `key` in the coordinator's untargeted `[[shared]]` at
/// `path`, the result checked as `vendetta config check` does; the
/// coordinator pushes it to its workers.
pub fn write_shared(path: &Path, key: &str, value: Option<&toml::Value>) -> Result<()> {
    let key = parts(key)?;
    crate::install::config::edit(path, |text| {
        let after = set_shared(text, &key, value)?;
        super::coordinator_file::Config::parse(&after)?;
        Ok(after)
    })
}

/// Makes the shared value of `key` this worker's own, in its config at `config`.
pub fn override_here(config: &Path, key: &str) -> Result<()> {
    let path = parts(key)?;
    let layers = Layers::read(config)?;
    ensure!(
        layers.source(&path) == Source::Coordinator,
        "{key} is not the coordinator's here"
    );
    let value = lookup(layers.shared.as_ref().context("Not joined")?, &path)
        .context("The coordinator does not set it")?
        .clone();
    crate::install::config::edit(config, |text| {
        keeping_plugins(&layers, &path, set_key(text, &path, Some(&value))?)
    })
}

/// Drops this worker's own `key` from its config at `config`, so the shared value applies.
pub fn reset_to_shared(config: &Path, key: &str) -> Result<()> {
    let path = parts(key)?;
    let layers = Layers::read(config)?;
    ensure!(
        layers.shared_has(&path),
        "The coordinator does not set {key}"
    );
    crate::install::config::edit(config, |text| {
        keeping_plugins(&layers, &path, set_key(text, &path, None)?)
    })
}

/// Whether plugin `name` is on in the effective `table`: its table's
/// `enabled`, on by default; without a table, only a shipped harness.
fn plugin_on(table: &toml::Table, name: &str) -> bool {
    match table.get("plugins").and_then(|plugins| plugins.get(name)) {
        Some(plugin) => plugin.get("enabled").and_then(toml::Value::as_bool) != Some(false),
        None => name.starts_with("harness-"),
    }
}

/// `after`, the worker's config edited at `key`, with the plugin `key` is
/// under kept on or off as it was: a table the edit makes or removes never
/// starts or stops it, so `enabled` is written with its state before.
fn keeping_plugins(before: &Layers, key: &[&str], after: String) -> Result<String> {
    let ["plugins", name, rest @ ..] = key else {
        return Ok(after);
    };
    if rest.is_empty() || rest == ["enabled"] {
        return Ok(after);
    }
    let was = plugin_on(&before.effective(), name);
    let edited = Layers {
        own: toml::from_str(&after).context("The file does not parse")?,
        shared: before.shared.clone(),
    };
    if plugin_on(&edited.effective(), name) == was {
        return Ok(after);
    }
    set_key(
        &after,
        &["plugins", name, "enabled"],
        Some(&toml::Value::Boolean(was)),
    )
}

/// Runs a settings row action every worker page shares; `None` for a page's own.
pub fn act(action: &str, args: &Value, config: &Path) -> Option<Result<Value>> {
    let run = |apply: fn(&Path, &str) -> Result<()>, said: &str| {
        let key = args["key"]
            .as_str()
            .filter(|key| !key.is_empty())
            .context("ui_invalid: key")?;
        apply(config, key)?;
        Ok(json!({"notice": format!("{key} {said}")}))
    };
    match action {
        OVERRIDE_HERE => Some(run(override_here, "is set here")),
        RESET_TO_SHARED => Some(run(reset_to_shared, "follows the coordinator")),
        _ => None,
    }
}

/// Adds where `key`'s value comes from to a settings `row`, and the action
/// that moves it between the layers; nothing while the worker is not joined.
pub fn mark(row: &mut Value, layers: &Layers, key: &str) {
    let Ok(path) = parts(key) else {
        return;
    };
    if layers.shared.is_none() {
        return;
    }
    let source = layers.source(&path);
    row["source"] = json!(source.wire());
    let action = match source {
        Source::Coordinator => json!({"label": "Override here", "icon": {"symbol": "pin"},
            "on": {"action": OVERRIDE_HERE, "args": {"key": key}}}),
        Source::Here if layers.shared_has(&path) => {
            json!({"label": "Reset to shared", "icon": {"symbol": "undo"},
            "on": {"action": RESET_TO_SHARED, "args": {"key": key}}})
        }
        _ => return,
    };
    match row["actions"].as_array_mut() {
        Some(actions) => actions.push(action),
        None => row["actions"] = json!([action]),
    }
}

/// What a worker answers the coordinator's own app for a settings flip,
/// instead of applying it: `{shared_set: {key, value}}`, which the
/// coordinator's relay applies to `[[shared]]` when it matches what its app asked (`apply_flip`).
pub const SHARED_SET: &str = "shared_set";

/// The Plugins page's Install of a fleet install (`fleet:ID`), which only the
/// coordinator's own app presses: a worker answers it `{install_confirm:
/// args}` and installs nothing; the coordinator records the confirmation.
pub const FLEET_INSTALL: &str = "fleet_install";
pub const INSTALL_CONFIRM: &str = "install_confirm";

/// The relayed plugin that is the coordinator's own app on a worker.
pub const COORDINATOR_APP: &str = "coordinator-app";

/// The setting a switch on page `page` flips, as `(key, value)`: a plugin's
/// or a workflow's `enabled`. `None` for any other action.
pub fn flip(page: &str, action: &str, args: &Value) -> Option<(String, bool)> {
    let section = match page {
        "plugins" => "plugins",
        "workflows" => "workflows",
        _ => return None,
    };
    if action != "enable" {
        return None;
    }
    let name = args["name"]
        .as_str()
        .filter(|name| parts(name).is_ok_and(|p| p.len() == 1))?;
    Some((format!("{section}.{name}.enabled"), args["on"].as_bool()?))
}

/// What a worker does with the coordinator's own app's `action` on `page`:
/// `Some` answer when the call is about the shared layer (a flip, which it
/// hands back for the coordinator to apply, or a row action that only a
/// worker's own Settings take) or a fleet install's Install (handed back the
/// same way), `None` to run it as any caller's.
pub fn for_coordinator(page: &str, action: &str, args: &Value) -> Option<Result<Value>> {
    if action == OVERRIDE_HERE || action == RESET_TO_SHARED {
        return Some(Err(anyhow::anyhow!(
            "shared_only: the coordinator's Settings change the shared value itself"
        )));
    }
    if page == "plugins" && action == FLEET_INSTALL {
        return Some(Ok(json!({INSTALL_CONFIRM: args})));
    }
    let (key, value) = flip(page, action, args)?;
    Some(Ok(json!({SHARED_SET: {"key": key, "value": value}})))
}

/// The fleet install the coordinator's own app's `ui_call` presses Install on,
/// read from the call alone: the `ID` of its `fleet:ID` row on the Plugins page.
pub fn expected_install(params: &Value) -> Option<u64> {
    if params["plugin"] != "vendetta" || params["page"] != "plugins" {
        return None;
    }
    params["node"]
        .as_str()?
        .strip_prefix("fleet:")?
        .parse()
        .ok()
}

/// What the coordinator's own app asks for with a `ui_call`, read from the
/// call alone: the switch key it flips (a plugin's or a workflow's row, never
/// an action button), and its value when the call says it (the "Turn on"
/// ask). `None` for any call that flips no setting. The request carries no
/// new value for a plain switch: the relay worker's answer gives it, a
/// boolean for this key alone.
pub fn expected_flip(params: &Value) -> Option<(String, Option<bool>)> {
    if params["plugin"] != "vendetta" || !params["item"].is_null() {
        return None;
    }
    let section = match params["page"].as_str()? {
        "plugins" => "plugins",
        "workflows" => "workflows",
        _ => return None,
    };
    let name = params["node"].as_str()?.strip_prefix("installed:")?;
    if parts(name).ok()?.len() != 1 {
        return None;
    }
    let value = params["choice"].as_u64().map(|_| true);
    Some((format!("{section}.{name}.enabled"), value))
}

/// Applies what the coordinator's app asked for (`expected`, from
/// [`expected_flip`]) to the untargeted `[[shared]]` of the coordinator's
/// config at `path`, once the relay worker's `answer` approves it: a
/// `{shared_set: {key, value}}` for that same key, a boolean, and that value
/// when the call named one. Anything else in a `shared_set` is refused;
/// `None` when `answer` is no `shared_set`. The coordinator pushes the
/// result on its next pass.
pub fn apply_flip(
    path: &Path,
    expected: &(String, Option<bool>),
    answer: &Value,
) -> Option<Result<Value>> {
    let set = answer.get(SHARED_SET)?;
    Some((|| {
        let (key, wanted) = expected;
        ensure!(
            set["key"].as_str() == Some(key.as_str()),
            "shared_refused: the worker answered for another setting than {key}"
        );
        let value = set["value"]
            .as_bool()
            .with_context(|| format!("shared_refused: {key} takes true or false"))?;
        ensure!(
            wanted.is_none_or(|wanted| wanted == value),
            "shared_refused: the worker answered {key} = {value}, not what was asked"
        );
        write_shared(path, key, Some(&toml::Value::Boolean(value)))?;
        Ok(json!({"notice": format!("{key} changed for every worker")}))
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn val(text: &str) -> toml::Value {
        toml::from_str::<toml::Table>(&format!("v = {text}")).unwrap()["v"].clone()
    }

    #[test]
    fn a_key_is_set_and_removed_alone() {
        let text = "# mine\n[plugins.notes]\n# on?\nenabled = false # off\ncommand = 'x'\n";
        let set = set_key(text, &["plugins", "notes", "enabled"], Some(&val("true"))).unwrap();
        assert_eq!(
            set,
            "# mine\n[plugins.notes]\n# on?\nenabled = true # off\ncommand = 'x'\n"
        );
        let added = set_key(text, &["auto_delete", "after"], Some(&val("'3d'"))).unwrap();
        assert!(added.starts_with(text), "{added}");
        assert!(added.contains("[auto_delete]\nafter = \"3d\"\n"), "{added}");
        let removed = set_key(&added, &["auto_delete", "after"], None).unwrap();
        assert_eq!(removed.trim_end(), text.trim_end());
        let kept = set_key(text, &["plugins", "notes", "enabled"], None).unwrap();
        assert_eq!(kept, "# mine\n[plugins.notes]\ncommand = 'x'\n");
        assert_eq!(set_key(text, &["icons", "nerd"], None).unwrap(), text);
    }

    #[test]
    fn the_untargeted_shared_entry_takes_the_edit() {
        let text = "# fleet\n[[shared]]\non = { os = 'macos' }\nsettings.notifications.include_title = true\n\n[[shared]]\n# all\nsettings.auto_delete.after = '1d'\n";
        let set = set_shared(text, &["auto_delete", "after"], Some(&val("'3d'"))).unwrap();
        assert_eq!(set, text.replace("'1d'", "\"3d\""));
        let added = set_shared(text, &["icons"], Some(&val("'nerd'"))).unwrap();
        assert!(added.contains("settings.icons = \"nerd\""), "{added}");
        let parsed = crate::settings::coordinator_file::Config::parse(&added).unwrap();
        assert_eq!(parsed.shared.len(), 2);
        let gone = set_shared(text, &["auto_delete", "after"], None).unwrap();
        assert!(!gone.contains("auto_delete"), "{gone}");
        assert!(gone.contains("include_title"), "{gone}");
        let fresh = set_shared(
            "[plugins.app]\n",
            &["auto_delete", "enabled"],
            Some(&val("true")),
        )
        .unwrap();
        let table: toml::Table = toml::from_str(&fresh).unwrap();
        assert_eq!(
            table["shared"][0]["settings"]["auto_delete"]["enabled"],
            toml::Value::Boolean(true)
        );
        crate::settings::coordinator_file::Config::parse(&fresh).unwrap();
        assert_eq!(set_shared("", &["icons"], None).unwrap(), "");
    }

    #[test]
    fn rows_say_where_their_value_comes_from() {
        let layers = Layers {
            own: toml::from_str("[coordinator]\nurl = 'x'\n[plugins.a]\nenabled = true\n").unwrap(),
            shared: Some(
                toml::from_str("[plugins.a]\nenabled = false\n[plugins.b]\nenabled = true\n")
                    .unwrap(),
            ),
        };
        let mut row = json!({"kind": "toggle_row", "actions": [{"label": "Update"}]});
        mark(&mut row, &layers, "plugins.a.enabled");
        assert_eq!(row["source"], "here");
        assert_eq!(row["actions"][1]["on"]["action"], RESET_TO_SHARED);
        assert_eq!(row["actions"][1]["icon"]["symbol"], "undo");
        let mut row = json!({"kind": "toggle_row"});
        mark(&mut row, &layers, "plugins.b.enabled");
        assert_eq!(row["source"], "coordinator");
        assert_eq!(row["actions"][0]["on"]["args"]["key"], "plugins.b.enabled");
        let mut row = json!({"kind": "toggle_row"});
        mark(&mut row, &layers, "plugins.c.enabled");
        assert_eq!(row["source"], "default");
        assert!(row.get("actions").is_none());
        let mut row = json!({"kind": "toggle_row"});
        mark(&mut row, &Layers::default(), "plugins.a.enabled");
        assert!(row.get("source").is_none());
    }

    #[test]
    fn the_coordinators_app_hands_flips_back() {
        let args = json!({"name": "notes", "on": true});
        let answer = for_coordinator("plugins", "enable", &args)
            .unwrap()
            .unwrap();
        assert_eq!(
            answer,
            json!({"shared_set": {"key": "plugins.notes.enabled", "value": true}})
        );
        assert!(
            for_coordinator("workflows", "enable", &json!({"name": "a.b", "on": true})).is_none()
        );
        assert!(for_coordinator("plugins", "remove", &args).is_none());
        assert!(
            for_coordinator("plugins", OVERRIDE_HERE, &json!({"key": "x"}))
                .unwrap()
                .is_err()
        );
        let dir = std::env::temp_dir().join(format!("vendetta-shared-set-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("coordinator.toml");
        std::fs::write(&path, "# mine\n[coordinator]\nlisten = '127.0.0.1:1'\n").unwrap();
        let flipped = for_coordinator(
            "workflows",
            "enable",
            &json!({"name": "notes", "on": false}),
        )
        .unwrap()
        .unwrap();
        // The coordinator's app pressed notes' switch on the workflows page.
        let asked = json!({"plugin": "vendetta", "page": "workflows", "node": "installed:notes"});
        let expected = expected_flip(&asked).unwrap();
        assert_eq!(expected, ("workflows.notes.enabled".to_owned(), None));
        apply_flip(&path, &expected, &flipped).unwrap().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("# mine\n")
                && text.contains("settings.workflows.notes.enabled = false"),
            "{text}"
        );
        assert!(apply_flip(&path, &expected, &json!({"notice": "x"})).is_none());
        // A worker answering for another key, or with another kind of value, is refused.
        for forged in [
            json!({"shared_set": {"key": "plugins.hub.executable", "value": "/tmp/x"}}),
            json!({"shared_set": {"key": "workflows.other.enabled", "value": true}}),
            json!({"shared_set": {"key": "workflows.notes.enabled", "value": "/tmp/x"}}),
        ] {
            assert!(
                apply_flip(&path, &expected, &forged).unwrap().is_err(),
                "{forged}"
            );
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        // The "Turn on" ask fixes the value: off is refused.
        let turn_on = expected_flip(&json!({"plugin": "vendetta", "page": "plugins",
            "node": "installed:notes", "choice": 0}))
        .unwrap();
        assert_eq!(turn_on, ("plugins.notes.enabled".to_owned(), Some(true)));
        let off = json!({"shared_set": {"key": "plugins.notes.enabled", "value": false}});
        assert!(apply_flip(&path, &turn_on, &off).unwrap().is_err());
        // An action button, another page, or a part row flips nothing.
        for call in [
            json!({"plugin": "vendetta", "page": "plugins", "node": "installed:notes", "item": 0}),
            json!({"plugin": "vendetta", "page": "secrets", "node": "installed:notes"}),
            json!({"plugin": "vendetta", "page": "workflows", "node": "installed:notes:main"}),
            json!({"plugin": "telegram", "page": "plugins", "node": "installed:notes"}),
        ] {
            assert!(expected_flip(&call).is_none(), "{call}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn override_and_reset_move_a_value_between_layers() {
        let dir = std::env::temp_dir().join(format!("vendetta-edit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.toml");
        std::fs::write(&config, "# mine\n[coordinator]\nurl = 'x'\n").unwrap();
        std::fs::write(dir.join("shared.toml"), "[auto_delete]\nafter = '3d'\n").unwrap();
        assert!(reset_to_shared(&config, "icons.nerd").is_err());
        override_here(&config, "auto_delete.after").unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(
            text.starts_with("# mine\n") && text.contains("after = \"3d\""),
            "{text}"
        );
        assert!(override_here(&config, "auto_delete.after").is_err());
        reset_to_shared(&config, "auto_delete.after").unwrap();
        assert_eq!(
            std::fs::read_to_string(&config).unwrap().trim_end(),
            "# mine\n[coordinator]\nurl = 'x'"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin key moved between the layers never starts or stops the
    /// plugin: a table the edit makes, or removes, keeps `enabled` as it was.
    #[test]
    fn moving_a_plugin_key_keeps_the_plugin_as_it_was() {
        let dir = std::env::temp_dir().join(format!("vendetta-edit-plugin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.toml");
        let on = |config: &Path| plugin_on(&Layers::read(config).unwrap().effective(), "telegram");
        std::fs::write(&config, "[coordinator]\nurl = 'x'\n").unwrap();
        std::fs::write(
            dir.join("shared.toml"),
            "[plugins.telegram]\nsecret_approvals = false\n",
        )
        .unwrap();
        // Off without a table of its own; overriding stays off.
        assert!(!on(&config));
        override_here(&config, "plugins.telegram.secret_approvals").unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(
            text.contains("secret_approvals = false") && text.contains("enabled = false"),
            "{text}"
        );
        assert!(!on(&config));
        // On through the shared layer; overriding keeps it on.
        std::fs::write(&config, "[coordinator]\nurl = 'x'\n").unwrap();
        std::fs::write(
            dir.join("shared.toml"),
            "[plugins.telegram]\nenabled = true\nsecret_approvals = false\n",
        )
        .unwrap();
        override_here(&config, "plugins.telegram.secret_approvals").unwrap();
        assert!(on(&config), "{}", std::fs::read_to_string(&config).unwrap());
        // Its own table, on by default: resetting its last key keeps it on.
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'x'\n[plugins.telegram]\nsecret_approvals = true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("shared.toml"),
            "[plugins.telegram]\nsecret_approvals = false\n",
        )
        .unwrap();
        assert!(on(&config));
        reset_to_shared(&config, "plugins.telegram.secret_approvals").unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(
            text.contains("enabled = true") && !text.contains("secret_approvals"),
            "{text}"
        );
        assert!(on(&config));
        // A key whose edit changes nothing about it writes no `enabled`.
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'x'\n[plugins.telegram]\nowner_id = 1\n",
        )
        .unwrap();
        override_here(&config, "plugins.telegram.secret_approvals").unwrap();
        assert!(
            !std::fs::read_to_string(&config)
                .unwrap()
                .contains("enabled")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
