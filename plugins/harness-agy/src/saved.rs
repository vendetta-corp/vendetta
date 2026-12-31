//! The database agy goes on with a conversation from (`conversations/ID.db`, SQLite in WAL mode): as
//! a file to copy, whole and at rest, and whether the agy here can read one of another computer's.
//!
//! What agy writes stays in the log beside the database until it ends. While that holds anything, a
//! copy is made by SQLite's own backup, once nothing was written for [`QUIET`] or no agy has the
//! conversation open. The database itself is only ever read.

use crate::{
    TRANSCRIPT,
    cached::{self, Cached},
    index,
    keep::start,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use vendetta_harness::SessionState;
use vendetta_protocol::rpc::homes::ChatState;

/// agy's folder of them, and what the name of a copied one begins with.
const FOLDER: &str = "conversations";

/// How long nothing is written before a copy is made beside a running agy: several steps of a turn
/// are one copy then.
const QUIET: Duration = Duration::from_secs(60);

/// The largest that is copied: every turn sends most of it again. The largest of a hundred real ones
/// had 48 MB.
const LARGEST: u64 = 128_000_000;

/// How long a read waits on agy's lock.
const BUSY: Duration = Duration::from_millis(200);

/// Where the copies lie, below Vendetta's state folder: what is there goes with its chat.
const COPIES: &str = "transcripts/agy";

/// The one that writes them is asked for with every look at a chat, the one that is to read them
/// once a chat comes, often just after an update.
static WRITES: Cached = Cached::new(|| cached::run(&["--version"]), Duration::from_secs(600));
static READS: Cached = Cached::new(|| cached::run(&["--version"]), Duration::from_secs(5));

/// The version of the agy here; empty when it can't be told.
fn version(of: &'static Cached) -> String {
    of.renew();
    let said = of.get().map(|read| read.text).unwrap_or_default();
    said.split_whitespace().next().unwrap_or_default().into()
}

fn name(id: &str) -> String {
    format!("{FOLDER}/{id}.db")
}

fn beside(database: &Path, end: &str) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(end);
    name.into()
}

fn plain(path: &Path) -> Option<fs::Metadata> {
    fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)
}

/// The number agy gives the form of its database (`PRAGMA user_version`), from its header; none of
/// what is no database.
fn format(database: &Path) -> Option<u64> {
    let mut header = [0; 64];
    let file = vendetta_safe_fs::open_regular(database).ok()?;
    file.take(64).read_exact(&mut header).ok()?;
    let number = header[60..64].try_into().ok().map(u32::from_be_bytes)?;
    header
        .starts_with(b"SQLite format 3\0")
        .then_some(number.into())
}

/// What conversation `id` with this `transcript` goes on from; none without a database.
pub(crate) fn state(transcript: &Path, id: &str) -> Option<SessionState> {
    // `brain/ID/.system_generated/logs/` in agy's folder.
    let database = transcript.ancestors().nth(5)?.join(name(id));
    let size =
        plain(&database)?.len() + plain(&beside(&database, "-wal")).map_or(0, |log| log.len());
    let too_large = size > LARGEST;
    let copies = copies();
    sweep(&database, &copies);
    let file = match too_large {
        true => None,
        false => at_rest(&database, &copies, id).unwrap_or_else(|error| {
            eprintln!("agy: a conversation's database could not be copied: {error:#}");
            None
        }),
    };
    Some(SessionState {
        state: ChatState {
            name: name(id),
            format: format(file.as_deref().unwrap_or(&database)).unwrap_or_default(),
            version: version(&WRITES),
            too_large,
        },
        file,
    })
}

fn copies() -> PathBuf {
    vendetta_protocol_rt::state_directory().join(COPIES)
}

/// The database itself while its log is empty, else a copy; none while it is written.
fn at_rest(database: &Path, copies: &Path, id: &str) -> Result<Option<PathBuf>> {
    let copy = copies.join(format!("{id}.db"));
    let log = plain(&beside(database, "-wal")).filter(|log| log.len() > 0);
    let Some(log) = log else {
        remove(&copy)?;
        return Ok(format(database).map(|_| database.to_owned()));
    };
    // What is written after this is newer than the copy says, and makes it be made again.
    let written = log.modified()?.max(fs::metadata(database)?.modified()?);
    if plain(&copy).is_some_and(|copy| copy.modified().is_ok_and(|at| at == written)) {
        return Ok(Some(copy.canonicalize()?));
    }
    let quiet = SystemTime::now()
        .duration_since(written)
        .unwrap_or_default();
    if quiet < vendetta_protocol::timer("AGY_DATABASE_QUIET", QUIET) && start::alone(id).is_err() {
        return Ok(None);
    }
    vendetta_protocol_rt::private_state_directory(copies)?;
    back_up(database, &copy, written)?;
    Ok(Some(copy.canonicalize()?))
}

