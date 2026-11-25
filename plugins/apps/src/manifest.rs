//! Apps as sources list them (docs/dev/plans/marketplace.md, "Manifest and
//! source"): an index of entries, each an app's manifest and its files with
//! their hashes; an app's folder (`app.json` and its files); and the bounds
//! every app keeps.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The index format's version.
pub const FORMAT: u32 = 1;
pub const MAX_FILES: usize = 32;
/// An app's files together, as fetched.
pub const MAX_FETCHED: u64 = 4 * 1024 * 1024;
pub const MAX_APPS: usize = 256;
/// An index's own JSON.
pub const MAX_INDEX: u64 = 1024 * 1024;
/// A starting state, as `vendetta.state.save` takes it.
pub const MAX_STATE: usize = 256 * 1024;

/// A source's index.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub vendetta_apps: u32,
    pub name: String,
    pub apps: Vec<App>,
}

/// One app's entry: its manifest and, in an index, its files.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub id: String,
    pub name: String,
    pub version: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub entry: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// A state for the app's preview alone, showing it in use; instances start from `state`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_state: Option<String>,
    /// The state's top-level keys the page writes; the agent's `state --set`
    /// keeps them as the page last saved them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub page_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<File>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub path: String,
    pub sha256: String,
    pub size: u64,
    /// Where its bytes are, when not `ID/PATH` beside the index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// An app id: `[a-z0-9-]{1,40}`.
pub fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A file's path in an app: relative, `/`-separated parts of letters,
/// digits, `.`, `_`, and `-`, none starting with `.`.
pub fn valid_path(path: &str) -> bool {
    path.len() <= 200
        && !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

fn short_text(value: &str, what: &str, max: usize) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && value.chars().count() <= max && !value.contains('\n'),
        "{what} is one line of 1 to {max} characters"
    );
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl App {
    /// The manifest's own bounds; with `files`, those of its file list too.
    pub fn validate(&self, files: bool) -> Result<()> {
        ensure!(
            valid_id(&self.id),
            "The id {:?} is 1 to 40 of a-z, 0-9, and -",
            self.id
        );
        short_text(&self.name, "name", 60)?;
        short_text(&self.version, "version", 32)?;
        short_text(&self.summary, "summary", 300)?;
        if let Some(icon) = &self.icon {
            ensure!(
                valid_id(icon),
                "icon is a symbol name, such as list or grid"
            );
        }
        ensure!(self.tags.len() <= 8, "At most 8 tags");
        for tag in &self.tags {
            ensure!(
                valid_id(tag) && tag.len() <= 24,
                "A tag is a short word: {tag:?}"
            );
        }
        for (what, path) in [
            ("entry", Some(&self.entry)),
            ("agent", self.agent.as_ref()),
            ("state", self.state.as_ref()),
            ("preview_state", self.preview_state.as_ref()),
        ] {
            if let Some(path) = path {
                ensure!(valid_path(path), "{what} {path:?} is not a file's path");
            }
        }
        ensure!(self.page_keys.len() <= 16, "At most 16 page_keys");
        for key in &self.page_keys {
            ensure!(
                (1..=64).contains(&key.len()) && !key.chars().any(char::is_control),
                "A page key is 1 to 64 characters: {key:?}"
            );
        }
        ensure!(
            self.page_keys.is_empty() || self.state.is_some(),
            "page_keys name keys of the state: name the state file too"
        );
        if !files {
            return Ok(());
        }
        ensure!(!self.files.is_empty(), "No files");
        ensure!(
            self.files.len() <= MAX_FILES,
            "{} files; at most {MAX_FILES}",
            self.files.len()
        );
        let mut total = 0u64;
        for (i, file) in self.files.iter().enumerate() {
            ensure!(
                valid_path(&file.path),
                "{:?} is not a file's path",
                file.path
            );
            ensure!(
                file.sha256.len() == 64
                    && file
                        .sha256
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{}'s sha256 is 64 lowercase hex digits",
                file.path
            );
            ensure!(
                !self.files[..i].iter().any(|f| f.path == file.path),
                "{} is listed twice",
                file.path
            );
            if let Some(url) = &file.url {
                ensure!(
                    crate::fetch::host(url).is_some(),
                    "{}'s url is https",
                    file.path
                );
            }
            ensure!(
                file.size <= MAX_FETCHED,
                "{} is over {} KiB",
                file.path,
                MAX_FETCHED / 1024
            );
            total = total
                .checked_add(file.size)
                .filter(|total| *total <= MAX_FETCHED)
                .with_context(|| format!("The files hold over {} KiB", MAX_FETCHED / 1024))?;
        }
        ensure!(
            total <= MAX_FETCHED,
            "The files hold {} KiB; at most {} KiB",
            total / 1024,
            MAX_FETCHED / 1024
        );
        for (what, path) in [
            ("entry", Some(&self.entry)),
            ("agent", self.agent.as_ref()),
            ("state", self.state.as_ref()),
            ("preview_state", self.preview_state.as_ref()),
        ] {
            if let Some(path) = path {
                ensure!(
                    self.files.iter().any(|f| &f.path == path),
                    "The {what} {path} is not among the files"
                );
            }
        }
        Ok(())
    }
}

