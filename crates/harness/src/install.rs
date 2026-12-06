//! Installing a harness's integration: its observer hooks merged into its
//! own settings, and the extension files it runs inside the harness.

use crate::HookSettings;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

/// What `install` writes besides hook settings.
pub struct Extension {
    /// Written in order; a helper before what loads it.
    pub files: Vec<ExtensionFile>,
    /// What the owner does next, shown after an install that changed something.
    pub next: &'static str,
}

/// One file of an extension, its whole contents, and its mode, such as
/// 0o644, or 0o755 for a program.
pub struct ExtensionFile {
    pub path: PathBuf,
    pub contents: &'static str,
    pub mode: u32,
}

/// The interactive helper an extension that answers questions and takes
/// images over Vendetta's native bridge loads, as
/// `./.vendetta/interactive.ts` beside it in `dir`. Written before the
/// extension that loads it.
pub fn interactive_helper(dir: &Path) -> ExtensionFile {
    ExtensionFile {
        path: dir.join(".vendetta/interactive.ts"),
        contents: include_str!("../integrations/interactive.ts"),
        mode: 0o644,
    }
}

/// A program of the harness's own, such as its Master launcher, at
/// `$XDG_STATE_HOME/vendetta/launchers/NAME`, mode 0755: written, through a
/// rename so a running copy is never changed under it, when it differs.
pub fn launcher(name: &str, contents: &str) -> Result<PathBuf> {
    launcher_in(&vendetta_protocol::state_directory(), name, contents)
}

/// The Master's command for `request`: launcher `name`, written from
/// `contents` (see [`launcher`]), given the request's arguments, then
/// `--resume PATH` for an exact resume. A launcher that takes them so is
/// all a harness needs for `master_command`.
pub fn master_command(
    name: &str,
    contents: &str,
    request: &crate::wire::MasterRequest,
) -> Result<crate::wire::MasterCommand> {
    master_command_in(
        &vendetta_protocol::state_directory(),
        name,
        contents,
        request,
    )
}

fn master_command_in(
    state: &Path,
    name: &str,
    contents: &str,
    request: &crate::wire::MasterRequest,
) -> Result<crate::wire::MasterCommand> {
    let program = launcher_in(state, name, contents)?;
    let mut argv = vec![
        program
            .to_str()
            .context("Non-UTF-8 launcher path")?
            .to_owned(),
    ];
    argv.extend(request.arguments.iter().cloned());
    if let Some(resume) = &request.resume {
        let resume = resume.to_str().context("Non-UTF-8 resume path")?;
        argv.extend(["--resume".to_owned(), resume.to_owned()]);
    }
    // The launcher runs the configured program, given as JSON, in place of
    // the harness's own name.
    let mut env = Vec::new();
    if !request.program.is_empty() {
        env.push(format!(
            "{PROGRAM_ENV}={}",
            serde_json::to_string(&request.program)?
        ));
    }
    Ok(crate::wire::MasterCommand { argv, env })
}

/// What a launcher a harness gives reads for the program it runs, when the
/// worker configured one: a JSON argv.
pub const PROGRAM_ENV: &str = "VENDETTA_HARNESS_PROGRAM";

fn launcher_in(state: &Path, name: &str, contents: &str) -> Result<PathBuf> {
    written_in(state, name, contents, 0o755)
}

/// `contents` as `launchers/NAME` in `state`, with `mode`, written again only
/// when it differs.
fn written_in(state: &Path, name: &str, contents: &str, wanted: u32) -> Result<PathBuf> {
    anyhow::ensure!(
        !name.is_empty() && !name.contains('/') && !name.starts_with('.'),
        "Invalid launcher name {name:?}"
    );
    let directory = state.join("launchers");
    fs::create_dir_all(&directory)?;
    let path = directory.join(name);
    let current = fs::read_to_string(&path).ok();
    let mode = fs::metadata(&path).map(|metadata| metadata.permissions().mode() & 0o7777);
    if current.as_deref() == Some(contents) && mode.is_ok_and(|mode| mode == wanted) {
        return Ok(path);
    }
    let written = directory.join(format!(".{name}.{}", std::process::id()));
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(wanted)
        .open(&written)?
        .write_all(contents.as_bytes())?;
    fs::set_permissions(&written, fs::Permissions::from_mode(wanted))?;
    fs::rename(&written, &path)?;
    Ok(path)
}

