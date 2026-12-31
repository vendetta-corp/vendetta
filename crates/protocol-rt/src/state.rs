//! Per-user state, runtime, and notification directories, atomic private files, and sockets.

use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions, TryLockError},
    io::Read,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

// State files must never follow a symlink supplied by another process.
const NOFOLLOW: i32 = libc::O_NOFOLLOW;

/// The user's private directory for sockets and other files of the session:
/// `$XDG_RUNTIME_DIR`. macOS has none, and its temporary directory is long
/// for a socket's path and cleaned; there it is the state root,
/// `$XDG_STATE_HOME` or `~/.local/state`.
pub fn runtime_directory() -> Option<PathBuf> {
    crate::dirs::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            cfg!(target_os = "macos")
                .then(|| state_directory().parent().map(PathBuf::from))
                .flatten()
        })
}

/// Where native bridges keep their records, which each helper rewrites
/// every few seconds as its heartbeat and which name live processes alone:
/// the runtime folder's `vendetta/native/{state key}`, in memory, so beats
/// never wear the disk and a full disk never stops them; the state root
/// where there is no runtime folder.
pub fn records_directory() -> PathBuf {
    let state = state_directory();
    match runtime_directory() {
        Some(runtime) => runtime
            .join("vendetta/native")
            .join(vendetta_protocol::state_key(&state)),
        None => state,
    }
}

/// The worker's control socket, private to the current user. One worker
/// serves each state directory.
pub fn socket_path() -> Result<PathBuf> {
    let runtime =
        runtime_directory().context("XDG_RUNTIME_DIR is required for the control socket")?;
    Ok(vendetta_protocol::socket_path_in(
        &runtime,
        &state_directory(),
    ))
}

/// Vendetta's per-user state root: `$XDG_STATE_HOME/vendetta`, else
/// `$HOME/.local/state/vendetta`.
pub fn state_directory() -> PathBuf {
    state_root(
        crate::dirs::var_os("XDG_STATE_HOME"),
        crate::dirs::var_os("HOME"),
    )
}

/// The state root of a process with `environment`, as
/// [`crate::process::environment`] reads it: where its hooks report. `None`
/// when the environment names neither variable.
pub fn state_directory_of(environment: &[u8]) -> Option<PathBuf> {
    let variable = |name: &[u8]| {
        environment.split(|byte| *byte == 0).find_map(|entry| {
            let value = entry.strip_prefix(name)?.strip_prefix(b"=")?;
            Some(OsStr::from_bytes(value).to_owned())
        })
    };
    let (state, home) = (variable(b"XDG_STATE_HOME"), variable(b"HOME"));
    (state.is_some() || home.is_some()).then(|| state_root(state, home))
}

fn state_root(state: Option<OsString>, home: Option<OsString>) -> PathBuf {
    state
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home.unwrap_or_default()).join(".local/state"))
        .join("vendetta")
}

/// Where the notification worker, plugins' checkpoints, and deletion
/// requests live.
pub fn notifications_directory() -> PathBuf {
    state_directory().join("notifications")
}

/// Where the worker keeps the files that messages gave its agents.
pub fn agent_files() -> PathBuf {
    vendetta_protocol::media_folder(&notifications_directory().join("worker-files.json"))
}

/// What the names of those begin with that are for the agent of conversation `session` of
/// `harness`, and no other's do: by it a harness knows what its agent may read.
pub fn agent_files_prefix(harness: &str, session: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("{harness}:{session}").as_bytes());
    let digest: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("{digest}-")
}

/// Vendetta's state root and, where there is one, the runtime folder's
/// `vendetta`, each made this user's and 0700: created so when missing, and
/// one of this user's that others can open is closed again. The worker runs
/// it as it starts.
pub fn keep_state_private() -> Result<()> {
    private_state_directory(&state_directory())?;
    if let Some(runtime) = runtime_directory() {
        private_state_directory(&runtime.join("vendetta"))?;
        private_state_directory(&records_directory())?;
    }
    Ok(())
}

/// Makes `dir` private: created 0700 when missing, set back to 0700 when it
/// is this user's but others can open it. A link, a file, or another user's
/// folder is refused, naming what is wrong.
pub fn private_state_directory(dir: &Path) -> Result<()> {
    match make_private(dir)? {
        Some(problem) => anyhow::bail!("State folder {} {problem}", dir.display()),
        None => Ok(()),
    }
}

/// [`private_state_directory`], refused with `refusal`.
pub fn private_directory(dir: &Path, refusal: &str) -> Result<()> {
    ensure!(make_private(dir)?.is_none(), "{refusal}");
    Ok(())
}

