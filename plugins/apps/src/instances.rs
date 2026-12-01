//! Instances: an app in use by one chat, as its assembled page in the
//! pages folder, its state beside it, and a record here.

use crate::assemble::assemble;
use crate::manifest::{self, MAX_STATE};
use crate::store::{self, Files, Store, digest, now_ms};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Instance {
    /// The page's name in the pages folder, without `.html`.
    pub page: String,
    /// `SOURCE/ID`.
    pub app: String,
    pub version: String,
    /// The files it was assembled from (`store::digest`).
    pub digest: String,
    /// The assembled page's `<title>`.
    pub title: String,
    /// The chat's conversation key.
    pub chat: String,
    pub created_ms: i64,
    pub used_ms: i64,
    #[serde(default)]
    pub closed: bool,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Instances {
    pub list: Vec<Instance>,
}

/// A chat's six hex digits in its pages' names, as most have them.
#[cfg(test)]
pub fn chat_hash(chat: &str) -> String {
    chat_digits(chat, 6)
}

/// The first `digits` hex digits of a chat key's hash.
fn chat_digits(chat: &str, digits: usize) -> String {
    let hex: String = Sha256::digest(chat.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    hex[..digits.min(hex.len())].to_owned()
}

/// How many hex digits of the chat's hash a page name tries, shortest
/// first: a longer one only where another chat holds the shorter.
const DIGITS: [usize; 4] = [6, 12, 24, 64];

/// `ID-CHATHASH`, or `ID-NAME-CHATHASH`, with `digits` of the hash.
fn sized_page_name(id: &str, name: Option<&str>, chat: &str, digits: usize) -> Result<String> {
    let hash = chat_digits(chat, digits);
    match name {
        Some(name) => {
            ensure!(
                manifest::valid_id(name) && name.len() <= 20,
                "--name is 1 to 20 of a-z, 0-9, and -"
            );
            Ok(format!("{id}-{name}-{hash}"))
        }
        None => Ok(format!("{id}-{hash}")),
    }
}

/// A page's `<title>` text.
pub fn title_of(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let open = lower.find("<title")?;
    let start = open + lower[open..].find('>')? + 1;
    let end = start + lower[start..].find("</title")?;
    let title = html[start..end].trim();
    (!title.is_empty()).then(|| {
        title
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .chars()
            .take(120)
            .collect()
    })
}

/// An app's files as one page, which must pass `vendetta page check`.
pub fn assembled(files: &Files) -> Result<String> {
    let html = assemble(&files.app.entry, |path| files.get(path))?;
    let problems = vendetta_protocol::page_problems(html.as_bytes());
    if !problems.is_empty() {
        bail!(
            "The assembled page does not pass vendetta page check:\n{}",
            problems.join("\n")
        );
    }
    Ok(html)
}

/// The page with `vendetta-app` and `vendetta-icon` meta tags first in its
/// head, which Home Screen pins show (docs/app-protocol.md, Pages).
pub fn with_app_meta(html: &str, full: &str, icon: Option<&str>) -> String {
    let mut meta = format!("<meta name=\"vendetta-app\" content=\"{full}\">");
    if let Some(icon) = icon {
        meta.push_str(&format!("<meta name=\"vendetta-icon\" content=\"{icon}\">"));
    }
    let lower = html.to_ascii_lowercase();
    // After the opening `<head>`, else `<html>`, else the doctype.
    let tag_end = |name: &str| {
        lower.match_indices(name).find_map(|(at, _)| {
            let next = lower[at + name.len()..].chars().next()?;
            (next == '>' || next.is_ascii_whitespace())
                .then(|| lower[at..].find('>').map(|end| at + end + 1))
                .flatten()
        })
    };
    let at = tag_end("<head")
        .or_else(|| tag_end("<html"))
        .or_else(|| tag_end("<!doctype"))
        .unwrap_or(0);
    format!("{}{meta}{}", &html[..at], &html[at..])
}

/// The starting state, which must be JSON within the page API's bound.
pub fn starting_state(files: &Files) -> Result<Option<Vec<u8>>> {
    state_named(files, files.app.state.as_deref())
}

/// The preview's state: `preview_state`, else the starting state.
pub fn preview_state(files: &Files) -> Result<Option<Vec<u8>>> {
    match files.app.preview_state.as_deref() {
        Some(path) => state_named(files, Some(path)),
        None => starting_state(files),
    }
}

fn state_named(files: &Files, path: Option<&str>) -> Result<Option<Vec<u8>>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let bytes = files.get(path).with_context(|| format!("No file {path}"))?;
    ensure!(bytes.len() <= MAX_STATE, "{path} is over 256 KiB");
    serde_json::from_slice::<serde_json::Value>(bytes)
        .with_context(|| format!("{path} is not JSON"))?;
    Ok(Some(bytes.to_vec()))
}

pub fn page_file(pages: &Path, page: &str) -> PathBuf {
    pages.join(format!("{page}.html"))
}

pub fn state_file(pages: &Path, page: &str) -> PathBuf {
    pages.join(format!("{page}.state.json"))
}

/// A page's saved state as the app keeps it: `null` before any save. Read
/// without following a link, at most the page API's bound.
pub fn read_state(pages: &Path, page: &str) -> Result<serde_json::Value> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(state_file(pages, page))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(serde_json::Value::Null);
        }
        Err(_) => bail!("{page}'s state cannot be read"),
    };
    ensure!(file.metadata()?.is_file(), "{page}'s state cannot be read");
    let mut raw = Vec::new();
    file.take(MAX_STATE as u64 + 1).read_to_end(&mut raw)?;
    ensure!(raw.len() <= MAX_STATE, "{page}'s state is over 256 KiB");
    serde_json::from_slice(&raw).with_context(|| format!("{page}'s state is not valid JSON"))
}

