//! Installing the native Claude Mod and its exact-root helper into Claude's folder.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use vendetta_harness::config_edit::{self, Whose};

/// The oldest Claude Code the Mod works in: every event it registers exists, and
/// `$.process.open`, its helper's pipe, which came in 2.1.336. Claude refuses a Mod naming an unknown event
/// whole, so the sandbox image's pin is at least this.
const MINIMUM: [u32; 3] = [2, 1, 336];

/// The Mod's modules, whole in a folder of their own for each version
/// ([`version_of`]); `host.js`, written by the install, joins them.
const MODULES: &[(&str, &str)] = &[
    (
        "questions.js",
        include_str!("../integrations/hooks/questions.js"),
    ),
    ("tasks.js", include_str!("../integrations/hooks/tasks.js")),
    ("live.js", include_str!("../integrations/hooks/live.js")),
    ("rows.js", include_str!("../integrations/hooks/rows.js")),
    ("titles.js", include_str!("../integrations/hooks/titles.js")),
    (
        "answers.js",
        include_str!("../integrations/hooks/answers.js"),
    ),
    (
        "approvals.js",
        include_str!("../integrations/hooks/approvals.js"),
    ),
    ("bridge.js", include_str!("../integrations/hooks/bridge.js")),
    ("plans.js", include_str!("../integrations/hooks/plans.js")),
    (
        "continuation.js",
        include_str!("../integrations/hooks/continuation.js"),
    ),
    (
        "register.js",
        include_str!("../integrations/hooks/register.js"),
    ),
];

const MANIFEST: &str = include_str!("../integrations/.claude-plugin/plugin.json");

/// Claude's folder: `CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub(crate) fn claude_folder() -> Result<PathBuf> {
    Ok(
        match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|value| !value.is_empty()) {
            Some(path) => PathBuf::from(path),
            None => {
                PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".claude")
            }
        },
    )
}

/// Takes the Mod out of Claude's folder, and any observer hook an older install left in
/// its settings. Claude's other plugins, hooks, and settings stay.
pub(crate) fn uninstall() -> Result<()> {
    let removed = uninstall_from(&claude_folder()?)?;
    if removed.is_empty() {
        println!("Vendetta's Claude integration is not installed.");
    }
    for path in removed {
        println!("Removed {}.", path.display());
    }
    Ok(())
}

pub(super) fn uninstall_from(config: &Path) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    let destination = config.join("skills/vendetta");
    let manifest = destination.join(".claude-plugin/plugin.json");
    if manifest.exists() {
        let current: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
        ensure!(
            current["name"] == "vendetta",
            "Refusing to remove an unrelated Claude plugin at {}",
            destination.display()
        );
        fs::remove_dir_all(&destination)?;
        removed.push(destination);
    }
    let settings_path = config.join("settings.json");
    if let Ok(raw) = fs::read_to_string(&settings_path) {
        let mut parsed: Value =
            serde_json::from_str(&raw).context("Claude settings must contain strict JSON")?;
        if remove_observers(&mut parsed)? {
            config_edit::write_if_changed(
                &settings_path,
                Some(&raw),
                &format!("{}\n", serde_json::to_string_pretty(&parsed)?),
                Whose::Owner,
            )?;
            removed.push(settings_path);
        }
    }
    Ok(removed)
}

pub(crate) fn install() -> Result<()> {
    let config = claude_folder()?;
    let destination = install_into(Path::new("claude"), &config, &std::env::current_exe()?)?;
    println!(
        "Installed native Claude integration at {}. Restart Claude Code and resume your session to load it; existing native modules may reload automatically when their files change. Plugin enablement, trust, permissions, and authentication settings were not changed.",
        destination.display()
    );
    Ok(())
}

