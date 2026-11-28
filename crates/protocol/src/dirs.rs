//! Where Vendetta's own folders come from: `HOME` and the XDG variables, and
//! `VENDETTA_CONFIG`. Every path of Vendetta's own state, config, runtime, or
//! data reads them through [`var_os`].
//!
//! In a test executable (built with the `isolated-dirs` feature, which every
//! crate's dev-dependencies turn on) they are never the inherited ones: each
//! test process gets its own folders under the temporary directory, so no
//! unit test reads or writes the user's real worker, coordinator, or config.
//! Cargo unifies that feature into the binaries a test build makes beside its
//! tests (`target/debug/vendetta`), which integration tests run with folders
//! of their own: only an executable cargo names as a test's (`NAME-HASH`)
//! is isolated. A check that set its own folders for a test executable, as
//! the chat smokes do, says so with `VENDETTA_TEST_DIRS=inherit`.

use std::ffi::OsString;

/// What a check sets, with `inherit`, to give a test executable its own folders.
pub const TEST_DIRS_ENV: &str = "VENDETTA_TEST_DIRS";

/// The value of `name`, one of the variables Vendetta's folders come from.
pub fn var_os(name: &str) -> Option<OsString> {
    #[cfg(any(test, feature = "isolated-dirs"))]
    if isolated::here() && std::env::var_os(TEST_DIRS_ENV).is_none_or(|value| value != "inherit") {
        return isolated::var_os(name);
    }
    std::env::var_os(name)
}

#[cfg(any(test, feature = "isolated-dirs"))]
mod isolated {
    use std::{ffi::OsString, os::unix::fs::DirBuilderExt, path::PathBuf, sync::OnceLock};

    /// Whether this process is a test executable: cargo names each
    /// `NAME-HASH`, sixteen hex digits, and no binary target so.
    pub(super) fn here() -> bool {
        static HERE: OnceLock<bool> = OnceLock::new();
        *HERE.get_or_init(|| {
            std::env::current_exe().ok().is_some_and(|exe| {
                exe.file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.rsplit_once('-'))
                    .is_some_and(|(_, hash)| {
                        hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            })
        })
    }

    /// This process's root: `$TMPDIR/vendetta-unit-UID/PID`, made private once.
    fn root() -> &'static PathBuf {
        static ROOT: OnceLock<PathBuf> = OnceLock::new();
        ROOT.get_or_init(|| {
            // SAFETY: getuid takes no arguments and cannot fail.
            let uid = unsafe { libc::getuid() };
            let root = std::env::temp_dir()
                .join(format!("vendetta-unit-{uid}"))
                .join(std::process::id().to_string());
            for folder in ["home", "state", "config", "runtime", "data"] {
                let _ = std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(root.join(folder));
            }
            root
        })
    }

    pub(super) fn var_os(name: &str) -> Option<OsString> {
        let folder = match name {
            "HOME" => "home",
            "XDG_STATE_HOME" => "state",
            "XDG_CONFIG_HOME" => "config",
            "XDG_RUNTIME_DIR" => "runtime",
            "XDG_DATA_HOME" => "data",
            // The user's chosen config file is theirs, never a test's.
            "VENDETTA_CONFIG" => return None,
            other => return std::env::var_os(other),
        };
        Some(root().join(folder).into_os_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_never_reaches_the_users_folders() {
        assert!(
            isolated::here(),
            "{:?} is no test executable",
            std::env::current_exe()
        );
        let home = std::env::var_os("HOME").unwrap_or_default();
        for name in [
            "HOME",
            "XDG_STATE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_RUNTIME_DIR",
            "XDG_DATA_HOME",
        ] {
            let value = var_os(name).unwrap();
            let path = std::path::Path::new(&value);
            assert!(path.starts_with(std::env::temp_dir()), "{name}: {value:?}");
            assert!(
                path.is_dir() && path != std::path::Path::new(&home),
                "{name}"
            );
            assert_eq!(
                var_os(name),
                Some(value),
                "{name} is the same for the process"
            );
        }
        assert_eq!(var_os("VENDETTA_CONFIG"), None);
        assert!(crate::state_directory().starts_with(std::env::temp_dir()));
        assert!(
            crate::runtime_directory()
                .unwrap()
                .starts_with(std::env::temp_dir())
        );
        assert!(crate::config_path(None).0.starts_with(std::env::temp_dir()));
        assert!(crate::data_directory().starts_with(std::env::temp_dir()));
    }

    #[test]
    fn every_crate_on_this_one_isolates_its_tests() {
        let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut manifests = vec![workspace.join("Cargo.toml")];
        for group in ["apps", "crates", "plugins"] {
            for entry in std::fs::read_dir(workspace.join(group)).unwrap().flatten() {
                manifests.push(entry.path().join("Cargo.toml"));
            }
        }
        let mut checked = 0;
        for manifest in manifests.iter().filter(|path| path.is_file()) {
            let text = std::fs::read_to_string(manifest).unwrap();
            let table: toml::Table = toml::from_str(&text).unwrap();
            if !table
                .get("dependencies")
                .is_some_and(|d| d.get("vendetta-protocol").is_some())
            {
                continue;
            }
            let dev = &table["dev-dependencies"]["vendetta-protocol"]["features"];
            assert!(
                dev.as_array().is_some_and(|features| features
                    .iter()
                    .any(|f| f.as_str() == Some("isolated-dirs"))),
                "{}: its dev-dependencies give vendetta-protocol the isolated-dirs feature",
                manifest.display()
            );
            checked += 1;
        }
        assert!(checked > 40, "{checked} crates");
    }
}