/// `new` as the agent's next state, with the page's own keys as the page
/// last saved them: each side writes its own keys. Without page keys, or
/// unless both are objects, `new` whole. The page keys kept.
pub fn merge(
    mut new: serde_json::Value,
    current: &serde_json::Value,
    page_keys: &[String],
) -> (serde_json::Value, Vec<String>) {
    let mut kept = Vec::new();
    if let (Some(new), Some(current)) = (new.as_object_mut(), current.as_object()) {
        for key in page_keys {
            if let Some(value) = current.get(key) {
                new.insert(key.clone(), value.clone());
                kept.push(key.clone());
            }
        }
    }
    (new, kept)
}

/// Replaces a page's state, privately and whole, as the app saves it.
pub fn write_state(pages: &Path, page: &str, value: &serde_json::Value) -> Result<()> {
    let raw = serde_json::to_vec(value)?;
    ensure!(raw.len() <= MAX_STATE, "A page's state is at most 256 KiB");
    store::write_private(&state_file(pages, page), &raw)
}

/// What `use` did.
pub struct Used {
    pub instance: Instance,
    pub notes: Option<String>,
    pub started: bool,
    pub updated: bool,
}

impl Instances {
    pub fn load(path: &Path) -> Result<Self> {
        store::load_json(path)
    }

    pub fn find(&self, page: &str) -> Option<&Instance> {
        self.list.iter().find(|i| i.page == page)
    }

    /// Starts or updates `chat`'s instance of `full`.
    pub fn start(
        &mut self,
        store: &Store,
        full: &str,
        name: Option<&str>,
        chat: &str,
    ) -> Result<Used> {
        let (_, id) = store::split(full)?;
        // The shortest name no other chat's instance holds: a chat never
        // shares another's page and state, and keeps its name across uses.
        let mut page = None;
        for digits in DIGITS {
            let candidate = sized_page_name(id, name, chat, digits)?;
            match self.find(&candidate) {
                Some(other) if other.chat != chat => continue,
                Some(other) if other.app != full => bail!(
                    "This chat's page {candidate} is {} already: start this one with --name",
                    other.app
                ),
                _ => {
                    page = Some(candidate);
                    break;
                }
            }
        }
        let page = page.context("Every name of this chat's page is another chat's")?;
        ensure!(
            !crate::previews::is_preview(&page),
            "An app whose id starts with preview- cannot be used: its pages would be taken for previews"
        );
        let files = store.files(full)?;
        let html = with_app_meta(&assembled(&files)?, full, files.app.icon.as_deref());
        let state = starting_state(&files)?;
        let pages = &store.paths.pages;
        std::fs::create_dir_all(pages)?;
        store::write_file(&page_file(pages, &page), html.as_bytes())?;
        let state_path = state_file(pages, &page);
        if let Some(state) = state
            && !state_path.exists()
        {
            store::write_private(&state_path, &state)?;
        }
        let now = now_ms();
        let digest = digest(&files.app);
        let title = title_of(&html).unwrap_or_else(|| files.app.name.clone());
        let notes = files.text(files.app.agent.as_deref());
        let (started, updated) = match self.list.iter_mut().find(|i| i.page == page) {
            Some(instance) => {
                let updated = instance.digest != digest;
                instance.version = files.app.version.clone();
                instance.digest = digest;
                instance.title = title;
                instance.used_ms = now;
                let started = instance.closed;
                instance.closed = false;
                (started, updated)
            }
            None => {
                self.list.push(Instance {
                    page: page.clone(),
                    app: full.to_owned(),
                    version: files.app.version.clone(),
                    digest,
                    title,
                    chat: chat.to_owned(),
                    created_ms: now,
                    used_ms: now,
                    closed: false,
                });
                (true, false)
            }
        };
        Ok(Used {
            instance: self.find(&page).expect("just kept").clone(),
            notes,
            started,
            updated,
        })
    }