/// The Master's prompt file when the owner has none of their own
/// (`$XDG_CONFIG_HOME/vendetta/master-prompt.md`, which `install.sh` makes,
/// and an install from a release does not): `default`, kept in Vendetta's
/// state directory. `None` while the owner's is there.
pub fn default_master_prompt(default: &str) -> Result<Option<PathBuf>> {
    let config = vendetta_protocol::dirs::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            vendetta_protocol::dirs::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
        })
        .context("Neither XDG_CONFIG_HOME nor HOME is set")?;
    default_master_prompt_in(
        &config.join("vendetta/master-prompt.md"),
        &vendetta_protocol::state_directory(),
        default,
    )
}

fn default_master_prompt_in(own: &Path, state: &Path, default: &str) -> Result<Option<PathBuf>> {
    if own.is_file() {
        return Ok(None);
    }
    written_in(state, "master-prompt.md", default, 0o600).map(Some)
}

/// Installs `settings` with `executable` as the hook command, then
/// `extension`; tells the owner what changed and what to do next.
pub fn install(
    name: &str,
    settings: Option<HookSettings>,
    extension: Option<Extension>,
    executable: &Path,
) -> Result<()> {
    if settings.is_none() && extension.is_none() {
        bail!("{name} has nothing to install");
    }
    if let Some(settings) = settings {
        install_hooks(&settings, executable)?;
    }
    if let Some(extension) = extension {
        let last = extension
            .files
            .last()
            .context("An extension has no files")?;
        let changed = extension.files.iter().try_fold(false, |changed, file| {
            Ok::<_, anyhow::Error>(
                install_extension_file(&file.path, file.contents, Some(file.mode))? || changed,
            )
        })?;
        if changed {
            println!("Installed {}. {}", last.path.display(), extension.next);
        } else {
            println!("Vendetta's {name} integration is already installed.");
        }
    }
    Ok(())
}

/// Writes `source` at `path` unless it is there already, keeping a changed
/// file's last contents beside it, and gives it `mode` when one is given (a
/// file without one keeps its own, a new one the default). Whether it
/// changed anything.
pub fn install_extension_file(path: &Path, source: &str, mode: Option<u32>) -> Result<bool> {
    let directory = path.parent().context("Extension path has no parent")?;
    fs::create_dir_all(directory)?;
    let moded = |changed: bool| -> Result<bool> {
        let Some(mode) = mode else {
            return Ok(changed);
        };
        if fs::metadata(path)?.permissions().mode() & 0o7777 == mode {
            return Ok(changed);
        }
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        Ok(true)
    };
    if path.exists() {
        if fs::read_to_string(path)? == source {
            return moded(false);
        }
        let name = path
            .file_name()
            .context("Extension path has no filename")?
            .to_string_lossy();
        fs::copy(
            path,
            directory.join(format!(
                "{name}.{}.bak",
                chrono::Utc::now().timestamp_millis()
            )),
        )?;
    }
    fs::write(path, source)?;
    moded(true)
}

