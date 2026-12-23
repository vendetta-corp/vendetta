//! Where Vendetta's own folders come from: `HOME` and the XDG variables, and
//! `VENDETTA_CONFIG`, as the thread's instance sees them (`vendetta_instance`).
//! Every path of Vendetta's own state, config, runtime, or data reads them
//! through [`var_os`].
//!
//! In a test executable they are never the inherited ones: each test process
//! gets its own folders under the temporary directory, so no unit test reads
//! or writes the user's real worker, coordinator, or config. Only an
//! executable cargo names as a test's (`NAME-HASH`) is isolated; binaries,
//! which integration tests run with folders of their own, are not. A check
//! that set its own folders for a test executable, as the chat smokes do,
//! says so with `VENDETTA_TEST_DIRS=inherit`.

use std::{ffi::OsString, path::PathBuf};

/// The config file a plugin reads and whether it was named explicitly. An
/// explicit path wins; otherwise `VENDETTA_CONFIG`, then the core's default
/// location, which may be absent.
pub fn config_path(explicit: Option<PathBuf>) -> (PathBuf, bool) {
    if let Some(path) =
        explicit.or_else(|| var_os(vendetta_protocol::CONFIG_ENV).map(PathBuf::from))
    {
        return (path, true);
    }
    let base = var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(var_os("HOME").unwrap_or_default()).join(".config"));
    (base.join("vendetta/config.toml"), false)
}

/// What a check sets, with `inherit`, to give a test executable its own folders.
pub const TEST_DIRS_ENV: &str = "VENDETTA_TEST_DIRS";

/// The value of `name`, one of the variables Vendetta's folders come from.
pub fn var_os(name: &str) -> Option<OsString> {
    // A worker of several in one test process has its own folders.
    if let Some(own) = vendetta_instance::own_var(name) {
        return own;
    }
    if isolated::here()
        && vendetta_instance::var_os(TEST_DIRS_ENV).is_none_or(|value| value != "inherit")
    {
        return isolated::var_os(name);
    }
    vendetta_instance::var_os(name)
}

/// This test process's own folder NAME, removed with its others as it ends:
/// the same whichever of its instances asks.
pub fn of_test_process(name: &str) -> PathBuf {
    isolated::root().join(name)
}

mod isolated {
    use std::{ffi::OsString, os::unix::fs::DirBuilderExt, path::PathBuf, sync::OnceLock};

    /// Whether this process is a test executable.
    pub(super) fn here() -> bool {
        static HERE: OnceLock<bool> = OnceLock::new();
        *HERE.get_or_init(|| {
            std::env::current_exe().ok().is_some_and(|exe| {
                exe.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(test_executable)
            })
        })
    }

    /// Whether `name` is a test executable's: cargo names each `NAME-HASH`,
    /// sixteen hex digits, and no binary target so. One a build replaced
    /// while it runs is still one, though the kernel names it `… (deleted)`.
    pub(super) fn test_executable(name: &str) -> bool {
        name.trim_end_matches(" (deleted)")
            .rsplit_once('-')
            .is_some_and(|(_, hash)| {
                hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    }

    /// This process's root: `$TMPDIR/vendetta-unit-UID/PID`, made private once
    /// and removed as the process exits. One left by an earlier process of
    /// this pid, as a killed one leaves it, is removed first: a test never
    /// starts on another's state.
    pub(super) fn root() -> &'static PathBuf {
        static ROOT: OnceLock<PathBuf> = OnceLock::new();
        extern "C" fn remove() {
            if let Some(root) = ROOT.get() {
                let _ = std::fs::remove_dir_all(root);
            }
        }
        ROOT.get_or_init(|| {
            // SAFETY: getuid takes no arguments and cannot fail.
            let uid = unsafe { libc::getuid() };
            let root = std::env::temp_dir()
                .join(format!("vendetta-unit-{uid}"))
                .join(std::process::id().to_string());
            prepare(&root);
            if let Some(parent) = root.parent() {
                sweep(parent);
            }
            // SAFETY: `remove` is a plain function that runs once at exit.
            unsafe { libc::atexit(remove) };
            root
        })
    }

    /// Removes the folders of processes that ended without removing theirs,
    /// as a killed one does: one per pid, never reused.
    pub(super) fn sweep(parent: &std::path::Path) {
        let Ok(entries) = std::fs::read_dir(parent) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
                continue;
            };
            if !crate::process::alive(pid) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    /// Makes `root`'s folders afresh, empty and private.
    pub(super) fn prepare(root: &std::path::Path) {
        let _ = std::fs::remove_dir_all(root);
        for folder in ["home", "state", "config", "runtime", "data"] {
            let _ = std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(root.join(folder));
        }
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
            other => return vendetta_instance::var_os(other),
        };
        Some(root().join(folder).into_os_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_process_starts_on_empty_folders_whatever_an_earlier_one_of_its_pid_left() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("4242");
        let left = root.join("state/vendetta/history");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join("fixture.json"), "[]").unwrap();
        isolated::prepare(&root);
        assert!(!root.join("state/vendetta").exists());
        for folder in ["home", "state", "config", "runtime", "data"] {
            assert!(root.join(folder).is_dir(), "{folder}");
        }
        // Another process's, ended without removing them: swept; a running
        // one's stays.
        let ended = dir.path().join(u32::MAX.to_string());
        let running = dir.path().join(std::process::id().to_string());
        isolated::prepare(&ended);
        isolated::prepare(&running);
        isolated::sweep(dir.path());
        assert!(!ended.exists() && running.is_dir());
    }

    #[test]
    fn a_test_executable_a_build_replaced_is_still_one() {
        for name in [
            "vendetta-0528602243055eb7",
            "vendetta-0528602243055eb7 (deleted)",
        ] {
            assert!(isolated::test_executable(name), "{name}");
        }
        for name in [
            "vendetta",
            "vendetta-tui",
            "vendetta (deleted)",
            "vendetta-05286022",
        ] {
            assert!(!isolated::test_executable(name), "{name}");
        }
    }

    #[test]
    fn a_test_never_reaches_the_users_folders() {
        assert!(
            isolated::here(),
            "{:?} is no test executable",
            std::env::current_exe()
        );
        let home = vendetta_instance::var_os("HOME").unwrap_or_default();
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
        // What the process removes as it ends holds its sockets too.
        let root = std::path::PathBuf::from(var_os("HOME").unwrap());
        assert_eq!(
            of_test_process("loopback").parent(),
            root.parent(),
            "a folder outside the ones removed"
        );
    }
}
