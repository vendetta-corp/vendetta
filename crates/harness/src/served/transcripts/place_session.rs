//! Puts the files of a conversation that was fetched from another computer where its harness looks
//! for them. Of the copy only names that are the conversation's own are taken, as the plugin says
//! ([`crate::plugin::Plugin::session_place`]): no other may become a setting, or another's words.
//!
//! A transcript it had here before is replaced only by one that begins with it, and else nothing is
//! written at all: what was written here since is never lost. The transcript comes last, so that a
//! conversation found here has all of it.

use super::super::Kit;
use crate::wire::SessionPlaced;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

pub(crate) fn place_session(provider: &Kit, placed: &SessionPlaced) -> Result<PathBuf> {
    let id = &placed.session_id;
    ensure!(!id.is_empty(), "invalid: it names no conversation");
    let state = placed.state.as_ref();
    let root = provider.session_roots(std::env::home_dir().as_deref());
    let root = root.first().context("Its harness has no folder here")?;
    let (mut transcript, mut beside, mut goes_on) = (None, Vec::new(), state.is_none());
    for (path, name) in files(&placed.own)? {
        let Some(to) = provider.session_place(root, &name, id) else {
            continue;
        };
        goes_on |= state.is_some_and(|state| Path::new(&state.name) == name);
        // One in the conversation's own folder is a file beside it, whatever its name.
        let its_folder = name.parent().is_some_and(|folder| name_has(folder, id));
        if !its_folder && provider.accepts_session_path(&to, id) {
            ensure!(transcript.is_none(), "The copy has two transcripts");
            transcript = Some((path, to));
            continue;
        }
        // Another conversation here may have a file of this name, as a plan has a few words' one.
        let its = to.starts_with(root)
            || name_has(&name, id)
            || to.file_stem().is_some_and(|stem| *stem == **id)
            || !to.exists();
        beside.push((path, to, its));
    }
    let (path, mut to) = transcript.context("The copy has no transcript")?;
    ensure!(goes_on, "The copy lacks what the conversation goes on from");
    let there = provider.resolve(id, None)?;
    if let Some(there) = &there {
        ensure!(
            begins_with(&path, there)?,
            "newer_here: This conversation has words here that its copy lacks"
        );
        to.clone_from(there);
    }
    // Asked last, so that nothing begins to write there while the copy is read.
    provider.takes_session(id, state)?;
    for (path, to, its) in beside {
        // It is this one's when what it said here before speaks of it.
        if its || there.as_deref().is_some_and(|there| speaks_of(there, &to)) {
            put(&path, &to)?;
        }
    }
    if let Some(shared) = &placed.shared
        && let Some(folder) = provider.project_folder(&to, &placed.project)
        // What this computer's own conversations of the project remember stays theirs.
        && fs::read_dir(&folder).map_or(true, |mut there| there.next().is_none())
    {
        put_all(files(shared)?, &folder)?;
    }
    put(&path, &to)?;
    Ok(to)
}

/// Whether a line of `transcript` names `file`, by its whole name or its quoted stem.
fn speaks_of(transcript: &Path, file: &Path) -> bool {
    let (Some(name), Some(stem)) = (file.file_name(), file.file_stem()) else {
        return false;
    };
    let names = [
        format!("/{}", name.to_string_lossy()),
        format!("\"{}\"", stem.to_string_lossy()),
    ];
    let Ok(file) = File::open(transcript) else {
        return false;
    };
    let mut lines = io::BufRead::split(io::BufReader::new(file), b'\n');
    lines.any(|line| {
        line.is_ok_and(|line| {
            let line = String::from_utf8_lossy(&line);
            names.iter().any(|name| line.contains(name.as_str()))
        })
    })
}

fn name_has(name: &Path, id: &str) -> bool {
    name.components()
        .any(|part| part.as_os_str().to_string_lossy() == id)
}

/// The plain files below `folder`, with their names within it.
fn files(folder: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(next) = folders.pop() {
        let entries = match fs::read_dir(&next) {
            Err(error) if error.kind() == io::ErrorKind::NotFound && next == folder => break,
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                let name = entry.path().strip_prefix(folder)?.to_owned();
                let plain = |part| matches!(part, Component::Normal(_));
                ensure!(name.components().all(plain), "invalid: a name that is none");
                found.push((entry.path(), name));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// All `files` as the folder `to`, or none of them: some alone would pass for what is remembered here.
fn put_all(files: Vec<(PathBuf, PathBuf)>, to: &Path) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let name = to.file_name().context("It has a name")?.to_string_lossy();
    let part = to.with_file_name(format!(".{name}.moving"));
    match fs::remove_dir_all(&part) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    for (path, name) in files {
        put(&path, &part.join(name))?;
    }
    // Over an empty one, as it is asked for only then.
    fs::rename(&part, to)?;
    File::open(to.parent().context("It lies in a folder")?)?.sync_all()?;
    Ok(())
}

/// Whole or not at all, with the time it was written.
fn put(from: &Path, to: &Path) -> Result<()> {
    let folder = to.parent().context("It lies in a folder")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let name = to.file_name().context("It has a name")?.to_string_lossy();
    let part = folder.join(format!(".{name}.moving"));
    let _ = fs::remove_file(&part);
    let mut source = File::open(from)?;
    let mut target = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)?;
    io::copy(&mut source, &mut target)?;
    target.set_modified(source.metadata()?.modified()?)?;
    target.sync_all()?;
    // SQLite would write what it logged beside the database before into the one that replaces it.
    if to.extension().is_some_and(|extension| extension == "db") {
        for log in ["-wal", "-shm", "-journal"] {
            match fs::remove_file(folder.join(format!("{name}{log}"))) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            }
        }
    }
    fs::rename(&part, to)?;
    File::open(folder)?.sync_all()?;
    Ok(())
}

/// Whether the file `whole` begins with all that `start` has.
fn begins_with(whole: &Path, start: &Path) -> Result<bool> {
    let (mut whole, mut start) = (File::open(whole)?, File::open(start)?);
    let (mut a, mut b) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    loop {
        let read = start.read(&mut b)?;
        if read == 0 {
            return Ok(true);
        }
        match whole.read_exact(&mut a[..read]) {
            Ok(()) if a[..read] == b[..read] => {}
            Ok(()) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
}