/// Creates `dir` 0700 when missing and closes one of this user's to others:
/// what keeps it from being private, if anything is left.
fn make_private(dir: &Path) -> Result<Option<String>> {
    use std::os::unix::fs::PermissionsExt;
    match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(error).with_context(|| format!("Create state folder {}", dir.display()));
        }
        _ => {}
    }
    let mut meta = fs::symlink_metadata(dir)
        .with_context(|| format!("Read state folder {}", dir.display()))?;
    if is_ours(&meta) && meta.mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("Make state folder {} private", dir.display()))?;
        meta = fs::symlink_metadata(dir)
            .with_context(|| format!("Read state folder {}", dir.display()))?;
    }
    Ok(not_private(&meta))
}

fn is_ours(meta: &fs::Metadata) -> bool {
    meta.is_dir() && !meta.file_type().is_symlink() && meta.uid() == crate::process::uid()
}

/// What keeps a state folder from being private, if anything.
fn not_private(meta: &fs::Metadata) -> Option<String> {
    let uid = crate::process::uid();
    if meta.file_type().is_symlink() {
        Some("is a symlink; it must be a real folder".into())
    } else if !meta.is_dir() {
        Some("is not a folder".into())
    } else if meta.uid() != uid {
        Some(format!("is owned by user {}, not you ({uid})", meta.uid()))
    } else if meta.mode() & 0o077 != 0 {
        Some(format!(
            "has mode {:04o}; it must be private: chmod 700 it",
            meta.mode() & 0o7777
        ))
    } else {
        None
    }
}

/// Open a private regular file in a state directory without following links.
pub fn open_state_file(dir: &Path, name: &str, create: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(NOFOLLOW)
        .open(dir.join(name))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == fs::metadata(dir)?.uid() && meta.mode() & 0o077 == 0,
        "Notification state files must be private regular files owned by you"
    );
    Ok(file)
}

/// The bytes of private state file `name` in `dir` (see [`open_state_file`]),
/// `None` when it is missing; `too_large` when it holds more than `max_bytes`.
pub fn read_state(
    dir: &Path,
    name: &str,
    max_bytes: u64,
    too_large: impl std::fmt::Display,
) -> Result<Option<Vec<u8>>> {
    let file = match open_state_file(dir, name, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut raw)?;
    ensure!(raw.len() as u64 <= max_bytes, "{too_large}");
    Ok(Some(raw))
}

/// [`read_state`] parsed as JSON, `invalid` when it does not parse; the
/// default when the file is missing.
pub fn load_state<T: DeserializeOwned + Default>(
    dir: &Path,
    name: &str,
    max_bytes: u64,
    too_large: impl std::fmt::Display,
    invalid: impl std::fmt::Display,
) -> Result<T> {
    match read_state(dir, name, max_bytes, too_large)? {
        Some(raw) => serde_json::from_slice(&raw).with_context(|| invalid.to_string()),
        None => Ok(T::default()),
    }
}

/// What a state file was when read: its device, inode, size, mode, owner,
/// and change and modification times. [`write_state`] renames a new file
/// in, so every save gives a new inode, whatever the clock's grain.
type FileStamp = Option<(u64, u64, u64, u32, u32, i64, i64, i64, i64)>;