impl Index {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() as u64 <= MAX_INDEX,
            "The index is over {} KiB",
            MAX_INDEX / 1024
        );
        let index: Index = serde_json::from_slice(bytes).context("The index is not valid")?;
        ensure!(
            index.vendetta_apps == FORMAT,
            "The index is format {}; this Vendetta reads {FORMAT}",
            index.vendetta_apps
        );
        short_text(&index.name, "The index's name", 60)?;
        ensure!(
            index.apps.len() <= MAX_APPS,
            "{} apps; at most {MAX_APPS}",
            index.apps.len()
        );
        for (i, app) in index.apps.iter().enumerate() {
            app.validate(true)
                .with_context(|| format!("App {:?}", app.id))?;
            ensure!(
                !index.apps[..i].iter().any(|a| a.id == app.id),
                "{} is listed twice",
                app.id
            );
        }
        Ok(index)
    }
}

/// An app's folder read: its manifest with every file listed and hashed,
/// and the files' bytes in the same order.
pub struct Folder {
    pub app: App,
    pub bytes: Vec<Vec<u8>>,
}

impl Folder {
    pub fn read(dir: &Path) -> Result<Self> {
        let mut paths = Vec::new();
        walk(dir, dir, &mut paths)?;
        paths.sort();
        Self::read_listed(dir, paths)
    }

    /// Reads `app.json` and the listed files, each through a handle opened
    /// without following a link at any step below `dir`, at most what the
    /// app may hold, so a file swapped for a link or grown after `walk`
    /// listed it is refused rather than read.
    fn read_listed(dir: &Path, paths: Vec<String>) -> Result<Self> {
        let root =
            std::fs::File::open(dir).with_context(|| format!("Cannot read {}", dir.display()))?;
        let text = read_beneath(&root, "app.json", MAX_INDEX)
            .with_context(|| format!("Cannot read {}", dir.join("app.json").display()))?;
        let mut app: App = serde_json::from_slice(&text).with_context(|| {
            format!("{} is not a valid app.json", dir.join("app.json").display())
        })?;
        ensure!(
            app.files.is_empty(),
            "app.json lists no files: every file in its folder is the app's"
        );
        app.validate(false)?;
        let mut bytes = Vec::new();
        let mut total = 0u64;
        for path in paths {
            let data = read_beneath(&root, &path, MAX_FETCHED - total)
                .with_context(|| format!("Cannot read {path}"))?;
            total += data.len() as u64;
            app.files.push(File {
                sha256: sha256_hex(&data),
                size: data.len() as u64,
                path,
                url: None,
            });
            bytes.push(data);
        }
        app.validate(true)?;
        Ok(Self { app, bytes })
    }
}