    /// Ends an instance; its files stay.
    pub fn close(&mut self, page: &str) -> Result<Instance> {
        let instance = self
            .list
            .iter_mut()
            .find(|i| i.page == page && !i.closed)
            .with_context(|| format!("No app in use as {page}"))?;
        instance.closed = true;
        Ok(instance.clone())
    }

    /// The open ones, newest use first.
    pub fn active(&self, pages: &Path) -> Vec<(Instance, i64)> {
        let mut list: Vec<(Instance, i64)> = self
            .list
            .iter()
            .filter(|i| !i.closed)
            .map(|i| (i.clone(), last_use(i, pages)))
            .collect();
        list.sort_by_key(|(i, last)| (std::cmp::Reverse(*last), i.page.clone()));
        list
    }
}

/// The newest of `use` and the state's last save.
pub fn last_use(instance: &Instance, pages: &Path) -> i64 {
    let saved = std::fs::metadata(state_file(pages, &instance.page))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64);
    instance.used_ms.max(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::{Fake, sources};

    #[test]
    fn app_meta_goes_first_in_the_head() {
        let meta = r#"<meta name="vendetta-app" content="s/a">"#;
        assert_eq!(
            with_app_meta(
                "<!doctype html><html lang=en><head><title>T</title>",
                "s/a",
                None
            ),
            format!("<!doctype html><html lang=en><head>{meta}<title>T</title>")
        );
        assert_eq!(
            with_app_meta("<html><header>x</header>", "s/a", None),
            format!("<html>{meta}<header>x</header>")
        );
        assert_eq!(
            with_app_meta("<p>x</p>", "s/a", None),
            format!("{meta}<p>x</p>")
        );
    }

    #[test]
    fn use_assembles_the_page_keeps_its_state_and_names_it_by_chat() {
        let root = tempfile::tempdir().unwrap();
        let store = sources(root.path(), &Fake::default());
        let mut instances = Instances::default();
        let used = instances
            .start(&store, "vendetta/gym", None, "chat-a")
            .unwrap();
        assert!(used.started && !used.updated);
        let page = used.instance.page.clone();
        assert_eq!(page, format!("gym-{}", chat_hash("chat-a")));
        assert_eq!(used.notes.as_deref(), Some("Notes for gym."));
        assert_eq!(used.instance.title, "Fixture");
        let pages = &store.paths.pages;
        let html = std::fs::read_to_string(page_file(pages, &page)).unwrap();
        assert!(html.contains("<script>window.x = 1;</script>"), "{html}");
        // Home Screen pins read the app and its icon from the head.
        assert!(
            html.contains(r#"<meta name="vendetta-app" content="vendetta/gym"><meta name="vendetta-icon" content="list">"#),
            "{html}"
        );
        assert_eq!(
            std::fs::read_to_string(state_file(pages, &page)).unwrap(),
            "{\"version\":1}"
        );

        // The owner's state stays across a second use.
        std::fs::write(state_file(pages, &page), "{\"version\":1,\"sets\":[1]}").unwrap();
        let again = instances
            .start(&store, "vendetta/gym", None, "chat-a")
            .unwrap();
        assert!(!again.started && !again.updated && again.instance.page == page);
        assert!(
            std::fs::read_to_string(state_file(pages, &page))
                .unwrap()
                .contains("sets")
        );
        assert_eq!(instances.list.len(), 1);

        let named = instances
            .start(&store, "vendetta/gym", Some("legs"), "chat-a")
            .unwrap();
        assert_eq!(
            named.instance.page,
            format!("gym-legs-{}", chat_hash("chat-a"))
        );
        assert!(
            instances
                .start(&store, "vendetta/gym", Some("Legs!"), "chat-a")
                .is_err()
        );

        assert_eq!(instances.active(pages).len(), 2);
        instances.close(&page).unwrap();
        assert!(instances.close(&page).is_err());
        assert_eq!(instances.active(pages).len(), 1);
        assert!(page_file(pages, &page).exists());
        assert!(
            instances
                .start(&store, "vendetta/gym", None, "chat-a")
                .unwrap()
                .started
        );
    }

    #[test]
    fn a_chat_whose_hash_collides_gets_its_own_page() {
        let root = tempfile::tempdir().unwrap();
        let store = sources(root.path(), &Fake::default());
        let mut instances = Instances::default();
        let theirs = instances
            .start(&store, "vendetta/gym", None, "chat-a")
            .unwrap();
        // Make that page another chat's, whose six digits are the same, as a
        // collision has them, with state of its own.
        instances.list[0].chat = "someone-else".into();
        std::fs::write(
            state_file(&store.paths.pages, &theirs.instance.page),
            "{\"mine\": 1}",
        )
        .unwrap();
        // chat-a's six-digit page is now another chat's: chat-a gets a longer one.
        let mine = instances
            .start(&store, "vendetta/gym", None, "chat-a")
            .unwrap();
        assert_ne!(mine.instance.page, theirs.instance.page);
        assert_eq!(mine.instance.page.len(), theirs.instance.page.len() + 6);
        assert!(mine.started);
        assert_eq!(
            std::fs::read_to_string(state_file(&store.paths.pages, &mine.instance.page)).unwrap(),
            "{\"version\":1}"
        );
        // And keeps it.
        let again = instances
            .start(&store, "vendetta/gym", None, "chat-a")
            .unwrap();
        assert_eq!(again.instance.page, mine.instance.page);
        assert!(!again.started);
    }

    #[test]
    fn the_agent_s_set_keeps_the_page_s_keys() {
        use serde_json::json;
        let page_keys = vec!["log".to_owned()];
        let current = json!({"plan": "old", "log": [1, 2], "version": 1});
        let (merged, kept) = merge(
            json!({"plan": "new", "log": [], "version": 1}),
            &current,
            &page_keys,
        );
        assert_eq!(merged, json!({"plan": "new", "log": [1, 2], "version": 1}));
        assert_eq!(kept, ["log"]);
        // Before the page saved anything, the agent's own start stands.
        let (merged, kept) = merge(
            json!({"plan": "new", "log": []}),
            &json!({"plan": "old"}),
            &page_keys,
        );
        assert_eq!(merged, json!({"plan": "new", "log": []}));
        assert!(kept.is_empty());
        // Without page keys, or not objects: the whole new value.
        assert_eq!(
            merge(json!({"plan": 1}), &current, &[]).0,
            json!({"plan": 1})
        );
        assert_eq!(merge(json!([1]), &current, &page_keys).0, json!([1]));
    }

    #[test]
    fn state_reads_and_writes_beside_the_page() {
        let root = tempfile::tempdir().unwrap();
        let pages = root.path();
        assert_eq!(read_state(pages, "p").unwrap(), serde_json::Value::Null);
        write_state(pages, "p", &serde_json::json!({"a": 1})).unwrap();
        assert_eq!(read_state(pages, "p").unwrap(), serde_json::json!({"a": 1}));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(state_file(pages, "p"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::write(root.path().join("elsewhere"), "{}").unwrap();
        std::fs::remove_file(state_file(pages, "p")).unwrap();
        std::os::unix::fs::symlink(root.path().join("elsewhere"), state_file(pages, "p")).unwrap();
        assert!(read_state(pages, "p").is_err());
        let large = serde_json::Value::String("x".repeat(MAX_STATE));
        assert!(write_state(pages, "q", &large).is_err());
    }

    #[test]
    fn a_page_that_fails_the_check_is_not_written() {
        let root = tempfile::tempdir().unwrap();
        let store = sources(root.path(), &Fake::default());
        let local = root.path().join("market/local");
        crate::store::tests::fixture_app(
            &local,
            "bad",
            "<title>x</title><script src=\"https://x/y.js\"></script>",
        );
        let mut store = store;
        store.read_all();
        let mut instances = Instances::default();
        let error = instances
            .start(&store, "local/bad", None, "chat")
            .err()
            .unwrap();
        assert!(format!("{error:#}").contains("page check"), "{error:#}");
        assert!(instances.list.is_empty());
        assert!(
            std::fs::read_dir(&store.paths.pages)
                .unwrap()
                .next()
                .is_none()
        );
    }
}