fn file_stamp(path: &Path) -> FileStamp {
    let meta = fs::symlink_metadata(path).ok()?;
    Some((
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mode(),
        meta.uid(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ))
}

/// [`load_state`] of one file, parsed again only when [`FileStamp`] changes:
/// for small files read many times a second, such as the projects and
/// requested names. Only files saved with [`write_state`]; errors are not kept.
pub struct StateCache<T>(std::sync::Mutex<Option<(PathBuf, FileStamp, std::sync::Arc<T>)>>);

impl<T: DeserializeOwned + Default + Clone> StateCache<T> {
    pub const fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    /// See [`load_state`].
    pub fn load(
        &self,
        dir: &Path,
        name: &str,
        max_bytes: u64,
        too_large: impl std::fmt::Display,
        invalid: impl std::fmt::Display,
    ) -> Result<T> {
        self.shared(dir, name, max_bytes, too_large, invalid)
            .map(std::sync::Arc::unwrap_or_clone)
    }

    /// [`Self::load`] without a copy: for a large file read many times a second.
    pub fn shared(
        &self,
        dir: &Path,
        name: &str,
        max_bytes: u64,
        too_large: impl std::fmt::Display,
        invalid: impl std::fmt::Display,
    ) -> Result<std::sync::Arc<T>> {
        let path = dir.join(name);
        let stamp = file_stamp(&path);
        if let Some((cached, known, value)) = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            && *cached == path
            && *known == stamp
        {
            return Ok(value.clone());
        }
        let value: std::sync::Arc<T> =
            std::sync::Arc::new(load_state(dir, name, max_bytes, too_large, invalid)?);
        // Stamped before the read: a save during it leaves a newer stamp.
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((path, stamp, value.clone()));
        Ok(value)
    }
}

impl<T: DeserializeOwned + Default + Clone> Default for StateCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

pub use vendetta_safe_fs::Atomic;

/// Writes `raw` to a new file named for `temporary`, and renames it over
/// `destination`, in the same folder; removes it when any step fails. Its
/// name is this process's and this write's alone (`temporary`, then the pid
/// and a count), so a temporary a crash left, or another writer's, never
/// blocks a write. It is created new, so never through a link.
pub fn write_atomic(temporary: &Path, destination: &Path, raw: &[u8], how: Atomic) -> Result<()> {
    Ok(vendetta_safe_fs::write_atomic(
        temporary,
        destination,
        raw,
        how,
    )?)
}

/// [`write_atomic`] with [`Atomic::PRIVATE`] into `dir`: `name`, through
/// the temporary `temporary` beside it.
pub fn write_state(dir: &Path, name: &str, temporary: &str, raw: &[u8]) -> Result<()> {
    write_atomic(&dir.join(temporary), &dir.join(name), raw, Atomic::PRIVATE)
}

/// Writes `raw` to `path` whole, replacing it, private to this user: its
/// folder made 0700 when missing, through a temporary beside it
/// ([`write_atomic`] with [`Atomic::PRIVATE`]).
pub fn write_private(path: &Path, raw: &[u8]) -> Result<()> {
    vendetta_safe_fs::write_private(path, raw).with_context(|| format!("Write {}", path.display()))
}

/// `path`'s JSON, a private state file of at most `max_bytes` ([`load_state`]):
/// the default when it is missing.
pub fn load_json<T: DeserializeOwned + Default>(path: &Path, max_bytes: u64) -> Result<T> {
    let (dir, name) = path
        .parent()
        .zip(path.file_name().and_then(OsStr::to_str))
        .with_context(|| format!("{} is no file's path", path.display()))?;
    load_state(
        dir,
        name,
        max_bytes,
        format!("{} is too large", path.display()),
        format!("Read {}", path.display()),
    )
}

/// Binds `path`, a socket only this process serves, mode 0600: a stale one
/// from an earlier run is replaced; one that answers means `what` runs
/// already, and is refused.
pub fn bind_private_socket(path: &Path, what: &str) -> Result<std::os::unix::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    if fs::symlink_metadata(path).is_ok() {
        ensure!(
            std::os::unix::net::UnixStream::connect(path).is_err(),
            "{what} runs already on {}",
            path.display()
        );
        fs::remove_file(path)?;
    }
    let listener = std::os::unix::net::UnixListener::bind(path)
        .with_context(|| format!("Bind {}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Try to take an exclusive lock on a state file. `None` means it is held.
pub fn lock_state_file(dir: &Path, name: &str) -> Result<Option<File>> {
    let file = open_state_file(dir, name, true)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Serializes worker start, stop, and offline recovery commands.
pub fn launch_lock(dir: &Path) -> Result<File> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(lock) = lock_state_file(dir, "launch.lock")? {
            return Ok(lock);
        }
        ensure!(
            Instant::now() < deadline,
            "Another notification start/stop command is still in progress"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_directory_is_made_once_and_accepted_on_every_later_run() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("a/b");
        private_directory(&dir, "refused").unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        // The next start finds it there.
        private_directory(&dir, "refused").unwrap();
        private_directory(&dir, "refused").unwrap();

        let file = temp.path().join("file");
        fs::write(&file, "").unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        for refused in [&file, &link] {
            let error = private_directory(refused, "refused").unwrap_err();
            assert_eq!(error.to_string(), "refused", "{}", refused.display());
        }
    }

    #[test]
    fn a_refused_state_folder_is_named_with_what_is_wrong() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("state");
        private_state_directory(&dir).unwrap();
        let file = temp.path().join("file");
        fs::write(&file, "").unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        for (refused, problem) in [
            (&file, "is not a folder"),
            (&link, "is a symlink; it must be a real folder"),
        ] {
            let error = private_state_directory(refused).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("State folder {} {problem}", refused.display())
            );
        }
    }

    #[test]
    fn a_state_folder_others_can_open_is_made_private_again() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let open = temp.path().join("open");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
        private_state_directory(&open).unwrap();
        assert_eq!(fs::metadata(&open).unwrap().mode() & 0o7777, 0o700);
        let other = temp.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o750)).unwrap();
        private_directory(&other, "refused").unwrap();
        assert_eq!(fs::metadata(&other).unwrap().mode() & 0o7777, 0o700);
    }

    #[test]
    fn the_state_root_a_plain_create_left_open_is_private_after_start() {
        use std::os::unix::fs::PermissionsExt;
        let root = state_directory();
        // What any folder made under the state root with the default umask leaves.
        fs::create_dir_all(root.join("made-elsewhere")).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        keep_state_private().unwrap();
        assert_eq!(fs::metadata(&root).unwrap().mode() & 0o7777, 0o700);
        let runtime = runtime_directory().unwrap().join("vendetta");
        assert_eq!(fs::metadata(&runtime).unwrap().mode() & 0o7777, 0o700);
        let records = records_directory();
        assert!(records.starts_with(runtime.join("native")));
        assert_eq!(fs::metadata(&records).unwrap().mode() & 0o7777, 0o700);
    }

    #[test]
    fn a_cached_state_file_is_parsed_again_after_each_save() {
        static CACHE: StateCache<Vec<u32>> = StateCache::new();
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        private_state_directory(dir).unwrap();
        let load = || CACHE.load(dir, "a.json", 64, "big", "bad").unwrap();
        assert!(load().is_empty());
        write_state(dir, "a.json", "a.tmp", b"[1]").unwrap();
        assert_eq!(load(), [1]);
        // Same size, same second: a new inode all the same.
        write_state(dir, "a.json", "a.tmp", b"[2]").unwrap();
        assert_eq!(load(), [2]);
        assert_eq!(load(), [2]);
        fs::remove_file(dir.join("a.json")).unwrap();
        assert!(load().is_empty());
    }

    #[test]
    fn state_files_are_written_whole_and_private_and_read_within_their_limit() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        private_state_directory(dir).unwrap();
        let missing: Vec<u8> = load_state(dir, "a.json", 8, "big", "bad").unwrap();
        assert!(missing.is_empty());
        write_state(dir, "a.json", ".a.tmp", b"[1,2]").unwrap();
        let mode = fs::metadata(dir.join("a.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!dir.join(".a.tmp").exists());
        assert_eq!(
            load_state::<Vec<u8>>(dir, "a.json", 8, "big", "bad").unwrap(),
            [1, 2]
        );
        let error = load_state::<Vec<u8>>(dir, "a.json", 4, "big", "bad").unwrap_err();
        assert_eq!(format!("{error:#}"), "big");
        write_state(dir, "a.json", ".a.tmp", b"nope").unwrap();
        let error = load_state::<Vec<u8>>(dir, "a.json", 8, "big", "bad").unwrap_err();
        assert!(format!("{error:#}").starts_with("bad: "), "{error:#}");
        // A temporary a crash left behind blocks no write.
        fs::write(dir.join(".a.tmp"), "stale").unwrap();
        write_state(dir, "a.json", ".a.tmp", b"[3]").unwrap();
        assert_eq!(
            load_state::<Vec<u8>>(dir, "a.json", 8, "big", "bad").unwrap(),
            [3]
        );
        // A failed write leaves the old file and no temporary.
        fs::create_dir(dir.join("b.json")).unwrap();
        fs::write(dir.join("b.json/x"), "").unwrap();
        assert!(write_state(dir, "b.json", ".b.tmp", b"[]").is_err());
        let left = |prefix: &str| {
            fs::read_dir(dir)
                .unwrap()
                .filter_map(|entry| entry.ok())
                .any(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        };
        assert!(!left(".b.tmp"));
        // A link where the temporary's name begins is never written through.
        std::os::unix::fs::symlink(dir.join("a.json"), dir.join(".c.tmp")).unwrap();
        write_state(dir, "c.json", ".c.tmp", b"[]").unwrap();
        assert_eq!(fs::read(dir.join("a.json")).unwrap(), b"[3]");
        assert_eq!(fs::read(dir.join("c.json")).unwrap(), b"[]");
    }

    #[test]
    fn a_process_state_root_resolves_from_its_environment_as_our_own_does() {
        let of = |environment: &[u8]| state_directory_of(environment);
        assert_eq!(
            of(b"HOME=/home/a\0PATH=/bin\0"),
            Some(PathBuf::from("/home/a/.local/state/vendetta"))
        );
        assert_eq!(
            of(b"HOME=/home/a\0XDG_STATE_HOME=/tmp/test/state\0"),
            Some(PathBuf::from("/tmp/test/state/vendetta"))
        );
        // The first assignment wins, as getenv finds it; a longer name is another.
        assert_eq!(
            of(b"XDG_STATE_HOME_X=/x\0HOME=/a\0HOME=/b\0"),
            Some(PathBuf::from("/a/.local/state/vendetta"))
        );
        assert_eq!(of(b"PATH=/bin\0"), None);
        assert_eq!(of(b""), None);
    }
}