fn remove(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Removes the copies of conversations that are gone.
fn sweep(database: &Path, copies: &Path) {
    let Some(folder) = database.parent() else {
        return;
    };
    for copy in fs::read_dir(copies).into_iter().flatten().flatten() {
        if !folder.join(copy.file_name()).exists() {
            let _ = fs::remove_file(copy.path());
        }
    }
}

/// Has all of `database` as it is at one moment in `copy`, which says it is of `written`.
fn back_up(database: &Path, copy: &Path, written: SystemTime) -> Result<()> {
    let part = beside(copy, ".part");
    remove(&part)?;
    let made = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)?;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let from = Connection::open_with_flags(database, flags)?;
    from.busy_timeout(BUSY)?;
    let mut to = Connection::open(&part)?;
    // One that is cut off is made again: it needs no journal.
    to.pragma_update(None, "journal_mode", "OFF")?;
    to.pragma_update(None, "synchronous", "OFF")?;
    let step = Backup::new(&from, &mut to)?.step(-1)?;
    ensure!(step == StepResult::Done, "agy has it locked");
    to.close().map_err(|(_, error)| error)?;
    made.set_modified(written)?;
    made.sync_all()?;
    fs::rename(&part, copy).context("Its copy can't be put in place")
}

/// Refuses a database that agy here can't read, as it opens none of a later form than its own, and
/// any while one has conversation `id` open: it would write on in the one that is replaced.
pub(crate) fn takes(id: &str, state: Option<&ChatState>) -> Result<()> {
    let state = state.context(
        "The copy has no database of this Antigravity chat, which it goes on from: open it where it is, then try again",
    )?;
    let own = index::data_dir(None).map(|data| data.join(FOLDER));
    readable(state, &version(&READS), own.as_deref())?;
    match start::holder(id) {
        Some(pid) => bail!(
            "Antigravity (process {pid}) has this chat open on the computer it is to go to. Close it there, then try again"
        ),
        None => Ok(()),
    }
}

/// Whether the agy `here`, whose own databases are in the folder `own`, reads one of that `state`.
fn readable(state: &ChatState, here: &str, own: Option<&Path>) -> Result<()> {
    let not_older = !state.version.is_empty()
        && !here.is_empty()
        && start::numbers(here) >= start::numbers(&state.version);
    // An older agy whose own ones have that form reads it too.
    let known = || {
        let own = own.and_then(|folder| fs::read_dir(folder).ok());
        (own.into_iter().flatten().flatten())
            .filter(|file| file.path().extension().is_some_and(|end| end == "db"))
            .any(|file| format(&file.path()).is_some_and(|format| format >= state.format))
    };
    ensure!(
        not_older || known(),
        "The chat is from Antigravity {}, and the computer it is to go to has {}. Run `agy update` there, then try again",
        or_unknown(&state.version),
        or_unknown(here),
    );
    Ok(())
}

fn or_unknown(version: &str) -> &str {
    if version.is_empty() {
        "of an unknown version"
    } else {
        version
    }
}

