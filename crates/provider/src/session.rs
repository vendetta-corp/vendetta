//! How a provider names saved conversations, and what resuming one needs.

use crate::ProviderPlugin;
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
    .then(|| (saved_id.into(), cwd.into()))
}

/// The saved ID and working directory the transcript at `path` names in its
/// header, when it is conversation `id`'s.
pub fn session_metadata(
    plugin: &dyn ProviderPlugin,
    path: &Path,
    id: &str,
) -> Option<(String, String)> {
    if !plugin.accepts_session_path(path, id) {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    session_metadata_file(plugin, &mut file, id)
}

/// `session_metadata` of an opened transcript, read from its start.
pub fn session_metadata_file(
    plugin: &dyn ProviderPlugin,
    file: &mut std::fs::File,
    id: &str,
) -> Option<(String, String)> {
    use std::io::{BufReader, Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut reader = BufReader::new(file.take(2 * 1024 * 1024));
    plugin.session_header(&mut reader, id)
}
