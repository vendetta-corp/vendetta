//! `vendetta migrate [--dry-run] [--coordinator]`: moves configs and stored
//! state onto this install's names. The worker and the coordinator run it at
//! start, before their config is parsed, and `install.sh` runs it too; each
//! step is checked before it acts, so a second run changes nothing.
//!
//! Sandboxes (2026-12): machine → sandbox, box → host, terminal hosts →
//! terminals.
//!
//! - Configs (this worker's, each person's, and `coordinator.toml` with
//!   `--coordinator`): `[machines]` → `[sandboxes]`, `[machines.boxes.X]` →
//!   `[hosts.X]`, `[people] machines` → `sandboxes`, `[launch] terminal`
//!   (an argv) → `window` and then `[launch] host` → `terminal`,
//!   `[plugins.host-tmux|kitty]` → `[plugins.terminal-tmux|kitty]`, and
//!   shortcut names `host-tmux:`/`host-kitty:` → `terminal-…:`. Every other
//!   byte stays; the old file is kept as `PATH.before-sandboxes`.
//! - State, the owner's and each person's: `machines/` → `sandboxes/`
//!   (`boxes.json` → `hosts.json`, a project's `box` → `host`), a person's
//!   `targets/machines/` → `targets/sandboxes/`, and in the stores the
//!   `machine` fields, target ids `machine:NAME`, history servers
//!   `vendetta-machine:NAME`, and paths into `machines/`.
//! - Git: `refs/remotes/machine/*` → `refs/remotes/sandbox/*` in each sandbox
//!   project's repository.
//! - Sandboxes: `image.json` keeps the old image's tag, which is never this
//!   install's, so the update the worker starts after an install recreates
//!   each sandbox onto the new image, paths, and environment; its cleanup
//!   removes the old `vendetta-machine` images.
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

/// Kept once a run finished, so a start runs the whole of it only once.
const MARKER: &str = "migrate/sandboxes-v1";
const LOG: &str = "migrate/migrate.log";
/// Inside a sandbox, that its own records and Claude's folders moved too.
const SANDBOX_MARKER: &str = "migrate/sandbox-paths-v1";
/// The suffix of a config's copy from before.
const BACKUP: &str = "before-sandboxes";
/// Stores larger than this are left alone.
const MAX_STORE: u64 = 32 * 1024 * 1024;

/// What a run did, or would do.
#[derive(Default)]
pub struct Report {
    pub lines: Vec<String>,
    /// Whether anything changed, or would.
    pub changed: bool,
}

impl Report {
    fn say(&mut self, line: String) {
        self.lines.push(line);
    }

    fn change(&mut self, line: String) {
        self.changed = true;
        self.lines.push(line);
    }
}

// Configs.

/// The table a header line names, its dotted parts unquoted, and whether it
/// is an array of tables; `None` for any other line.
fn header(line: &str) -> Option<(Vec<String>, bool)> {
    let body = line.trim();
    let (inner, array) = match body.strip_prefix("[[") {
        Some(rest) => (rest.split_once("]]")?.0, true),
        None => (body.strip_prefix('[')?.split_once(']')?.0, false),
    };
    let after = body.split_once(if array { "]]" } else { "]" })?.1.trim();
    if !(after.is_empty() || after.starts_with('#')) {
        return None;
    }
    Some((split_dotted(inner)?, array))
}

/// `a."b.c".d` as its parts.
fn split_dotted(text: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (part, after) = if let Some(quoted) = rest.strip_prefix('"') {
            let end = quoted.find('"')?;
            (quoted[..end].to_owned(), &quoted[end + 1..])
        } else if let Some(quoted) = rest.strip_prefix('\'') {
            let end = quoted.find('\'')?;
            (quoted[..end].to_owned(), &quoted[end + 1..])
        } else {
            let end = rest.find('.').unwrap_or(rest.len());
            (rest[..end].trim().to_owned(), &rest[end..])
        };
        parts.push(part);
        rest = after.trim_start();
        match rest.strip_prefix('.') {
            Some(next) => rest = next.trim_start(),
            None if rest.is_empty() => {}
            None => return None,
        }
    }
    Some(parts)
}

/// A table's new path, for one this change renames.
fn renamed_table(path: &[String]) -> Option<Vec<String>> {
    let parts: Vec<&str> = path.iter().map(String::as_str).collect();
    let new: Vec<String> = match parts.as_slice() {
        ["machines", "boxes", rest @ ..] => std::iter::once("hosts")
            .chain(rest.iter().copied())
            .map(str::to_owned)
            .collect(),
        ["machines", rest @ ..] => std::iter::once("sandboxes")
            .chain(rest.iter().copied())
            .map(str::to_owned)
            .collect(),
        ["plugins", plugin, rest @ ..] if terminal_plugin(plugin).is_some() => {
            ["plugins".to_owned(), terminal_plugin(plugin)?]
                .into_iter()
                .chain(rest.iter().map(|part| (*part).to_owned()))
                .collect()
        }
        _ => return None,
    };
    Some(new)
}

