use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

const SOURCE_COMMAND: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/target/release/muxscope");
const NOFOLLOW: i32 = 0x20000;
const NONBLOCK: i32 = 0x800;
const DIRECTORY: i32 = 0x10000;

pub fn install_provider(
    provider: crate::session_profiles::Provider,
    path: Option<&Path>,
    socket: Option<&Path>,
    config: Option<&Path>,
) -> Result<()> {
    if provider == crate::session_profiles::Provider::Omp {
        ensure!(path.is_none(), "OMP uses its existing Master profile path");
        return install();
    }
    let path = path.context("Claude requires --path to a fresh private MCP JSON file")?;
    let executable = std::env::current_exe()?;
    let mut args = Vec::new();
    for (flag, value) in [("--socket", socket), ("--config", config)] {
        if let Some(value) = value {
            ensure!(value.is_absolute(), "Master MCP paths must be absolute");
            args.push(flag.to_owned());
            args.push(
                value
                    .to_str()
                    .context("Non-UTF8 Master MCP path")?
                    .to_owned(),
            );
        }
    }
    args.push("mcp".into());
    let value = serde_json::json!({"mcpServers":{"muxscope":{
        "type":"stdio","command":executable,"args":args
    }}});
    create_claude_config(path, &serde_json::to_vec_pretty(&value)?)?;
    println!("Private Claude MCP configuration: {}", path.display());
    println!(
        "Set [messaging.master_start].command to this native argv (preserve any chosen permission flags):"
    );
    println!(
        "{}",
        serde_json::json!(["claude", "--strict-mcp-config", "--mcp-config", path])
    );
    println!(
        "Then use muxscope master-start. No authentication, trust or existing Master configuration was changed."
    );
    Ok(())
}