/// Install the Mod into the Claude config directory `config`, checking the
/// version of the `claude` executable and pointing the Mod at `executable`.
pub(super) fn install_into(claude: &Path, config: &Path, executable: &Path) -> Result<PathBuf> {
    let version = match Command::new(claude).arg("--version").output() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => bail!(
            "Claude Code is not installed, or `{}` is not on your PATH; install 2.1.336 or newer, then run `vendetta install claude` again",
            claude.display()
        ),
        output => output.context("Run `claude --version`")?,
    };
    ensure!(
        version.status.success(),
        "Cannot determine Claude Code version"
    );
    let version = String::from_utf8(version.stdout)?;
    let release = version.split_whitespace().next().unwrap_or_default();
    let parts: Vec<u32> = release
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .context("A stable Claude Code release is required")?;
    ensure!(
        parts.len() == 3 && parts.as_slice() >= MINIMUM.as_slice(),
        "Upgrade Claude Code to 2.1.336 or newer before installing the native integration"
    );
    let settings_path = config.join("settings.json");
    let settings = match fs::read_to_string(&settings_path) {
        Ok(raw) => Some(raw),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let mut parsed = settings
        .as_ref()
        .map(|raw| serde_json::from_str::<Value>(raw))
        .transpose()
        .context("Claude settings must contain strict JSON")?;
    let changed = parsed
        .as_mut()
        .map(remove_observers)
        .transpose()?
        .unwrap_or(false);
    let destination = config.join("skills/vendetta");
    let manifest = destination.join(".claude-plugin/plugin.json");
    if manifest.exists() {
        let current: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
        ensure!(
            current["name"] == "vendetta",
            "Refusing to replace an unrelated Claude plugin"
        );
    }
    let executable = executable
        .to_str()
        .context("Vendetta executable path must be UTF-8")?;
    put_in_place(&destination, &serde_json::to_string(executable)?)?;
    // The skill an older install put in the Mod's folder: the library gives it now.
    vendetta_harness::install::remove_extension_file(&destination.join("SKILL.md"))?;
    if changed {
        config_edit::write_if_changed(
            &settings_path,
            settings.as_deref(),
            &format!(
                "{}\n",
                serde_json::to_string_pretty(parsed.as_ref().unwrap())?
            ),
            Whose::Owner,
        )?;
    }
    Ok(destination)
}

/// `host.js`: the helper the Mod starts, a JavaScript string, and the Mod's version.
fn host_of(executable: &str, version: &str) -> String {
    format!("export const executable = {executable};\nexport const version = '{version}';\n")
}

