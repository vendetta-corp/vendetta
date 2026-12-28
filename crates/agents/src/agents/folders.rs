//! Which folder each conversation lives in, for a harness whose transcript holds that
//! (`transcript_cwd`): the one saved here once it was given another, else the one its transcript
//! began in, which never changes. Every reader has it from `harness::sessions::locate`.

use super::launch::{launch_key, read_private_json, resume_store, save_launch_value};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Deserialize, Serialize)]
struct Saved {
    cwd: String,
}

fn path(provider: &str, session: &str) -> Result<PathBuf> {
    let key = launch_key(&[provider, session]);
    Ok(resume_store()?.join(format!("folder-{key}.json")))
}

/// The folder given to this conversation since it began, if one was. An error where that can't be
/// read: it must not go on in the old one.
pub fn saved(provider: &str, session: &str) -> Result<Option<String>> {
    Ok(read_private_json::<Saved>(&path(provider, session)?)?.map(|saved| saved.cwd))
}

/// Has the conversation live in `cwd` from now on, wherever it is resumed from.
pub fn save(provider: &str, session: &str, cwd: &str) -> Result<()> {
    ensure!(
        super::harness::capabilities(provider).transcript_cwd,
        "unsupported: a {provider} conversation can't be given another folder"
    );
    ensure!(
        Path::new(cwd).is_absolute()
            && !cwd.chars().any(char::is_control)
            && Path::new(cwd).is_dir(),
        "Not a folder here: {cwd}"
    );
    save_launch_value(&path(provider, session)?, &Saved { cwd: cwd.into() })
}

/// Drops what is saved of the deleted conversations `gone`, by key.
pub fn forget(gone: &[String]) {
    for key in gone {
        if let Some((provider, session)) = vendetta_protocol::conversation_identity(key)
            && let Ok(path) = path(provider, session)
        {
            let _ = std::fs::remove_file(path);
        }
    }
}