/// Opens `path` (relative, `/`-separated) under the folder `root` without
/// following a link at any step, and reads it whole if it holds at most
/// `limit` bytes.
pub fn read_beneath(root: &std::fs::File, path: &str, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    ensure!(
        valid_path(path) || path == "app.json",
        "{path:?} is not a file's path"
    );
    let parts: Vec<&str> = path.split('/').collect();
    let mut folder: Option<OwnedFd> = None;
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        let name = std::ffi::CString::new(*part)?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if last { 0 } else { libc::O_DIRECTORY };
        let at = folder
            .as_ref()
            .map_or(root.as_raw_fd(), |fd| fd.as_raw_fd());
        // SAFETY: `at` is an open folder and `name` a NUL-terminated name.
        let raw = unsafe { libc::openat(at, name.as_ptr(), flags) };
        ensure!(
            raw >= 0,
            "{path}: {} (apps hold plain files, never links)",
            std::io::Error::last_os_error()
        );
        // SAFETY: `raw` was just opened and is owned here.
        folder = Some(unsafe { OwnedFd::from_raw_fd(raw) });
    }
    let file = std::fs::File::from(folder.context("No path")?);
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "{path} is not a plain file");
    ensure!(
        metadata.len() <= limit,
        "{path} is {} KiB; the app's files may hold at most {} KiB",
        metadata.len().div_ceil(1024),
        MAX_FETCHED / 1024
    );
    let mut data = Vec::with_capacity(metadata.len() as usize);
    file.take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "{path} grew while read");
    Ok(data)
}

/// The app's files under `dir`, relative, skipping `app.json` and dotfiles.
fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("Cannot read {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('.') || (dir == root && name == "app.json") {
            continue;
        }
        let kind = std::fs::symlink_metadata(&path)?.file_type();
        if kind.is_dir() {
            walk(root, &path, out)?;
        } else if kind.is_file() {
            let relative = path
                .strip_prefix(root)
                .expect("under root")
                .to_string_lossy()
                .into_owned();
            ensure!(
                valid_path(&relative),
                "{relative:?} is not a file's path: rename it"
            );
            ensure!(out.len() < MAX_FILES, "Over {MAX_FILES} files");
            out.push(relative);
        } else {
            bail!("{} is a link; apps hold plain files", path.display());
        }
    }
    Ok(())
}

/// The apps in a folder of app folders (`DIR/ID/app.json`), by id, and a
/// line for each folder whose app does not read.
pub fn read_folders_each(dir: &Path) -> Result<(Vec<Folder>, Vec<String>)> {
    let mut folders = Vec::new();
    let mut problems = Vec::new();
    let mut entries: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((folders, problems));
        }
        Err(error) => return Err(error).with_context(|| format!("Cannot read {}", dir.display())),
    };
    entries.sort();
    for path in entries {
        let hidden = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        if hidden || !path.join("app.json").is_file() {
            continue;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        match Folder::read(&path) {
            Ok(folder) if folder.app.id != name => problems.push(format!(
                "{}: its id is {}, its folder {name}; name them the same",
                path.display(),
                folder.app.id
            )),
            Ok(folder) if folders.len() >= MAX_APPS => {
                problems.push(format!("{}: over {MAX_APPS} apps", path.display()));
                drop(folder);
            }
            Ok(folder) => folders.push(folder),
            Err(error) => problems.push(format!("{}: {error:#}", path.display())),
        }
    }
    Ok((folders, problems))
}

/// [`read_folders_each`], failing on any folder that does not read.
pub fn read_folders(dir: &Path) -> Result<Vec<Folder>> {
    let (folders, problems) = read_folders_each(dir)?;
    match problems.first() {
        Some(problem) => bail!("{problem}"),
        None => Ok(folders),
    }
}