/// `terminal-tmux` for `host-tmux`, `terminal-kitty` for `host-kitty`.
fn terminal_plugin(name: &str) -> Option<String> {
    matches!(name, "host-tmux" | "host-kitty").then(|| name.replacen("host-", "terminal-", 1))
}

/// A shortcut's action name moved off the terminal hosts' old names.
fn renamed_action(name: &str) -> Option<String> {
    ["host-tmux:", "host-kitty:"]
        .iter()
        .find(|prefix| name.starts_with(*prefix))
        .map(|_| name.replacen("host-", "terminal-", 1))
}

/// A header for `path`, its parts quoted only when they must be.
fn write_header(path: &[String], array: bool) -> String {
    let parts: Vec<String> = path
        .iter()
        .map(|part| {
            if !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                part.clone()
            } else {
                format!("{:?}", part)
            }
        })
        .collect();
    if array {
        format!("[[{}]]", parts.join("."))
    } else {
        format!("[{}]", parts.join("."))
    }
}

/// The key a `key = value` line starts with, and where it ends.
fn line_key(line: &str) -> Option<(&str, usize)> {
    let start = line.len() - line.trim_start().len();
    let rest = &line[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(rest.len());
    let key = &rest[..end];
    (!key.is_empty() && rest[end..].trim_start().starts_with('=')).then_some((key, start))
}

/// What the value after `key =` on `line` starts with.
fn value_start(line: &str) -> char {
    line.split_once('=')
        .map(|(_, value)| value.trim_start().chars().next().unwrap_or(' '))
        .unwrap_or(' ')
}

/// The same moves on a parsed config, to check the text's against.
fn renamed_value(mut table: toml::Table) -> Result<toml::Table> {
    if let Some(machines) = table.remove("machines") {
        let toml::Value::Table(mut machines) = machines else {
            bail!("machines is not a table");
        };
        if let Some(boxes) = machines.remove("boxes") {
            if table.contains_key("hosts") {
                bail!("It has both [hosts] and [machines.boxes]");
            }
            table.insert("hosts".into(), boxes);
        }
        if table.contains_key("sandboxes") {
            bail!("It has both [sandboxes] and [machines]");
        }
        table.insert("sandboxes".into(), machines.into());
    }
    if let Some(toml::Value::Table(people)) = table.get_mut("people")
        && let Some(count) = people.remove("machines")
    {
        people.insert("sandboxes".into(), count);
    }
    if let Some(toml::Value::Table(launch)) = table.get_mut("launch") {
        if launch.get("terminal").is_some_and(toml::Value::is_array)
            && let Some(argv) = launch.remove("terminal")
        {
            launch.insert("window".into(), argv);
        }
        if let Some(host) = launch.remove("host") {
            launch.insert("terminal".into(), host);
        }
    }
    if let Some(toml::Value::Table(plugins)) = table.get_mut("plugins") {
        for old in ["host-tmux", "host-kitty"] {
            if let Some(plugin) = plugins.remove(old) {
                let new = terminal_plugin(old).unwrap_or_default();
                if plugins.contains_key(&new) {
                    bail!("It has both [plugins.{old}] and [plugins.{new}]");
                }
                plugins.insert(new, plugin);
            }
        }
    }
    fn actions(value: &mut toml::Value) {
        match value {
            toml::Value::String(text) => {
                if let Some(new) = renamed_action(text) {
                    *text = new;
                }
            }
            toml::Value::Array(items) => items.iter_mut().for_each(actions),
            toml::Value::Table(table) => {
                let keys: Vec<String> = table.keys().cloned().collect();
                for key in keys {
                    let Some(mut item) = table.remove(&key) else {
                        continue;
                    };
                    actions(&mut item);
                    table.insert(renamed_action(&key).unwrap_or(key), item);
                }
            }
            _ => {}
        }
    }
    let mut value = toml::Value::Table(table);
    actions(&mut value);
    let toml::Value::Table(table) = value else {
        unreachable!()
    };
    Ok(table)
}

/// One config's text on the new names; `None` when it needs nothing. Only
/// the renamed headers, keys, and names change, and the result must parse to
/// the same moves made on the parsed file, else it is left for the owner.
pub fn migrate_config_text(text: &str) -> Result<Option<(String, Vec<String>)>> {
    let before: toml::Table = toml::from_str(text).context("It does not parse")?;
    let expected = renamed_value(before.clone())?;
    if expected == before {
        return Ok(None);
    }
    let mut out = String::with_capacity(text.len() + 64);
    let mut notes = Vec::new();
    let mut table: Vec<String> = Vec::new();
    let mut note = |line: String| {
        if !notes.contains(&line) {
            notes.push(line);
        }
    };
    // Inside a multi-line string, a line is the string's.
    let mut open: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches('\n');
        let inside = open.is_some();
        for quotes in ["\"\"\"", "'''"] {
            if open.is_none_or(|open| open == quotes) && body.matches(quotes).count() % 2 == 1 {
                open = if open.is_some() { None } else { Some(quotes) };
            }
        }
        if inside {
            out.push_str(line);
            continue;
        }
        if let Some((path, array)) = header(body) {
            table = path.clone();
            if let Some(new) = renamed_table(&path) {
                let old = write_header(&path, array);
                let new = write_header(&new, array);
                let at = body.find('[').unwrap_or(0);
                let end = at
                    + body[at..].find(if array { "]]" } else { "]" }).unwrap_or(0)
                    + if array { 2 } else { 1 };
                out.push_str(&body[..at]);
                out.push_str(&new);
                out.push_str(&body[end..]);
                out.push_str(&line[body.len()..]);
                note(format!("{old} → {new}"));
                continue;
            }
        } else if let Some((key, start)) = line_key(body) {
            let rename = match (table.as_slice(), key) {
                ([launch], "terminal") if launch == "launch" && value_start(body) == '[' => {
                    Some("window")
                }
                ([launch], "host") if launch == "launch" => Some("terminal"),
                ([people], "machines") if people == "people" => Some("sandboxes"),
                _ => None,
            };
            if let Some(new) = rename {
                note(format!("[{}] {key} → {new}", table.join(".")));
                out.push_str(&line[..start]);
                out.push_str(new);
                out.push_str(&line[start + key.len()..]);
                continue;
            }
        }
        // Shortcut names, as keys or values.
        let mut changed = line.to_owned();
        for old in ["host-tmux:", "host-kitty:"] {
            for quote in ['"', '\''] {
                let from = format!("{quote}{old}");
                if changed.contains(&from) {
                    let to = format!("{quote}{}", old.replacen("host-", "terminal-", 1));
                    changed = changed.replace(&from, &to);
                    note(format!("shortcut names {old} → terminal-…:"));
                }
            }
        }
        out.push_str(&changed);
    }
    let after: toml::Table = toml::from_str(&out).context("The result does not parse")?;
    if after != expected {
        bail!("Its old names are written in a form this does not move: migrate it by hand");
    }
    Ok(Some((out, notes)))
}

