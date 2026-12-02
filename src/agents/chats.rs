//! Chats, as `create_agent` places a new agent: which project an agent
//! started without one goes to, and the folder Vendetta makes for each chat.
use anyhow::{Context, Result, bail};
use std::{
    io::{ErrorKind, Read},
    os::unix::fs::DirBuilderExt,
    path::Path,
};
use vendetta_protocol::{CHATS, chats_directory};

/// The project and cwd of a new agent given `project` and `cwd`, either of
/// which may be empty: neither starts a chat in a new folder of its own,
/// named from `name` when given; a cwd alone takes its git root's project,
/// or Chats outside any repository.
pub(crate) fn place(project: &str, cwd: &str, name: Option<&str>) -> Result<(String, String)> {
    match (project.is_empty(), cwd.is_empty()) {
        (false, false) => Ok((project.to_owned(), cwd.to_owned())),
        (true, true) => Ok((CHATS.to_owned(), new_folder(name)?)),
        (false, true) => bail!("A project takes a cwd; omit both to start a chat"),
        (true, false) => Ok((of_cwd(cwd), cwd.to_owned())),
    }
}

/// A cwd's project for an agent started without one: Chats for a chat's
/// folder or one in no repository, else its git root's name.
fn of_cwd(cwd: &str) -> String {
    let path = Path::new(cwd);
    if vendetta_protocol::in_chats(cwd) || !path.ancestors().any(|dir| dir.join(".git").exists()) {
        return CHATS.to_owned();
    }
    vendetta_protocol::agent::project(cwd)
}

/// Makes `chats/YYYY-MM-DD-SLUG`, the slug from `name`, else a short random
/// id; a taken name takes an id after it.
pub(crate) fn new_folder(name: Option<&str>) -> Result<String> {
    new_folder_in(&chats_directory(), name)
}

/// Makes `ROOT/YYYY-MM-DD-SLUG`, as [`new_folder`] does in `chats/`: a
/// person's Chats sandbox keeps its chats in its own clone.
pub(crate) fn new_folder_in(root: &Path, name: Option<&str>) -> Result<String> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)
        .context("Create the Chats folder")?;
    let date = chrono::Local::now().format("%Y-%m-%d");
    let slug = name.map(slug).filter(|slug| !slug.is_empty());
    for attempt in 0..8 {
        let leaf = match (&slug, attempt) {
            (Some(slug), 0) => format!("{date}-{slug}"),
            (Some(slug), _) => format!("{date}-{slug}-{}", short_id()?),
            (None, _) => format!("{date}-{}", short_id()?),
        };
        let folder = root.join(leaf);
        match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
            Ok(()) => {
                return folder
                    .into_os_string()
                    .into_string()
                    .ok()
                    .context("Non-UTF-8 Chats folder");
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error).context("Create a chat's folder"),
        }
    }
    bail!("Could not make a free chat folder")
}

/// A name as a folder's: lowercase letters and digits, words joined by `-`,
/// at most 40 bytes.
fn slug(name: &str) -> String {
    let mut slug = String::new();
    for word in name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let word = word.to_ascii_lowercase();
        if slug.len() + word.len() + usize::from(!slug.is_empty()) > 40 {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&word);
    }
    slug
}

/// Four lowercase letters and digits.
fn short_id() -> Result<String> {
    const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut bytes = [0u8; 4];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes
        .iter()
        .map(|byte| ALPHABET[usize::from(*byte) % ALPHABET.len()] as char)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_a_short_folder_slug() {
        assert_eq!(slug("Apple TV remote"), "apple-tv-remote");
        assert_eq!(slug("  Ünïcode / & co. 2  "), "n-code-co-2");
        assert_eq!(slug("!!!"), "");
        let long = slug(&"word ".repeat(30));
        assert!(long.len() <= 40 && !long.ends_with('-'));
        let id = short_id().unwrap();
        assert!(id.len() == 4 && id.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn only_neither_project_nor_cwd_makes_a_folder() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".git")).unwrap();
        let inside = repo.path().join("sub");
        std::fs::create_dir(&inside).unwrap();
        let name = repo
            .path()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            place("", inside.to_str().unwrap(), None).unwrap(),
            (name, inside.to_str().unwrap().to_owned())
        );
        let loose = tempfile::tempdir().unwrap();
        let loose = loose.path().to_str().unwrap();
        assert_eq!(
            place("", loose, None).unwrap(),
            (CHATS.to_owned(), loose.to_owned())
        );
        assert_eq!(
            place("web", "/p/web", None).unwrap(),
            ("web".to_owned(), "/p/web".to_owned())
        );
        assert!(place("web", "", None).is_err());
    }
}