/// The index of a folder of apps, keeping `DIR/index.json`'s name when it
/// has one, else `name`, else the folder's.
pub fn index_of(dir: &Path, name: Option<&str>) -> Result<Index> {
    let kept = std::fs::read(dir.join("index.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|old| old["name"].as_str().map(str::to_owned));
    let name = name
        .map(str::to_owned)
        .or(kept)
        .or_else(|| {
            std::fs::canonicalize(dir)
                .ok()
                .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
        })
        .unwrap_or_else(|| "Apps".into());
    let apps = read_folders(dir)?.into_iter().map(|f| f.app).collect();
    let index = Index {
        vendetta_apps: FORMAT,
        name,
        apps,
    };
    let text = to_text(&index)?;
    Index::parse(text.as_bytes())?;
    Ok(index)
}

/// Orders versions part by part, `.`-separated: numbers as numbers, the
/// rest as text, a number before text.
pub fn version_order(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |v: &str| -> Vec<(u64, String)> {
        v.split(['.', '-', '+'])
            .map(|p| match p.parse::<u64>() {
                Ok(n) => (n, String::new()),
                Err(_) => (u64::MAX, p.to_owned()),
            })
            .collect()
    };
    parts(a.trim()).cmp(&parts(b.trim()))
}

/// An index as written: pretty JSON with a final newline.
pub fn to_text(index: &Index) -> Result<String> {
    Ok(serde_json::to_string_pretty(index)? + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn write_app(dir: &Path, id: &str) {
        let app = dir.join(id);
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("app.json"),
            format!(
                r#"{{"id":"{id}","name":"Fixture","version":"1.0.0","summary":"A fixture.","icon":"list","tags":["test"],"entry":"index.html","agent":"AGENT.md","state":"state.json"}}"#
            ),
        )
        .unwrap();
        std::fs::write(app.join("index.html"), "<title>Fixture</title>").unwrap();
        std::fs::write(app.join("AGENT.md"), "Notes").unwrap();
        std::fs::write(app.join("state.json"), "{\"version\":1}").unwrap();
    }

    #[test]
    fn a_folder_lists_and_hashes_its_files() {
        let dir = tempfile::tempdir().unwrap();
        write_app(dir.path(), "fixture");
        std::fs::write(dir.path().join("fixture/.hidden"), "x").unwrap();
        let folder = Folder::read(&dir.path().join("fixture")).unwrap();
        let paths: Vec<&str> = folder.app.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["AGENT.md", "index.html", "state.json"]);
        assert_eq!(folder.app.files[0].sha256, sha256_hex(b"Notes"));

        let index = index_of(dir.path(), Some("Mine")).unwrap();
        assert_eq!(index.name, "Mine");
        let text = to_text(&index).unwrap();
        assert_eq!(Index::parse(text.as_bytes()).unwrap(), index);
        std::fs::write(dir.path().join("index.json"), &text).unwrap();
        assert_eq!(index_of(dir.path(), None).unwrap().name, "Mine");
    }

    #[test]
    fn bounds_and_names_are_checked() {
        for good in ["gym-log", "a", "x1"] {
            assert!(valid_id(good), "{good}");
        }
        for bad in ["", "Gym", "a_b", "a/b", &"x".repeat(41)] {
            assert!(!valid_id(bad), "{bad}");
        }
        for bad in ["/etc/x", "../x", "a/../b", ".env", "a//b", "a b"] {
            assert!(!valid_path(bad), "{bad}");
        }
        assert!(valid_path("img/logo.svg"));
        let dir = tempfile::tempdir().unwrap();
        write_app(dir.path(), "fixture");
        let folder = Folder::read(&dir.path().join("fixture")).unwrap();
        let mut app = folder.app.clone();
        app.entry = "missing.html".into();
        assert!(format!("{:#}", app.validate(true).unwrap_err()).contains("not among the files"));
        let mut app = folder.app.clone();
        app.files[0].size = MAX_FETCHED;
        assert!(app.validate(true).is_err());
        let mut app = folder.app;
        app.files[1].sha256 = "x".into();
        assert!(app.validate(true).is_err());
        // An id unlike its folder's name.
        std::fs::rename(dir.path().join("fixture"), dir.path().join("other")).unwrap();
        assert!(read_folders(dir.path()).is_err());
    }

    #[test]
    fn a_file_swapped_for_a_link_after_listing_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        write_app(dir.path(), "fixture");
        let app = dir.path().join("fixture");
        std::fs::write(dir.path().join("secret"), "private").unwrap();
        // Listed as a plain file, then swapped for a link, as a race would.
        std::fs::remove_file(app.join("AGENT.md")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), app.join("AGENT.md")).unwrap();
        let listed = vec![
            "AGENT.md".to_owned(),
            "index.html".to_owned(),
            "state.json".to_owned(),
        ];
        let error = Folder::read_listed(&app, listed).err().unwrap();
        assert!(format!("{error:#}").contains("never links"), "{error:#}");
        // A folder on the way swapped for a link is refused too.
        std::fs::remove_file(app.join("AGENT.md")).unwrap();
        std::fs::write(app.join("AGENT.md"), "Notes").unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("x.js"), "x").unwrap();
        std::os::unix::fs::symlink(&elsewhere, app.join("js")).unwrap();
        let listed = vec![
            "AGENT.md".to_owned(),
            "index.html".to_owned(),
            "js/x.js".to_owned(),
        ];
        assert!(Folder::read_listed(&app, listed).is_err());
    }

    #[test]
    fn a_huge_file_is_refused_by_its_size_unread() {
        let dir = tempfile::tempdir().unwrap();
        write_app(dir.path(), "fixture");
        // Sparse: 60 GB on paper, nothing on disk.
        let file = std::fs::File::create(dir.path().join("fixture/big.bin")).unwrap();
        file.set_len(60 << 30).unwrap();
        let error = Folder::read(&dir.path().join("fixture")).err().unwrap();
        assert!(
            format!("{error:#}").contains("at most 4096 KiB"),
            "{error:#}"
        );
    }

    #[test]
    fn sizes_never_wrap() {
        let dir = tempfile::tempdir().unwrap();
        write_app(dir.path(), "fixture");
        let mut app = Folder::read(&dir.path().join("fixture")).unwrap().app;
        app.files[0].size = 1 << 63;
        app.files[1].size = 1 << 63;
        assert!(app.validate(true).is_err());
        app.files[0].size = MAX_FETCHED + 1;
        app.files[1].size = 0;
        assert!(app.validate(true).is_err());
    }

    #[test]
    fn one_bad_folder_leaves_the_others() {
        let dir = tempfile::tempdir().unwrap();
        write_app(dir.path(), "good");
        write_app(dir.path(), "bad");
        std::fs::write(dir.path().join("bad/app.json"), "{").unwrap();
        let (folders, problems) = read_folders_each(dir.path()).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].app.id, "good");
        assert!(problems[0].contains("bad"), "{problems:?}");
        assert!(read_folders(dir.path()).is_err());
    }

    #[test]
    fn versions_order_part_by_part() {
        use std::cmp::Ordering::*;
        assert_eq!(version_order("1.10.0", "1.9.0"), Greater);
        assert_eq!(version_order("1.0", "1.0.0"), Less);
        assert_eq!(version_order("2.0.0", "2.0.0"), Equal);
        assert_eq!(version_order("0.2", "0.10"), Less);
    }

    /// The committed `marketplace/index.json` is what `vendetta apps index`
    /// writes for the repository's apps.
    #[test]
    fn the_shipped_index_is_current() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../marketplace");
        let built = to_text(&index_of(&dir, Some("Vendetta")).unwrap()).unwrap();
        // VENDETTA_WRITE_INDEX=1 writes it, as the command does, without a worker.
        if std::env::var_os("VENDETTA_WRITE_INDEX").is_some() {
            std::fs::write(dir.join("index.json"), &built).unwrap();
        }
        let committed = std::fs::read_to_string(dir.join("index.json")).unwrap();
        assert!(
            built == committed,
            "marketplace/index.json is stale: run `vendetta apps index marketplace`"
        );
    }
}