/// Writes `path` whole through a temporary file beside it, its mode kept,
/// after a copy of what it held (`PATH.before-sandboxes`, once).
fn write_config(path: &Path, text: &str) -> Result<()> {
    let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
    let backup = PathBuf::from(format!("{}.{BACKUP}", path.display()));
    if !backup.exists() {
        std::fs::copy(path, &backup)?;
        std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(0o600))?;
    }
    write_whole(path, text.as_bytes(), mode)
}

fn write_whole(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let temporary = PathBuf::from(format!("{}.migrate-tmp", path.display()));
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)?;
    file.write_all(bytes)?;
    drop(file);
    std::fs::rename(&temporary, path)?;
    Ok(())
}

fn config(path: &Path, what: &str, dry_run: bool, report: &mut Report) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    match migrate_config_text(&text) {
        Ok(None) => report.say(format!("{what} ({}): nothing to change", path.display())),
        Ok(Some((after, notes))) => {
            let verb = if dry_run { "would change" } else { "changed" };
            report.change(format!(
                "{what} ({}): {verb}: {}",
                path.display(),
                notes.join("; ")
            ));
            if !dry_run && let Err(error) = write_config(path, &after) {
                report.say(format!("{what} ({}): FAILED: {error:#}", path.display()));
            }
        }
        Err(error) => report.say(format!(
            "{what} ({}): LEFT AS IS: {error:#}",
            path.display()
        )),
    }
}

// State.

/// `old` → `new` in `parent`, or the rest of `old` moved into `new` when both
/// are there (something wrote the old folder again).
fn move_folder(parent: &Path, old: &str, new: &str, dry_run: bool, report: &mut Report) {
    let (from, to) = (parent.join(old), parent.join(new));
    if !from.is_dir() {
        return;
    }
    let verb = if dry_run { "would move" } else { "moved" };
    if !to.exists() {
        report.change(format!("{verb} {} → {new}", from.display()));
        if !dry_run && let Err(error) = std::fs::rename(&from, &to) {
            report.say(format!("{}: FAILED: {error}", from.display()));
        }
        return;
    }
    for entry in std::fs::read_dir(&from).into_iter().flatten().flatten() {
        let target = to.join(entry.file_name());
        if target.exists() {
            report.say(format!(
                "{}: LEFT AS IS: {} is there too",
                entry.path().display(),
                target.display()
            ));
            continue;
        }
        report.change(format!(
            "{verb} {} → {}",
            entry.path().display(),
            target.display()
        ));
        if !dry_run && let Err(error) = std::fs::rename(entry.path(), &target) {
            report.say(format!("{}: FAILED: {error}", entry.path().display()));
        }
    }
    if !dry_run {
        let _ = std::fs::remove_dir(&from);
    }
}

