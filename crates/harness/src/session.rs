//! How a provider names saved conversations, and what resuming one needs.

use crate::Plugin;
use anyhow::{Result, ensure};
use std::{ffi::OsStr, path::Path};

/// A session ID safe to pass as an argument or name in a path.
pub fn safe_session_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
}

/// How a provider names and nests the transcript of one exact conversation.
pub struct SessionLayout {
    pub suffix: String,
    pub exact_name: bool,
    pub max_depth: usize,
    pub skip_directory: Option<&'static str>,
}

impl SessionLayout {
    pub fn descends(&self, depth: usize, name: &OsStr) -> bool {
        depth < self.max_depth && self.skip_directory.is_none_or(|skip| name != skip)
    }

    pub fn matches_file(&self, name: &str) -> bool {
        if self.exact_name {
            name == self.suffix
        } else {
            name.ends_with(&self.suffix)
        }
    }
}

/// What resuming a recorded conversation needs from its history entry.
#[derive(Clone, Copy, Debug)]
pub struct ResumeTarget<'a> {
    pub session_id: &'a str,
    /// The saved transcript, or empty.
    pub session_file: &'a str,
    /// The saved absolute working directory.
    pub cwd: &'a str,
}

/// `--resume FILE` from the saved transcript: it must still be an absolute regular file.
pub fn resume_from_file<'a>(provider: &str, file: &'a str) -> Result<Vec<&'a str>> {
    ensure!(
        Path::new(file).is_absolute()
            && !file.chars().any(char::is_control)
            && Path::new(file).is_file(),
        "The saved {provider} session file is missing or unavailable"
    );
    Ok(vec!["--resume", file])
}

/// A complete (newline-terminated) first line, or nothing.
pub fn complete_line(reader: &mut impl std::io::BufRead) -> Option<String> {
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .ok()
        .filter(|length| *length > 0)?;
    line.ends_with('\n').then_some(line)
}

/// The saved ID and absolute working directory of a header, when they match.
pub fn header_identity(
    saved_id: &str,
    cwd: &str,
    id: &str,
    valid_id: fn(&str) -> bool,
) -> Option<(String, String)> {
    (valid_id(saved_id)
        && (id.is_empty() || saved_id == id)
        && Path::new(cwd).is_absolute()
        && !cwd.chars().any(char::is_control))
    .then(|| (saved_id.into(), renamed(cwd)))
}

/// Where sandboxes' folders were, and are.
const RENAMED: (&str, &str) = ("/vendetta/machines/", "/vendetta/sandboxes/");

/// `cwd` under sandboxes' current folder, when it was under their old one,
/// which a rename moved there. A transcript's header keeps the folder its
/// conversation started in, and is its harness's own to write, so the
/// rename's path is read as the folder it became.
fn renamed(cwd: &str) -> String {
    let Some(at) = cwd.find(RENAMED.0) else {
        return cwd.into();
    };
    let moved = format!(
        "{}{}{}",
        &cwd[..at],
        RENAMED.1,
        &cwd[at + RENAMED.0.len()..]
    );
    let same = match std::fs::canonicalize(cwd) {
        Ok(old) => std::fs::canonicalize(&moved).is_ok_and(|new| new == old),
        Err(_) => Path::new(&moved).is_dir(),
    };
    if same { moved } else { cwd.into() }
}

/// The saved ID and working directory the transcript at `path` names in its
/// header, when it is conversation `id`'s.
pub fn session_metadata(plugin: &dyn Plugin, path: &Path, id: &str) -> Option<(String, String)> {
    if !plugin.accepts_session_path(path, id) {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    session_metadata_file(plugin, &mut file, id)
}

/// `session_metadata` of an opened transcript, read from its start.
pub fn session_metadata_file(
    plugin: &dyn Plugin,
    file: &mut std::fs::File,
    id: &str,
) -> Option<(String, String)> {
    use std::io::{BufReader, Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut reader = BufReader::new(file.take(2 * 1024 * 1024));
    plugin.session_header(&mut reader, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header from before sandboxes' rename names the folder it moved to;
    /// a folder still there, or one never moved, keeps its own name.
    #[test]
    fn a_header_under_the_old_sandboxes_folder_names_the_new_one() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("state");
        let new = base.join("vendetta/sandboxes/a/repo");
        std::fs::create_dir_all(&new).unwrap();
        let old = base.join("vendetta/machines/a/repo");
        let (old, new) = (old.to_str().unwrap(), new.to_str().unwrap());
        let valid = |_: &str| true;
        assert_eq!(header_identity("s", old, "s", valid).unwrap().1, new);
        let gone = base.join("vendetta/machines/b/repo");
        let gone = gone.to_str().unwrap();
        assert_eq!(header_identity("s", gone, "s", valid).unwrap().1, gone);
        std::fs::create_dir_all(old).unwrap();
        assert_eq!(header_identity("s", old, "s", valid).unwrap().1, old);
        // A link left at the old name to the new one.
        std::fs::remove_dir_all(base.join("vendetta/machines/a")).unwrap();
        std::os::unix::fs::symlink(
            base.join("vendetta/sandboxes/a"),
            base.join("vendetta/machines/a"),
        )
        .unwrap();
        assert_eq!(header_identity("s", old, "s", valid).unwrap().1, new);
    }
}