/// The version of the Mod whose helper is `executable`, a JavaScript string: a hash
/// of all it loads.
fn version_of(executable: &str) -> String {
    let mut hash = Sha256::new();
    let host = host_of(executable, "");
    for part in MODULES
        .iter()
        .flat_map(|(name, source)| [*name, *source])
        .chain([host.as_str()])
    {
        hash.update(part.len().to_le_bytes());
        hash.update(part);
    }
    hash.finalize()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The version of the Mod Claude loads from the folder `config`, by its
/// `hooks.json`; none where no Mod is installed or its files are in no folder of a version.
pub(crate) fn installed_version(config: &Path) -> Option<String> {
    let hooks = fs::read(config.join("skills/vendetta/hooks/hooks.json")).ok()?;
    let hooks: Value = serde_json::from_slice(&hooks).ok()?;
    let (version, _) = (hooks["modules"][0].as_str()?)
        .strip_prefix("./")?
        .split_once('/')?;
    Some(version.to_owned())
}

/// Puts the Mod into its folder `destination` in one step. A Claude that starts
/// meanwhile reads `hooks.json` once and then the modules it names, all of one
/// version: the new one's are there before it is named, and the last one's stay until
/// the next install.
fn put_in_place(destination: &Path, executable: &str) -> Result<()> {
    let version = version_of(executable);
    let host = host_of(executable, &version);
    let modules: Vec<(&str, &str)> = MODULES
        .iter()
        .copied()
        .chain([("host.js", host.as_str())])
        .collect();
    let hooks = destination.join("hooks");
    let folder = hooks.join(&version);
    fs::create_dir_all(&hooks)?;
    // One install at a time: another's would remove the folder this one switches to.
    let locked = fs::File::open(&hooks)?;
    locked.lock().context("Lock the Mod's folder")?;
    if let Some(current) = destination.ancestors().nth(2).and_then(installed_version) {
        for entry in fs::read_dir(&hooks)?.flatten() {
            let name = entry.file_name();
            if [&current, &version, "hooks.json"]
                .iter()
                .any(|kept| name == **kept)
            {
                continue;
            }
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
    }
    let whole = modules.iter().all(|(name, source)| {
        fs::read(folder.join(name)).is_ok_and(|held| held == source.as_bytes())
    });
    if !whole {
        let new = hooks.join(format!(".{version}.{}", std::process::id()));
        if new.exists() {
            fs::remove_dir_all(&new)?;
        }
        fs::create_dir_all(&new)?;
        for (name, source) in &modules {
            fs::write(new.join(name), source)?;
        }
        if folder.exists() {
            fs::remove_dir_all(&folder)?;
        }
        fs::rename(&new, &folder).with_context(|| format!("Put {} in place", folder.display()))?;
    }
    vendetta_harness::install_extension_file(
        &destination.join("types/index.d.ts"),
        include_str!("../integrations/types/index.d.ts"),
        None,
    )?;
    // Each through a rename; the manifest last, as a folder without one is no Mod.
    let named = json!({"modules": [format!("./{version}/register.js")]});
    let manifest = destination.join(".claude-plugin/plugin.json");
    fs::create_dir_all(destination.join(".claude-plugin"))?;
    for (path, text) in [
        (hooks.join("hooks.json"), format!("{named}\n")),
        (manifest, MANIFEST.to_owned()),
    ] {
        config_edit::remove_old_backups(&path)?;
        let held = fs::read_to_string(&path).ok();
        config_edit::write_if_changed(&path, held.as_deref(), &text, Whose::Vendetta)?;
    }
    Ok(())
}

fn owned_observer(command: &str) -> bool {
    let Some(path) = command.strip_prefix('\'').and_then(|command| {
        command.strip_suffix("' hook --provider claude >/dev/null 2>&1 || true")
    }) else {
        return false;
    };
    let path = PathBuf::from(path.replace("'\"'\"'", "'"));
    path.is_absolute() && path.file_name().is_some_and(|name| name == "vendetta")
}

fn remove_observers(settings: &mut Value) -> Result<bool> {
    let root = settings
        .as_object_mut()
        .context("Claude settings must be an object")?;
    let Some(hooks) = root.get_mut("hooks") else {
        return Ok(false);
    };
    let hooks = hooks
        .as_object_mut()
        .context("Claude hooks must be an object")?;
    let mut changed = false;
    for groups in hooks.values_mut().filter_map(Value::as_array_mut) {
        changed |= vendetta_harness::install::remove_handlers(groups, |handler| {
            handler["type"] == "command" && handler["command"].as_str().is_some_and(owned_observer)
        });
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_of_the_mod_is_installed() {
        let hooks = Path::new(env!("CARGO_MANIFEST_DIR")).join("integrations/hooks");
        for file in fs::read_dir(hooks).unwrap() {
            let name = file.unwrap().file_name().into_string().unwrap();
            // The install writes these two, naming its own program and the version.
            let known = ["host.js", "hooks.json"].contains(&name.as_str())
                || MODULES.iter().any(|(module, _)| *module == name);
            assert!(known, "{name} is not in MODULES");
        }
    }

    #[test]
    fn uninstall_takes_out_the_mod_and_its_observers_and_keeps_the_rest() {
        let config = tempfile::tempdir().unwrap();
        let mod_folder = config.path().join("skills/vendetta/.claude-plugin");
        fs::create_dir_all(&mod_folder).unwrap();
        fs::write(mod_folder.join("plugin.json"), r#"{"name": "vendetta"}"#).unwrap();
        let other = config.path().join("skills/other");
        fs::create_dir_all(&other).unwrap();
        let theirs = json!({"type": "command", "command": "echo theirs"});
        let ours = json!({"type": "command", "command": "'/home/me/.local/bin/vendetta' hook --provider claude >/dev/null 2>&1 || true"});
        fs::write(
            config.path().join("settings.json"),
            json!({"model": "x", "hooks": {"Stop": [{"hooks": [theirs, ours]}]}}).to_string(),
        )
        .unwrap();
        let removed = uninstall_from(config.path()).unwrap();
        assert_eq!(removed.len(), 2, "{removed:?}");
        assert!(!config.path().join("skills/vendetta").exists());
        assert!(other.exists());
        let settings: Value =
            serde_json::from_slice(&fs::read(config.path().join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["model"], "x");
        assert_eq!(settings["hooks"]["Stop"][0]["hooks"], json!([theirs]));
        // Again: nothing is left to take out.
        assert!(uninstall_from(config.path()).unwrap().is_empty());
    }

    fn backups(folder: &Path) -> Vec<String> {
        let mut found = Vec::new();
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(backups(&path));
            } else if path.to_string_lossy().ends_with(".bak") {
                found.push(path.strip_prefix(folder).unwrap().display().to_string());
            }
        }
        found.sort();
        found
    }

    #[test]
    fn an_install_keeps_no_backup_of_the_mod_and_one_of_the_owners_settings() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let claude = home.path().join("claude");
        fs::write(&claude, "#!/bin/sh\necho '2.1.400 (Claude Code)'\n").unwrap();
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
        let config = home.path().join(".claude");
        let mod_folder = config.join("skills/vendetta");
        // The piles earlier installs left in the Mod, and the owner's own backup.
        fs::create_dir_all(mod_folder.join("hooks")).unwrap();
        fs::create_dir_all(mod_folder.join(".claude-plugin")).unwrap();
        fs::write(
            mod_folder.join(".claude-plugin/plugin.json"),
            r#"{"name": "vendetta"}"#,
        )
        .unwrap();
        for pile in [
            "SKILL.md.1795392568961.bak",
            "SKILL.md.1796812452120.bak",
            "hooks/bridge.js.1795392568961.bak",
            "hooks/bridge.js.1796812452120.bak",
            ".claude-plugin/plugin.json.1795392568961.bak",
        ] {
            fs::write(mod_folder.join(pile), "").unwrap();
        }
        fs::write(mod_folder.join("SKILL.md"), "old skill").unwrap();
        let theirs = config.join("settings.json.1795392568961.bak");
        fs::write(&theirs, "theirs").unwrap();
        let settings = config.join("settings.json");
        let observer = |executable: &str| {
            json!({"model": "x", "hooks": {"Stop": [{"hooks": [
                {"type": "command", "command": format!("'{executable}' hook --provider claude >/dev/null 2>&1 || true")}
            ]}]}})
            .to_string()
        };
        for round in ["/a/vendetta", "/b/vendetta"] {
            fs::write(&settings, observer(round)).unwrap();
            install_into(&claude, &config, Path::new(round)).unwrap();
            assert_eq!(
                fs::read_to_string(config_edit::backup_path(&settings)).unwrap(),
                observer(round)
            );
        }
        assert!(!mod_folder.join("SKILL.md").exists());
        let version = installed_version(&config).unwrap();
        assert!(
            mod_folder
                .join("hooks")
                .join(version)
                .join("bridge.js")
                .is_file()
        );
        assert_eq!(
            backups(&config),
            [
                "settings.json.1795392568961.bak",
                "settings.json.vendetta.bak"
            ]
        );
        assert_eq!(fs::read_to_string(&theirs).unwrap(), "theirs");
    }

    #[test]
    fn the_mod_is_switched_whole_and_the_last_one_stays_until_the_next() {
        let config = tempfile::tempdir().unwrap();
        let destination = config.path().join("skills/vendetta");
        let hooks = destination.join("hooks");
        let names = || {
            let mut names: Vec<String> = fs::read_dir(&hooks)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        let sorted = |mut names: Vec<String>| {
            names.sort();
            names
        };
        // The files of a release before, which a Claude starting now may still read.
        fs::create_dir_all(&hooks).unwrap();
        fs::write(
            hooks.join("hooks.json"),
            r#"{"modules": ["./register.js"]}"#,
        )
        .unwrap();
        fs::write(hooks.join("register.js"), "old").unwrap();
        assert_eq!(installed_version(config.path()), None);
        let install = |executable: &str| {
            put_in_place(&destination, executable).unwrap();
            let version = installed_version(config.path()).unwrap();
            assert_eq!(version, version_of(executable));
            let host = fs::read_to_string(hooks.join(&version).join("host.js")).unwrap();
            assert!(host.contains(&format!("version = '{version}'")), "{host}");
            assert!(host.contains(executable), "{host}");
            version
        };
        let one = install("\"/a\"");
        assert_eq!(
            names(),
            sorted(vec!["hooks.json".into(), "register.js".into(), one.clone()])
        );
        let two = install("\"/b\"");
        assert_ne!(one, two);
        assert_eq!(names(), sorted(vec!["hooks.json".into(), one, two.clone()]));
        // One someone changed is put right, and nothing is left beside it.
        fs::write(hooks.join(&two).join("bridge.js"), "changed").unwrap();
        fs::create_dir(hooks.join(".left.1")).unwrap();
        assert_eq!(install("\"/b\""), two);
        assert_eq!(names(), sorted(vec!["hooks.json".into(), two.clone()]));
        assert_ne!(
            fs::read_to_string(hooks.join(&two).join("bridge.js")).unwrap(),
            "changed"
        );
    }

    #[test]
    fn installs_at_once_leave_a_whole_mod() {
        let config = tempfile::tempdir().unwrap();
        let destination = config.path().join("skills/vendetta");
        std::thread::scope(|scope| {
            for executable in ["\"/a\"", "\"/b\"", "\"/c\""] {
                let destination = &destination;
                scope.spawn(move || {
                    for _ in 0..20 {
                        put_in_place(destination, executable).unwrap();
                    }
                });
            }
        });
        let version = installed_version(config.path()).unwrap();
        let folder = destination.join("hooks").join(version);
        for (name, source) in MODULES {
            assert_eq!(fs::read_to_string(folder.join(name)).unwrap(), *source);
        }
    }

    #[test]
    fn uninstall_refuses_a_plugin_of_the_name_that_is_not_ours() {
        let config = tempfile::tempdir().unwrap();
        let mod_folder = config.path().join("skills/vendetta/.claude-plugin");
        fs::create_dir_all(&mod_folder).unwrap();
        fs::write(
            mod_folder.join("plugin.json"),
            r#"{"name": "someone-else"}"#,
        )
        .unwrap();
        assert!(uninstall_from(config.path()).is_err());
        assert!(mod_folder.exists());
    }

    #[test]
    fn the_sandbox_images_claude_loads_the_mod() {
        let dockerfile = include_str!("../../../integrations/sandbox/Dockerfile");
        let pinned: Vec<u32> = dockerfile
            .lines()
            .find_map(|line| line.strip_prefix("ARG CLAUDE_VERSION="))
            .expect("the Dockerfile pins Claude")
            .split('.')
            .map(|part| part.parse().unwrap())
            .collect();
        assert!(pinned.as_slice() >= MINIMUM.as_slice(), "{pinned:?}");
    }

    /// What a person reads of the oldest release is the one the installer takes.
    #[test]
    fn the_mod_names_the_oldest_claude_it_works_in() {
        let oldest = MINIMUM.map(|part| part.to_string()).join(".");
        for said in [MANIFEST, include_str!("../../../docs/install.md")] {
            assert!(said.contains(&format!("Claude Code {oldest}")), "{oldest}");
        }
    }

    #[test]
    fn cutover_preserves_unrelated_handlers_and_policy() {
        let foreign = json!({"type":"command","command":"my-observer --provider claude"});
        let mut settings = json!({
            "enabledPlugins":{"vendetta@skills-dir":false,"other@skills-dir":true},
            "permissions":{"defaultMode":"manual"},
            "hooks":{"Stop":[{"matcher":"*","hooks":[foreign.clone(),
                {"type":"command","command":"'/tmp/it'\"'\"'s here/vendetta' hook --provider claude >/dev/null 2>&1 || true"}]}]}
        });
        assert!(remove_observers(&mut settings).unwrap());
        assert_eq!(settings["hooks"]["Stop"][0]["hooks"], json!([foreign]));
        assert_eq!(settings["enabledPlugins"]["vendetta@skills-dir"], false);
        assert_eq!(settings["permissions"]["defaultMode"], "manual");
        assert!(!remove_observers(&mut settings).unwrap());
    }
}