/// Rewrites stored strings and keys onto the new names.
struct Rewrite {
    /// Path prefixes into the old folders, and what they become.
    paths: Vec<(String, String)>,
    /// Whether `box` keys become `host` (a project's or a schedule's).
    boxes: bool,
}

impl Rewrite {
    fn string(&self, text: &str) -> Option<String> {
        let id = regex_lite_id(text);
        let mut out = id.unwrap_or_else(|| text.to_owned());
        if let Some(rest) = out.strip_prefix("vendetta-machine:") {
            out = format!("vendetta-sandbox:{rest}");
        }
        if out == "waiting_machine" {
            out = "waiting_place".into();
        }
        for (old, new) in &self.paths {
            if out.contains(old.as_str()) {
                out = out.replace(old.as_str(), new);
            }
        }
        (out != text).then_some(out)
    }

    fn key(&self, key: &str) -> String {
        match key {
            "machine" => "sandbox".into(),
            "machines" => "sandboxes".into(),
            "box" if self.boxes => "host".into(),
            "boxes" if self.boxes => "hosts".into(),
            _ => self.string(key).unwrap_or_else(|| key.to_owned()),
        }
    }

    fn value(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                if let Some(new) = self.string(text) {
                    *text = new;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.value(item)),
            Value::Object(map) => {
                let old = std::mem::take(map);
                for (key, mut item) in old {
                    self.value(&mut item);
                    map.insert(self.key(&key), item);
                }
            }
            _ => {}
        }
    }
}

/// A target id on the new names: `machine:NAME` → `sandbox:NAME`, also
/// under `instance:P/` and `worker:ID/`. Key tags (`vendetta:machine:v1`)
/// never match: their parts are length-prefixed.
fn regex_lite_id(text: &str) -> Option<String> {
    let mut rest = text;
    let mut prefix = String::new();
    for wrapper in ["worker:", "instance:"] {
        if let Some(after) = rest.strip_prefix(wrapper)
            && let Some((name, inner)) = after.split_once('/')
        {
            prefix.push_str(wrapper);
            prefix.push_str(name);
            prefix.push('/');
            rest = inner;
        }
    }
    rest.strip_prefix("machine:")
        .map(|name| format!("{prefix}sandbox:{name}"))
}

/// Rewrites one JSON store in place when anything in it changes.
fn store(path: &Path, rewrite: &Rewrite, dry_run: bool, report: &mut Report) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if !meta.is_file() || meta.len() > MAX_STORE {
        return;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    let before = value.clone();
    rewrite.value(&mut value);
    if value == before {
        return;
    }
    let verb = if dry_run { "would rewrite" } else { "rewrote" };
    report.change(format!("{verb} {}", path.display()));
    if dry_run {
        return;
    }
    let pretty = bytes.windows(3).any(|w| w == b"\n  ");
    let mut text = if pretty {
        serde_json::to_vec_pretty(&value)
    } else {
        serde_json::to_vec(&value)
    }
    .unwrap_or_default();
    if bytes.ends_with(b"\n") {
        text.push(b'\n');
    }
    if let Err(error) = write_whole(path, &text, meta.permissions().mode() & 0o777) {
        report.say(format!("{}: FAILED: {error:#}", path.display()));
    }
}