fn create_claude_config(path: &Path, raw: &[u8]) -> Result<()> {
    ensure!(
        path.is_absolute(),
        "Claude MCP configuration path must be absolute"
    );
    let parent = path.parent().context("Missing Claude MCP parent")?;
    for ancestor in parent.ancestors() {
        ensure!(
            !fs::symlink_metadata(ancestor)?.file_type().is_symlink(),
            "Claude MCP configuration ancestors must not be symlinks"
        );
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | DIRECTORY)
        .open(parent)?;
    let metadata = dir.metadata()?;
    ensure!(
        metadata.uid() == fs::metadata("/proc/self")?.uid() && metadata.mode() & 0o077 == 0,
        "Claude MCP directory must be private and owned"
    );
    let anchored = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
    let target = anchored.join(path.file_name().context("Missing Claude MCP filename")?);
    let nonce = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
    let temporary = anchored.join(format!(".claude-mcp-{}.tmp", nonce.trim()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(NOFOLLOW)
        .open(&temporary)?;
    let created = file.metadata()?;
    let result = (|| -> Result<()> {
        file.write_all(raw)?;
        file.sync_all()?;
        ensure!(
            same_file(&metadata, &fs::symlink_metadata(parent)?),
            "Claude MCP directory changed during installation"
        );
        ensure!(
            same_file(&file.metadata()?, &fs::symlink_metadata(&temporary)?),
            "Claude MCP temporary file was replaced"
        );
        fs::hard_link(&temporary, &target).context(
            "Claude MCP destination must be a new file; existing files are never overwritten",
        )?;
        dir.sync_all()?;
        Ok(())
    })();
    if fs::symlink_metadata(&temporary).is_ok_and(|current| same_file(&created, &current)) {
        fs::remove_file(&temporary)?;
        dir.sync_all()?;
    }
    result
}

pub fn install() -> Result<()> {
    let path = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
        .join(".omp/profiles/muxscope-master/agent/mcp.json");
    let executable = std::env::current_exe()?;
    if install_at(&path, &executable)? {
        println!("Installed stable muxscope Master MCP command.");
    } else {
        println!("Master MCP configuration absent or already current; unchanged.");
    }
    Ok(())
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn unchanged(a: &Metadata, b: &Metadata) -> bool {
    same_file(a, b)
        && a.len() == b.len()
        && a.mode() == b.mode()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

fn open_config(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(path)?)
}

// Explicit path seam for fixtures; the CLI never accepts arbitrary profile paths.
fn install_at(path: &Path, executable: &Path) -> Result<bool> {
    // Never create a profile, and reject even dangling symlinks, including ancestors.
    for component in path.ancestors() {
        match fs::symlink_metadata(component) {
            Ok(metadata) => ensure!(
                !metadata.file_type().is_symlink(),
                "Master MCP path must not contain symlinks"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let parent = path.parent().context("Master MCP path has no parent")?;
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | DIRECTORY)
        .open(parent)?;
    let owner = fs::metadata("/proc/self")?.uid();
    let dir_metadata = directory.metadata()?;
    ensure!(
        dir_metadata.uid() == owner && dir_metadata.mode() & 0o022 == 0,
        "Master MCP directory must be owned by this user and not writable by others"
    );
    let anchored = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
    let target = anchored.join(
        path.file_name()
            .context("Master MCP path has no filename")?,
    );
    let mut file = open_config(&target)?;
    let original = file.metadata()?;
    ensure!(
        original.is_file()
            && original.uid() == owner
            && original.nlink() == 1
            && original.mode() & 0o022 == 0,
        "Master MCP configuration must be a user-owned regular file, not writable by others or hard-linked"
    );
    let mut raw = Vec::new();
    file.read_to_end(&mut raw)?;
    let mut value: Value = serde_json::from_slice(&raw)
        .context("Master MCP configuration must contain strict JSON")?;
    let command = value
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .and_then(|servers| servers.get_mut("muxscope"))
        .and_then(Value::as_object_mut)
        .and_then(|server| server.get_mut("command"))
        .context("Master MCP configuration lacks mcpServers.muxscope.command")?;
    let installed = executable
        .to_str()
        .context("Installed executable path must be UTF-8")?;
    let current = command
        .as_str()
        .context("Master MCP command must be a string")?;
    if current == installed {
        return Ok(false);
    }
    ensure!(
        current == SOURCE_COMMAND,
        "Refusing to change an unrecognized Master MCP command"
    );
    *command = Value::String(installed.to_owned());
    let nonce = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
    let backup = anchored.join(format!("mcp.json.muxscope-{}.bak", nonce.trim()));
    let temporary = anchored.join(format!(".mcp.muxscope-{}.tmp", nonce.trim()));
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(NOFOLLOW)
        .open(&temporary)?;
    let created = output.metadata()?;
    let result = (|| -> Result<()> {
        serde_json::to_writer_pretty(&mut output, &value)?;
        output.write_all(b"\n")?;
        output.sync_all()?;
        let mut saved = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(NOFOLLOW)
            .open(&backup)?;
        saved.write_all(&raw)?;
        saved.sync_all()?;
        // Anchor writes to the opened directory and refuse concurrent replacement/edit.
        ensure!(
            same_file(&dir_metadata, &fs::symlink_metadata(parent)?),
            "Master MCP directory changed during installation"
        );
        let mut current = open_config(&target)?;
        ensure!(
            unchanged(&original, &current.metadata()?),
            "Master MCP configuration changed during installation"
        );
        let mut current_raw = Vec::new();
        current.read_to_end(&mut current_raw)?;
        ensure!(
            raw == current_raw && unchanged(&original, &current.metadata()?),
            "Master MCP configuration changed during installation"
        );
        ensure!(
            unchanged(&original, &fs::symlink_metadata(&target)?),
            "Master MCP configuration was replaced during installation"
        );
        ensure!(
            same_file(&created, &fs::symlink_metadata(&temporary)?),
            "Master MCP temporary file was replaced"
        );
        fs::rename(&temporary, &target)?;
        directory.sync_all()?;
        Ok(())
    })();
    if result.is_err()
        && fs::symlink_metadata(&temporary).is_ok_and(|metadata| same_file(&created, &metadata))
    {
        let _ = fs::remove_file(&temporary);
    }
    result?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn claude_explicit_config_is_private_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("native.json");
        let raw = br#"{"mcpServers":{"muxscope":{"type":"stdio","command":"/fixture/muxscope","args":["mcp"]}}}"#;
        create_claude_config(&path, raw).unwrap();
        assert_eq!(fs::read(&path).unwrap(), raw);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(create_claude_config(&path, b"changed").is_err());
        assert_eq!(fs::read(&path).unwrap(), raw);
        let link = dir.path().join("link.json");
        symlink(&path, &link).unwrap();
        assert!(create_claude_config(&link, b"changed").is_err());
        assert_eq!(fs::read(&path).unwrap(), raw);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let public = dir.path().join("public.json");
        assert!(create_claude_config(&public, raw).is_err());
        assert!(!public.exists());
    }

    fn fixture(command: Value) -> Value {
        json!({"unknown": {"keep": [1, true]}, "mcpServers": {
            "muxscope": {"command": command, "args": ["--socket", "/tmp/sock", "mcp"], "timeout": 90000, "extra": "keep"},
            "other": {"command": "other", "env": {"SECRET": "fixture-only"}}
        }})
    }

    #[test]
    fn preservation_private_backup_and_inode_idempotence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let mut expected = fixture(json!(SOURCE_COMMAND));
        let raw = serde_json::to_vec(&expected).unwrap();
        fs::write(&path, &raw).unwrap();
        let old = fs::metadata(&path).unwrap();
        let installed = Path::new("/fixture/bin/muxscope");
        assert!(install_at(&path, installed).unwrap());
        expected["mcpServers"]["muxscope"]["command"] = json!(installed);
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
            expected
        );
        let replaced = fs::metadata(&path).unwrap();
        assert!(!same_file(&old, &replaced));
        assert_eq!(replaced.permissions().mode() & 0o777, 0o600);
        let backups: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|entry| entry.extension().is_some_and(|ext| ext == "bak"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), raw);
        assert_eq!(fs::metadata(&backups[0]).unwrap().mode() & 0o777, 0o600);
        assert!(!install_at(&path, installed).unwrap());
        assert!(unchanged(&replaced, &fs::metadata(&path).unwrap()));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn refuses_foreign_malformed_and_symlink_without_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let installed = Path::new("/fixture/bin/muxscope");
        for raw in [
            b"{broken".to_vec(),
            b"{}".to_vec(),
            serde_json::to_vec(&fixture(json!("/foreign/muxscope"))).unwrap(),
            serde_json::to_vec(&fixture(json!(42))).unwrap(),
        ] {
            fs::write(&path, &raw).unwrap();
            let before = fs::metadata(&path).unwrap();
            assert!(install_at(&path, installed).is_err());
            assert_eq!(fs::read(&path).unwrap(), raw);
            assert!(unchanged(&before, &fs::metadata(&path).unwrap()));
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
        fs::remove_file(&path).unwrap();
        let real = dir.path().join("real.json");
        let raw = serde_json::to_vec(&fixture(json!(SOURCE_COMMAND))).unwrap();
        fs::write(&real, &raw).unwrap();
        symlink(&real, &path).unwrap();
        assert!(install_at(&path, installed).is_err());
        assert_eq!(fs::read(&real).unwrap(), raw);
        fs::remove_file(&real).unwrap();
        assert!(install_at(&path, installed).is_err());
    }

    #[test]
    fn refuses_linked_or_writable_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let raw = serde_json::to_vec(&fixture(json!(SOURCE_COMMAND))).unwrap();
        fs::write(&path, &raw).unwrap();
        let installed = Path::new("/fixture/bin/muxscope");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(install_at(&path, installed).is_err());
        assert_eq!(fs::read(&path).unwrap(), raw);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let alias = dir.path().join("alias.json");
        fs::hard_link(&path, &alias).unwrap();
        assert!(install_at(&path, installed).is_err());
        assert_eq!(fs::read(&path).unwrap(), raw);
        fs::remove_file(&alias).unwrap();
        let link = dir.path().join("linked-directory");
        symlink(dir.path(), &link).unwrap();
        assert!(install_at(&link.join("mcp.json"), installed).is_err());
        assert_eq!(fs::read(&path).unwrap(), raw);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn missing_profile_is_not_created() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            !install_at(
                &dir.path().join("absent/agent/mcp.json"),
                Path::new("/fixture/bin/muxscope")
            )
            .unwrap()
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