/// Where a file of conversation `id` goes, whose transcripts are below `root`.
pub(crate) fn place(root: &Path, file: &Path, id: &str) -> Option<PathBuf> {
    if file == Path::new(&name(id)) {
        return Some(root.parent()?.join(file));
    }
    let logs = Path::new(".system_generated/logs");
    // Beside the transcript only what agy made: its plans and pictures.
    let its = file == logs.join(TRANSCRIPT)
        || file.starts_with(logs.join("media"))
        || file.components().count() == 1;
    its.then(|| root.join(id).join(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "b4cd545d-0000-4000-8000-000000000001";

    /// agy's folder with a database that a connection still has open, as agy does.
    fn written(folder: &Path) -> (PathBuf, PathBuf, Connection) {
        let transcript = (folder.join("brain").join(ID))
            .join(".system_generated/logs")
            .join(TRANSCRIPT);
        let database = folder.join(name(ID));
        fs::create_dir_all(database.parent().unwrap()).unwrap();
        let open = Connection::open(&database).unwrap();
        open.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA user_version = 1; CREATE TABLE steps (words);
             PRAGMA wal_checkpoint(TRUNCATE); INSERT INTO steps VALUES ('one');",
        )
        .unwrap();
        (transcript, database, open)
    }

    fn steps(database: &Path) -> i64 {
        let open = Connection::open(database).unwrap();
        open.query_row("SELECT count(*) FROM steps", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_database_is_copied_only_at_rest_and_never_changed() {
        let folder = tempfile::tempdir().unwrap();
        let (_, database, open) = written(folder.path());
        let copies = folder.path().join("copies");
        let log = beside(&database, "-wal");
        let bytes = || (fs::read(&database).unwrap(), fs::read(&log).unwrap());
        let before = bytes();
        assert_eq!(format(&database), Some(1));
        // Nobody holds its presence, so it is copied at once, with what only its log has.
        let copy = at_rest(&database, &copies, ID).unwrap().unwrap();
        assert_ne!(copy, database);
        assert!(bytes() == before, "the original is as it was");
        assert_eq!(format(&copy), Some(1));
        let modified = |path: &Path| fs::metadata(path).unwrap().modified().unwrap();
        let written = modified(&log).max(modified(&database));
        assert_eq!(modified(&copy), written);
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&copy).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let names = fs::read_dir(&copies).unwrap().count();
        assert_eq!(names, 1, "nothing lies beside the copy");
        // Not made again while nothing was written.
        let made = fs::metadata(&copy).unwrap();
        at_rest(&database, &copies, ID).unwrap().unwrap();
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&copy).unwrap().ino(), made.ino());
        open.execute("INSERT INTO steps VALUES ('two')", [])
            .unwrap();
        fs::write(copies.join("gone.db"), "").unwrap();
        sweep(&database, &copies);
        assert!(!copies.join("gone.db").exists());
        let copy = at_rest(&database, &copies, ID).unwrap().unwrap();
        assert_eq!(steps(&copy), 2);
        // agy ends: the database is whole by itself.
        drop(open);
        assert_eq!(
            at_rest(&database, &copies, ID).unwrap(),
            Some(database.clone())
        );
        assert!(!copy.exists());
        assert_eq!(steps(&database), 2);
    }

    #[test]
    fn an_older_agy_takes_only_a_form_its_own_databases_have() {
        let folder = tempfile::tempdir().unwrap();
        let (_, database, _open) = written(folder.path());
        let own = database.parent().unwrap();
        let state = |version: &str, format| ChatState {
            name: name(ID),
            format,
            version: version.into(),
            too_large: false,
        };
        let takes = |from: &str, format, here: &str, own: Option<&Path>| {
            readable(&state(from, format), here, own).map_err(|error| error.to_string())
        };
        assert_eq!(takes("1.6.3", 1, "1.6.3", None), Ok(()));
        assert_eq!(takes("1.6.9", 1, "1.6.10", None), Ok(()), "by numbers");
        assert_eq!(takes("1.7.0", 1, "1.6.3", Some(own)), Ok(()));
        for (from, format, here, own, said) in [
            ("1.7.0", 1, "1.6.3", None, "from Antigravity 1.7.0, and"),
            (
                "1.7.0",
                2,
                "1.6.3",
                Some(own),
                "to go to has 1.6.3. Run `agy update`",
            ),
            ("", 1, "1.6.3", None, "of an unknown version"),
            ("1.6.3", 1, "", None, "of an unknown version"),
        ] {
            let refused = takes(from, format, here, own).unwrap_err();
            assert!(refused.contains(said), "{refused}");
        }
        assert!(super::takes(ID, None).is_err());
    }

    #[test]
    fn only_the_conversations_own_files_have_a_place() {
        let root = Path::new("/agy/brain");
        let to = |name: &str| place(root, Path::new(name), ID);
        assert_eq!(to(&name(ID)), Some(format!("/agy/{}", name(ID)).into()));
        for own in ["plan.md", ".system_generated/logs/media/a.png"] {
            assert_eq!(to(own), Some(root.join(ID).join(own)));
        }
        let transcript = format!(".system_generated/logs/{TRANSCRIPT}");
        assert_eq!(to(&transcript), Some(root.join(ID).join(&transcript)));
        for other in [
            "conversations/another.db",
            "conversations/b4cd545d-0000-4000-8000-000000000001.db-wal",
            "settings/x.json",
            "scratch/.vendetta-index.json",
        ] {
            assert_eq!(to(other), None, "{other}");
        }
    }
}