/// The JSON files in `dir`, and below it when `deep`; a `lifecycle`
/// folder's requests, JSON with no extension, too.
fn json_files(dir: &Path, deep: bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && deep {
                folders.push(path);
            } else if kind.is_file()
                && (path.extension().is_some_and(|ext| ext == "json")
                    || folder.file_name().is_some_and(|name| name == "lifecycle"))
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The folders of a worker's state whose stores name sandboxes.
const STORES: [&str; 5] = [
    "coordinator",
    "notifications",
    "schedules",
    "history",
    "conversation-launches",
];

/// One worker's state: the owner's, or a person's (`person_root` its folder).
/// `extra`: more path prefixes its stores may hold, a sandbox's host folder.
fn state(
    state: &Path,
    person_root: Option<&Path>,
    extra: &[(String, String)],
    dry_run: bool,
    report: &mut Report,
) {
    move_folder(state, "machines", "sandboxes", dry_run, report);
    move_folder(state, "machine-photos", "sandbox-photos", dry_run, report);
    let folder = if dry_run && !state.join("sandboxes").is_dir() {
        state.join("machines")
    } else {
        state.join("sandboxes")
    };
    if folder.join("boxes.json").is_file() && !folder.join("hosts.json").exists() {
        let verb = if dry_run { "would move" } else { "moved" };
        report.change(format!(
            "{verb} {} → hosts.json",
            folder.join("boxes.json").display()
        ));
        if !dry_run {
            let _ = std::fs::rename(folder.join("boxes.json"), folder.join("hosts.json"));
        }
    }
    let mut paths = vec![(
        format!("{}/machines/", state.display()),
        format!("{}/sandboxes/", state.display()),
    )];
    paths.extend_from_slice(extra);
    if let Some(root) = person_root {
        move_folder(
            &root.join("targets"),
            "machines",
            "sandboxes",
            dry_run,
            report,
        );
        paths.push((
            format!("{}/targets/machines/", root.display()),
            format!("{}/targets/sandboxes/", root.display()),
        ));
    }
    let plain = Rewrite {
        paths: paths.clone(),
        boxes: false,
    };
    let boxes = Rewrite { paths, boxes: true };
    // The image's tag stays: it is never this install's, so the update
    // after an install recreates every sandbox.
    for path in json_files(&folder, false) {
        if path.file_name().is_some_and(|name| name == "image.json") {
            continue;
        }
        store(&path, &boxes, dry_run, report);
    }
    for path in json_files(state, false) {
        store(&path, &plain, dry_run, report);
    }
    for name in STORES {
        let rewrite = if name == "schedules" { &boxes } else { &plain };
        for path in json_files(&state.join(name), true) {
            store(&path, rewrite, dry_run, report);
        }
    }
    git_refs(&folder, dry_run, report);
}

/// Each sandbox project's repository: `refs/remotes/machine/*` →
/// `refs/remotes/sandbox/*`.
fn git_refs(folder: &Path, dry_run: bool, report: &mut Report) {
    let Ok(bytes) = std::fs::read(folder.join("projects.json")) else {
        return;
    };
    let Ok(projects) = serde_json::from_slice::<serde_json::Map<String, Value>>(&bytes) else {
        return;
    };
    for (name, project) in projects {
        let Some(repo) = project["repo"].as_str() else {
            continue;
        };
        let repo = Path::new(repo);
        if !repo.is_dir() {
            continue;
        }
        let Ok(listed) = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args([
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/remotes/machine/",
            ])
            .output()
        else {
            continue;
        };
        let refs: Vec<(String, String)> = String::from_utf8_lossy(&listed.stdout)
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(name, id)| (name.to_owned(), id.to_owned()))
            .collect();
        if refs.is_empty() {
            continue;
        }
        let verb = if dry_run { "would move" } else { "moved" };
        report.change(format!(
            "{name}: {verb} {} refs/remotes/machine/* → refs/remotes/sandbox/* in {}",
            refs.len(),
            repo.display()
        ));
        if dry_run {
            continue;
        }
        let mut script = String::new();
        for (old, id) in &refs {
            let new = old.replacen("refs/remotes/machine/", "refs/remotes/sandbox/", 1);
            script.push_str(&format!("update {new} {id}\ndelete {old} {id}\n"));
        }
        let moved = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["update-ref", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                child
                    .stdin
                    .take()
                    .map(|mut stdin| stdin.write_all(script.as_bytes()))
                    .transpose()?;
                child.wait_with_output()
            });
        match moved {
            Ok(output) if output.status.success() => {}
            Ok(output) => report.say(format!(
                "{name}: FAILED: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Err(error) => report.say(format!("{name}: FAILED: {error}")),
        }
    }
}

/// Claude's folder for a path's sessions: each character but an ASCII
/// letter or digit a `-`.
fn claude_name(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Inside a sandbox: Claude's project folders under the host folder's old
/// name go to its new one, so a resumed session finds its transcript.
fn claude_projects(old: &str, new: &str, dry_run: bool, report: &mut Report) {
    let Some(claude) = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".claude")))
    else {
        return;
    };
    let projects = claude.join("projects");
    let (old, new) = (claude_name(old), claude_name(new));
    for entry in std::fs::read_dir(&projects).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(rest) = name.strip_prefix(&old) {
            merge(
                &entry.path(),
                &projects.join(format!("{new}{rest}")),
                dry_run,
                report,
            );
        }
    }
}

