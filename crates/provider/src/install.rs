//! Installing a harness's integration: its observer hooks merged into its
//! own settings, and the extension files it runs inside the harness.

use crate::HookSettings;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// What `install` writes besides hook settings.
pub struct Extension {
    /// Written in order; a helper before what loads it.
    pub files: Vec<ExtensionFile>,
    /// What the owner does next, shown after an install that changed something.
    pub next: &'static str,
}

/// One file of an extension and its whole contents.
pub struct ExtensionFile {
    pub path: PathBuf,
    pub contents: &'static str,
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
            Ok::<_, anyhow::Error>(install_extension_file(&file.path, file.contents)? || changed)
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
/// file's last contents beside it. Whether it wrote.
pub fn install_extension_file(path: &Path, source: &str) -> Result<bool> {
    let directory = path.parent().context("Extension path has no parent")?;
    fs::create_dir_all(directory)?;
    if path.exists() {
        if fs::read_to_string(path)? == source {
            return Ok(false);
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
    Ok(true)
}

/// Adds the hook `executable` runs to each of `settings`' events in `value`,
/// keeping every other hook. Whether it changed anything.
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

/// Merges the observer hooks into their settings file, keeping a backup of
/// the file it replaces.
fn install_hooks(settings: &HookSettings, executable: &Path) -> Result<()> {
    let filename = settings.file;
    let dir = match settings.variable.and_then(std::env::var_os) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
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
    writeln!(file, "{}", serde_json::to_string_pretty(&value)?)?;
    fs::rename(tmp, &path)?;
    println!("Installed observer hooks in {}.", path.display());
    println!("{}", settings.next);
    Ok(())
}