/// Adds the hook `executable` runs to each of `settings`' events in `value`,
/// keeping every other hook but a Vendetta hook command it replaces, such as
/// one an earlier install wrote for another executable. Whether it changed
/// anything.
pub fn merge(value: &mut Value, executable: &str, settings: &HookSettings) -> Result<bool> {
    let root = value
        .as_object_mut()
        .context("Hook settings must be an object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("hooks must be an object")?;
    let executable = executable.replace('\'', "'\"'\"'");
    let command = format!("'{executable}' {}", settings.arguments);
    let mut changed = false;
    for event in settings.events {
        let groups = hooks
            .entry(*event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .context("Hook groups must be arrays")?;
        changed |= remove_handlers(groups, |handler| {
            handler["command"]
                .as_str()
                .is_some_and(|other| other != command && vendetta_hook(other))
        });
        // A group left with no handler was one only Vendetta wrote.
        groups.retain(|group| {
            group["hooks"]
                .as_array()
                .is_none_or(|handlers| !handlers.is_empty())
        });
        if groups.iter().any(|group| {
            group["hooks"].as_array().is_some_and(|handlers| {
                handlers
                    .iter()
                    .any(|h| h["command"].as_str() == Some(&command))
            })
        }) {
            continue;
        }
        groups.push(json!({"hooks": [(settings.handler)(&command)]}));
        changed = true;
    }
    Ok(changed)
}

/// Drops each handler `owned` names from `groups`, and each group it leaves
/// empty. Whether any went.
pub fn remove_handlers(groups: &mut Vec<Value>, owned: impl Fn(&Value) -> bool) -> bool {
    let mut changed = false;
    groups.retain_mut(|group| {
        let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        let before = handlers.len();
        handlers.retain(|handler| !owned(handler));
        let removed = before != handlers.len();
        changed |= removed;
        !removed || !handlers.is_empty()
    });
    changed
}

/// A hook command an install of Vendetta wrote: a quoted Vendetta executable
/// running `hook`.
fn vendetta_hook(command: &str) -> bool {
    let Some((executable, rest)) = command
        .strip_prefix('\'')
        .and_then(|command| command.split_once("' hook"))
    else {
        return false;
    };
    let name = executable.rsplit('/').next().unwrap_or(executable);
    name.starts_with("vendetta") && (rest.is_empty() || rest.starts_with(' '))
}

/// Writes `value` over the settings file `path` in `dir`, keeping what it held
/// (`previous`) beside it as a backup.
fn replace_settings(
    dir: &Path,
    filename: &str,
    path: &Path,
    previous: Option<Vec<u8>>,
    value: &Value,
) -> Result<()> {
    if let Some(raw) = previous {
        let backup = dir.join(format!(
            "{filename}.vendetta-{}.bak",
            chrono::Utc::now().timestamp_millis()
        ));
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&backup)?
            .write_all(&raw)?;
        println!("Backup: {}", backup.display());
    }
    let tmp = dir.join(format!(".hooks.vendetta-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    writeln!(file, "{}", serde_json::to_string_pretty(value)?)?;
    fs::rename(tmp, path)?;
    Ok(())
}

/// The settings file `settings` names.
fn settings_path(settings: &HookSettings) -> Result<(PathBuf, PathBuf)> {
    let dir = match settings.variable.and_then(std::env::var_os) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(vendetta_protocol::dirs::var_os("HOME").context("HOME is not set")?)
            .join(settings.folder),
    };
    let path = dir.join(settings.file);
    Ok((dir, path))
}

/// Takes out what [`install`] put in: every Vendetta hook command in
/// `settings`' file, whichever executable it names, and `extension`'s files.
/// Everything else stays.
pub fn uninstall(
    name: &str,
    settings: Option<HookSettings>,
    extension: Option<Extension>,
) -> Result<()> {
    let mut removed = false;
    if let Some(settings) = settings {
        let (dir, path) = settings_path(&settings)?;
        if path.exists() {
            let raw = fs::read(&path)?;
            let mut value: Value = serde_json::from_slice(&raw).with_context(|| {
                format!(
                    "{} must contain strict JSON; comments/JSONC are not rewritten",
                    path.display()
                )
            })?;
            if unmerge(&mut value) {
                replace_settings(&dir, settings.file, &path, Some(raw), &value)?;
                println!("Removed Vendetta's hooks from {}.", path.display());
                removed = true;
            }
        }
    }
    for file in extension
        .map(|extension| extension.files)
        .unwrap_or_default()
    {
        if file.path.exists() {
            fs::remove_file(&file.path)
                .with_context(|| format!("Remove {}", file.path.display()))?;
            println!("Removed {}.", file.path.display());
            removed = true;
        }
    }
    if !removed {
        println!("Vendetta's {name} integration is not installed.");
    }
    Ok(())
}

/// Drops every Vendetta hook command from `value`'s `hooks`, and each event it
/// leaves empty. Whether it changed anything.
pub fn unmerge(value: &mut Value) -> bool {
    let Some(hooks) = value.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut changed = false;
    for groups in hooks.values_mut().filter_map(Value::as_array_mut) {
        changed |= remove_handlers(groups, |handler| {
            handler["command"].as_str().is_some_and(vendetta_hook)
        });
    }
    hooks.retain(|_, groups| groups.as_array().is_none_or(|groups| !groups.is_empty()));
    changed
}

/// Merges the observer hooks into their settings file, keeping a backup of
/// the file it replaces.
fn install_hooks(settings: &HookSettings, executable: &Path) -> Result<()> {
    let filename = settings.file;
    let dir = match settings.variable.and_then(std::env::var_os) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(vendetta_protocol::dirs::var_os("HOME").context("HOME is not set")?)
            .join(settings.folder),
    };
    let path = dir.join(filename);
    fs::create_dir_all(&dir)?;
    let previous = if path.exists() {
        Some(fs::read(&path)?)
    } else {
        None
    };
    let mut value = previous
        .as_ref()
        .map(|raw| serde_json::from_slice(raw))
        .transpose()
        .with_context(|| {
            format!(
                "{} must contain strict JSON; comments/JSONC are not rewritten",
                path.display()
            )
        })?
        .unwrap_or(json!({}));
    if !merge(&mut value, &executable.to_string_lossy(), settings)? {
        println!("Vendetta hooks are already installed.");
        return Ok(());
    }
    replace_settings(&dir, filename, &path, previous, &value)?;
    println!("Installed observer hooks in {}.", path.display());
    println!("{}", settings.next);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_masters_prompt_is_the_owners_else_the_default_kept_in_state() {
        let temp = tempfile::tempdir().unwrap();
        let own = temp.path().join("config/vendetta/master-prompt.md");
        let state = temp.path().join("state");
        let kept = default_master_prompt_in(&own, &state, "Default prompt")
            .unwrap()
            .unwrap();
        assert_eq!(fs::read_to_string(&kept).unwrap(), "Default prompt");
        assert_eq!(
            fs::metadata(&kept).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::create_dir_all(own.parent().unwrap()).unwrap();
        fs::write(&own, "Mine").unwrap();
        assert!(
            default_master_prompt_in(&own, &state, "Default prompt")
                .unwrap()
                .is_none()
        );
    }

    const SETTINGS: HookSettings = HookSettings {
        variable: None,
        folder: ".fixture",
        file: "hooks.json",
        events: &["Start", "Stop"],
        arguments: "hook",
        handler: |command| json!({"type": "command", "command": command}),
        next: "",
    };

    #[test]
    fn merge_preserves_existing_hooks_and_is_idempotent() {
        let existing =
            json!({"matcher":"Bash","hooks":[{"command":"existing-observer","type":"command"}]});
        let mut value = json!({"description":"mine","hooks":{"Start":[existing.clone()]}});
        assert!(merge(&mut value, "/tmp/it's here/vendetta-harness-x", &SETTINGS).unwrap());
        assert_eq!(value["hooks"]["Start"][0], existing);
        assert_eq!(value["description"], "mine");
        assert!(!merge(&mut value, "/tmp/it's here/vendetta-harness-x", &SETTINGS).unwrap());
    }

    #[test]
    fn unmerge_takes_out_only_vendetta_hooks_and_the_events_it_empties() {
        let existing =
            json!({"matcher":"Bash","hooks":[{"command":"existing-observer","type":"command"}]});
        let mut value = json!({"description":"mine","hooks":{"Start":[existing.clone()]}});
        merge(
            &mut value,
            "/home/me/.local/bin/vendetta-harness-x",
            &SETTINGS,
        )
        .unwrap();
        assert!(unmerge(&mut value));
        assert_eq!(
            value,
            json!({"description":"mine","hooks":{"Start":[existing]}})
        );
        assert!(!unmerge(&mut value));
    }

    #[test]
    fn an_install_replaces_the_vendetta_hooks_an_earlier_one_wrote() {
        let mine = |command: &str| json!({"hooks":[{"command":command,"type":"command"}]});
        let shared = json!({"hooks":[
            {"command":"'/old/bin/vendetta' hook","type":"command"},
            {"command":"'/usr/bin/vendetta-notes' hookup","type":"command"},
            {"command":"other hook","type":"command"}]});
        let mut value = json!({"hooks":{
            "Start":[mine("'/old/bin/vendetta' hook --provider x >/dev/null 2>&1 || true"), shared],
            "Stop":[mine("'/old/bin/vendetta' hook")]}});
        assert!(merge(&mut value, "/new/vendetta-harness-x", &SETTINGS).unwrap());
        let commands = |event: &str| -> Vec<String> {
            value["hooks"][event]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|group| group["hooks"].as_array().unwrap())
                .map(|handler| handler["command"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            commands("Start"),
            [
                "'/usr/bin/vendetta-notes' hookup",
                "other hook",
                "'/new/vendetta-harness-x' hook"
            ]
        );
        assert_eq!(commands("Stop"), ["'/new/vendetta-harness-x' hook"]);
        assert!(!merge(&mut value, "/new/vendetta-harness-x", &SETTINGS).unwrap());
    }

    #[test]
    fn an_extension_file_is_written_once_with_its_mode() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bin/launcher");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert!(install_extension_file(&path, "#!/bin/sh\n", Some(0o755)).unwrap());
        assert_eq!(mode(&path), 0o755);
        assert!(!install_extension_file(&path, "#!/bin/sh\n", Some(0o755)).unwrap());
        // The same contents with another mode: only the mode changes.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(install_extension_file(&path, "#!/bin/sh\n", Some(0o755)).unwrap());
        assert_eq!(mode(&path), 0o755);
        // Without a mode, a file keeps its own.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(install_extension_file(&path, "#!/bin/sh\nexit\n", None).unwrap());
        assert_eq!(mode(&path), 0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(), "#!/bin/sh\nexit\n");
    }

    #[test]
    fn a_launcher_is_written_once_as_a_program_and_replaced_when_it_changes() {
        let state = tempfile::tempdir().unwrap();
        let path = super::launcher_in(state.path(), "master", "#!/bin/sh\n").unwrap();
        assert_eq!(path, state.path().join("launchers/master"));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            0o755
        );
        let inode = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&path).unwrap());
        super::launcher_in(state.path(), "master", "#!/bin/sh\n").unwrap();
        assert_eq!(
            std::os::unix::fs::MetadataExt::ino(&fs::metadata(&path).unwrap()),
            inode
        );
        super::launcher_in(state.path(), "master", "#!/bin/sh\nexit 1\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "#!/bin/sh\nexit 1\n");
        assert!(super::launcher_in(state.path(), "../x", "").is_err());
    }

    #[test]
    fn the_masters_command_is_its_launcher_then_its_arguments_then_an_exact_resume() {
        let state = tempfile::tempdir().unwrap();
        let command = super::master_command_in(
            state.path(),
            "test-master",
            "#!/bin/sh\n",
            &crate::wire::MasterRequest {
                cwd: "/master".into(),
                arguments: vec!["--model".into(), "opus".into()],
                resume: Some("/sessions/a.jsonl".into()),
                program: Vec::new(),
            },
        )
        .unwrap();
        assert!(command.env.is_empty());
        let launcher = state.path().join("launchers/test-master");
        assert_eq!(
            command.argv,
            [
                launcher.to_str().unwrap(),
                "--model",
                "opus",
                "--resume",
                "/sessions/a.jsonl"
            ]
        );
        assert_eq!(fs::read_to_string(launcher).unwrap(), "#!/bin/sh\n");
        // A configured program reaches the launcher, which runs it.
        let command = super::master_command_in(
            state.path(),
            "test-master",
            "#!/bin/sh\n",
            &crate::wire::MasterRequest {
                cwd: "/master".into(),
                arguments: Vec::new(),
                resume: None,
                program: vec!["/opt/b/agent-b".into(), "--lead".into()],
            },
        )
        .unwrap();
        assert_eq!(
            command.env,
            [r#"VENDETTA_HARNESS_PROGRAM=["/opt/b/agent-b","--lead"]"#]
        );
    }
}