/// `from` moved to `to`, or into it entry by entry when both are folders;
/// a link at `from` goes when `to` is there (one left by hand to it).
fn merge(from: &Path, to: &Path, dry_run: bool, report: &mut Report) {
    let Ok(meta) = std::fs::symlink_metadata(from) else {
        return;
    };
    let verb = if dry_run { "would move" } else { "moved" };
    let there = std::fs::symlink_metadata(to).ok();
    if meta.is_symlink() {
        if there.is_some() {
            let verb = if dry_run { "would remove" } else { "removed" };
            report.change(format!("{verb} the link {}", from.display()));
            if !dry_run && let Err(error) = std::fs::remove_file(from) {
                report.say(format!("{}: FAILED: {error}", from.display()));
            }
        }
        return;
    }
    let Some(there) = there else {
        report.change(format!("{verb} {} → {}", from.display(), to.display()));
        if !dry_run && let Err(error) = std::fs::rename(from, to) {
            report.say(format!("{}: FAILED: {error}", from.display()));
        }
        return;
    };
    if !meta.is_dir() || !there.is_dir() {
        report.say(format!(
            "{}: LEFT AS IS: {} is there too",
            from.display(),
            to.display()
        ));
        return;
    }
    for entry in std::fs::read_dir(from).into_iter().flatten().flatten() {
        merge(&entry.path(), &to.join(entry.file_name()), dry_run, report);
    }
    if !dry_run {
        let _ = std::fs::remove_dir(from);
    }
}

/// Whether the config at `path` is a person's (`[person]`).
fn is_person(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str::<toml::Table>(&text).ok())
        .is_some_and(|table| table.contains_key("person"))
}

