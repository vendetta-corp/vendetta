//! Installing the native Claude Mod and its exact-root helper into Claude's folder.

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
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

const FILES: &[(&str, &str)] = &[
    (
        "hooks/questions.js",
        include_str!("../integrations/hooks/questions.js"),
    ),
    (
        "hooks/tasks.js",
        include_str!("../integrations/hooks/tasks.js"),
    ),
    (
        "hooks/live.js",
        include_str!("../integrations/hooks/live.js"),
    ),
    (
        "hooks/rows.js",
        include_str!("../integrations/hooks/rows.js"),
    ),
    (
        "hooks/titles.js",
        include_str!("../integrations/hooks/titles.js"),
    ),
    (
        "hooks/answers.js",
        include_str!("../integrations/hooks/answers.js"),
    ),
    (
        "hooks/approvals.js",
        include_str!("../integrations/hooks/approvals.js"),
    ),
    (
        "hooks/bridge.js",
        include_str!("../integrations/hooks/bridge.js"),
    ),
    (
        "hooks/plans.js",
        include_str!("../integrations/hooks/plans.js"),
    ),
    (
        "hooks/continuation.js",
        include_str!("../integrations/hooks/continuation.js"),
    ),
    (
        "hooks/register.js",
        include_str!("../integrations/hooks/register.js"),
    ),
    (
        "hooks/hooks.json",
        include_str!("../integrations/hooks/hooks.json"),
    ),
    (
        "types/index.d.ts",
        include_str!("../integrations/types/index.d.ts"),
    ),
    (
        ".claude-plugin/plugin.json",
        include_str!("../integrations/.claude-plugin/plugin.json"),
    ),
];

/// Claude's folder: `CLAUDE_CONFIG_DIR`, else `~/.claude`.
fn claude_folder() -> Result<PathBuf> {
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
    vendetta_harness::install_extension_file(
        &destination.join("hooks/host.js"),
        &format!(
            "export const executable = {};\n",
            serde_json::to_string(executable)?
        ),
        None,
    )?;
    for (path, source) in FILES {
        vendetta_harness::install_extension_file(&destination.join(path), source, None)?;
    }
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
    use serde_json::json;

    #[test]
    fn every_file_of_the_mod_is_installed() {
        let hooks = Path::new(env!("CARGO_MANIFEST_DIR")).join("integrations/hooks");
        for file in fs::read_dir(hooks).unwrap() {
            let name = file.unwrap().file_name().into_string().unwrap();
            // The install writes this one, naming its own program.
            let known = name == "host.js"
                || FILES
                    .iter()
                    .any(|(path, _)| *path == format!("hooks/{name}"));
            assert!(known, "{name} is not in FILES");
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
        assert!(mod_folder.join("hooks/bridge.js").is_file());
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
        let manifest = include_str!("../integrations/.claude-plugin/plugin.json");
        for said in [manifest, include_str!("../../../docs/install.md")] {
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
