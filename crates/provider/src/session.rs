//! How a provider names saved conversations, and what resuming one needs.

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