/// A worker's run: its config and state, and each person's.
pub fn worker(config_path: Option<&Path>, dry_run: bool) -> Report {
    let mut report = Report::default();
    let root = vendetta_protocol::state_directory();
    let own = config_path
        .map(Path::to_path_buf)
        .unwrap_or_else(crate::config::default_path);
    config(&own, "this worker's config", dry_run, &mut report);
    let sandbox = sandbox_paths();
    state(&root, None, sandbox.as_slice(), dry_run, &mut report);
    if let Some((old, new)) = &sandbox {
        claude_projects(old, new, dry_run, &mut report);
    }
    if !is_person(&own) {
        for person in std::fs::read_dir(root.join("people"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = person.path();
            if !path.is_dir() {
                continue;
            }
            let name = person.file_name().to_string_lossy().into_owned();
            config(
                &crate::people::person::config_file(&path),
                &format!("{name}'s config"),
                dry_run,
                &mut report,
            );
            state(
                &path.join("state/vendetta"),
                Some(&path),
                &[],
                dry_run,
                &mut report,
            );
        }
    }
    report
}

/// A coordinator's run: `coordinator.toml`, and its stores.
pub fn coordinator(dry_run: bool) -> Report {
    let mut report = Report::default();
    config(
        &crate::coordinator::config_path(),
        "coordinator.toml",
        dry_run,
        &mut report,
    );
    let root = crate::coordinator::state_directory();
    // Its workers' paths into their own state.
    let rewrite = Rewrite {
        paths: vec![("/vendetta/machines/".into(), "/vendetta/sandboxes/".into())],
        boxes: true,
    };
    for path in json_files(&root, false) {
        store(&path, &rewrite, dry_run, &mut report);
    }
    for path in json_files(&root.join("plugins"), true) {
        store(&path, &rewrite, dry_run, &mut report);
    }
    report
}

/// Keeps a run's lines in `<state>/migrate/migrate.log`, and marks it done.
fn keep(state: &Path, report: &Report) -> Result<()> {
    let log = state.join(LOG);
    if let Some(parent) = log.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(&log)?;
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
    for line in &report.lines {
        writeln!(file, "{now} {line}")?;
    }
    std::fs::write(state.join(MARKER), now.to_string())?;
    if sandbox_paths().is_some() && state == vendetta_protocol::state_directory() {
        std::fs::write(state.join(SANDBOX_MARKER), now.to_string())?;
    }
    Ok(())
}

fn run(config_path: Option<&Path>, dry_run: bool, coordinator_only: bool) -> (Report, PathBuf) {
    if coordinator_only {
        (coordinator(dry_run), crate::coordinator::state_directory())
    } else {
        (
            worker(config_path, dry_run),
            vendetta_protocol::state_directory(),
        )
    }
}

/// `vendetta migrate [--dry-run] [--coordinator]`.
pub fn command(config_path: Option<&Path>, dry_run: bool, coordinator_only: bool) -> Result<()> {
    let (report, state) = run(config_path, dry_run, coordinator_only);
    for line in &report.lines {
        println!("{line}");
    }
    if dry_run {
        println!("Dry run: nothing changed.");
    } else if report.changed || !marked(&state, coordinator_only) {
        keep(&state, &report)?;
        println!("Kept in {}", state.join(LOG).display());
    }
    Ok(())
}

/// Whether anything plainly still has an old name, cheaply: a config with
/// one, or an old folder.
fn stale(config_path: Option<&Path>, state: &Path, coordinator_only: bool) -> bool {
    let mentions = |path: &Path| {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str::<toml::Table>(&text).ok())
            .is_some_and(|table| renamed_value(table.clone()).is_ok_and(|new| new != table))
    };
    if coordinator_only {
        return mentions(&crate::coordinator::config_path());
    }
    let own = config_path
        .map(Path::to_path_buf)
        .unwrap_or_else(crate::config::default_path);
    let old =
        |state: &Path| state.join("machines").is_dir() || state.join("machine-photos").is_dir();
    mentions(&own)
        || old(state)
        || std::fs::read_dir(state.join("people"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|person| {
                let root = person.path();
                old(&root.join("state/vendetta"))
                    || root.join("targets/machines").is_dir()
                    || mentions(&crate::people::person::config_file(&root))
            })
}

/// First thing in every `vendetta` command, before anything reads a config:
/// the worker's renames and the tools plugin's move, and for a coordinator
/// command the coordinator's too. One process runs them; the rest wait on
/// its lock, then find them done.
pub fn before_config(config_path: Option<&Path>, coordinator: bool) {
    let worker = vendetta_protocol::state_directory();
    let coordinator_state = crate::coordinator::state_directory();
    let due = |state: &Path, config_path, coordinator_only| {
        !current(config_path, state, coordinator_only) || !crate::tools::migrate::done(state)
    };
    if !due(&worker, config_path, false) && !(coordinator && due(&coordinator_state, None, true)) {
        return;
    }
    let _lock = lock(&worker);
    on_start(config_path, false);
    crate::tools::migrate::on_start(config_path, false);
    if coordinator {
        on_start(None, true);
        crate::tools::migrate::on_start(None, true);
    }
}

/// `<state>/migrate/lock`, held until dropped; none when it can't be made.
fn lock(state: &Path) -> Option<std::fs::File> {
    let folder = state.join("migrate");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .ok()?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(folder.join("lock"))
        .ok()?;
    file.lock().ok()?;
    Some(file)
}

/// Whether a run marked done and nothing has an old name since.
fn current(config_path: Option<&Path>, state: &Path, coordinator_only: bool) -> bool {
    marked(state, coordinator_only) && !stale(config_path, state, coordinator_only)
}

/// Whether a run marked `state` done: inside a sandbox, its own paths too.
fn marked(state: &Path, coordinator_only: bool) -> bool {
    state.join(MARKER).exists()
        && (coordinator_only || sandbox_paths().is_none() || state.join(SANDBOX_MARKER).exists())
}

/// Inside a sandbox: its host folder's prefix before the rename and after.
/// Its own worker's records and Claude's folders name its clone by the
/// host's path, which the host's run moved.
fn sandbox_paths() -> Option<(String, String)> {
    if !crate::people::sandboxes::inside::inside() {
        return None;
    }
    let clone = std::env::var("VENDETTA_PROJECT_DIR").ok()?;
    let root = &clone[..clone.rfind("/vendetta/sandboxes/")?];
    Some((
        format!("{root}/vendetta/machines/"),
        format!("{root}/vendetta/sandboxes/"),
    ))
}

/// A run whenever something is still on the old names, which after the
/// first is only what an old process wrote meanwhile.
fn on_start(config_path: Option<&Path>, coordinator_only: bool) {
    let state = if coordinator_only {
        crate::coordinator::state_directory()
    } else {
        vendetta_protocol::state_directory()
    };
    if current(config_path, &state, coordinator_only) {
        return;
    }
    let (plan, state) = run(config_path, true, coordinator_only);
    if !plan.changed {
        if !marked(&state, coordinator_only) {
            let _ = keep(&state, &Report::default());
        }
        return;
    }
    let (report, _) = run(config_path, false, coordinator_only);
    for line in &report.lines {
        eprintln!("Migration: {line}");
    }
    if let Err(error) = keep(&state, &report) {
        eprintln!("Migration: keeping its log: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = r#"# The owner's worker
icons = "auto"

[launch]
terminal = ["kitty", "--single-instance"]  # the window
host = "kitty"

[machines]
instructions = """
Be careful.
"""
memory = "4g"

[machines.boxes.lab]
ssh = "me@lab"   # the lab
tags = ["gpu"]

[people]
machines = 3

[plugins.host-tmux]
socket = "/tmp/tmux-1000/default"

[plugins.host-tmux.keys]
chooser = "alt+s"

[plugins."host-kitty"]

[plugins.shortcuts.keys]
"host-kitty:open-2" = "alt+2"
"vendetta:chooser" = "alt+s"
"#;

    const NEW: &str = r#"# The owner's worker
icons = "auto"

[launch]
window = ["kitty", "--single-instance"]  # the window
terminal = "kitty"

[sandboxes]
instructions = """
Be careful.
"""
memory = "4g"

[hosts.lab]
ssh = "me@lab"   # the lab
tags = ["gpu"]

[people]
sandboxes = 3

[plugins.terminal-tmux]
socket = "/tmp/tmux-1000/default"

[plugins.terminal-tmux.keys]
chooser = "alt+s"

[plugins.terminal-kitty]

[plugins.shortcuts.keys]
"terminal-kitty:open-2" = "alt+2"
"vendetta:chooser" = "alt+s"
"#;

    #[test]
    fn a_config_moves_onto_the_new_names_and_keeps_every_other_byte() {
        let (after, notes) = migrate_config_text(OLD).unwrap().unwrap();
        assert_eq!(after, NEW);
        assert!(
            notes.iter().any(|note| note == "[machines] → [sandboxes]"),
            "{notes:?}"
        );
        // Again: nothing, and a new config's `terminal` stays.
        assert!(migrate_config_text(&after).unwrap().is_none());
    }

    #[test]
    fn what_it_cannot_move_safely_is_left_for_the_owner() {
        for text in [
            "machines = { memory = \"4g\" }\n",
            "[machines]\n[sandboxes]\n",
            "[launch]\n[launch.x]\n[machines.boxes]\nlab = { ssh = \"a\" }\n[hosts.b]\nssh = \"b\"\n",
        ] {
            assert!(migrate_config_text(text).is_err(), "{text}");
        }
        assert!(
            migrate_config_text("[tmux]\nsocket = \"x\"\n")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn stored_ids_move_and_key_tags_stay() {
        let rewrite = Rewrite {
            paths: vec![(
                "/s/vendetta/machines/".into(),
                "/s/vendetta/sandboxes/".into(),
            )],
            boxes: true,
        };
        let mut value = serde_json::json!({
            "last_used_ms": {"machine:home": 1, "instance:ana/machine:shop": 2, "host": 3},
            "machine": {"name": "home"},
            "server": "vendetta-machine:home",
            "state": "waiting_machine",
            "key": "vendetta:machine:v1/4:home/5:inner",
            "repo": "/s/vendetta/machines/home/home",
            "box": "lab",
            "symbol": "box",
        });
        rewrite.value(&mut value);
        assert_eq!(
            value,
            serde_json::json!({
                "last_used_ms": {"sandbox:home": 1, "instance:ana/sandbox:shop": 2, "host": 3},
                "sandbox": {"name": "home"},
                "server": "vendetta-sandbox:home",
                "state": "waiting_place",
                "key": "vendetta:machine:v1/4:home/5:inner",
                "repo": "/s/vendetta/sandboxes/home/home",
                "host": "lab",
                "symbol": "box",
            })
        );
        assert_eq!(
            regex_lite_id("worker:ab12/instance:ana/machine:shop").as_deref(),
            Some("worker:ab12/instance:ana/sandbox:shop")
        );
    }

    /// Claude's folders under the old name go to the new one: into it when
    /// a hand-made rename left it there, the link at the old name removed,
    /// a file in both left as is.
    #[test]
    fn claude_project_folders_follow_the_rename() {
        let root = std::env::temp_dir().join(format!("vt-migrate-claude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (old, new) = (
            claude_name("/home/u/.local/state/vendetta/machines/a/a"),
            claude_name("/home/u/.local/state/vendetta/sandboxes/a/a"),
        );
        assert_eq!(new, "-home-u--local-state-vendetta-sandboxes-a-a");
        let write = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(&root.join(&old).join("s1.jsonl"), "one");
        write(&root.join(&old).join("memory/a.md"), "old a");
        write(&root.join(&old).join("memory/b.md"), "b");
        write(&root.join(&new).join("memory/a.md"), "new a");
        let mut report = Report::default();
        merge(&root.join(&old), &root.join(&new), false, &mut report);
        assert_eq!(
            std::fs::read_to_string(root.join(&new).join("s1.jsonl")).unwrap(),
            "one"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(&new).join("memory/b.md")).unwrap(),
            "b"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(&new).join("memory/a.md")).unwrap(),
            "new a"
        );
        assert!(
            root.join(&old).join("memory/a.md").exists()
                && !root.join(&old).join("s1.jsonl").exists()
        );
        std::fs::remove_dir_all(root.join(&old)).unwrap();
        std::os::unix::fs::symlink(root.join(&new), root.join(&old)).unwrap();
        merge(&root.join(&old), &root.join(&new), false, &mut report);
        assert!(std::fs::symlink_metadata(root.join(&old)).is_err() && root.join(&new).is_dir());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
