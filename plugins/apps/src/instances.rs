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

/// A chat's six hex digits in its pages' names.
pub fn chat_hash(chat: &str) -> String {
    Sha256::digest(chat.as_bytes())[..3]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `ID-CHATHASH6`, or `ID-NAME-CHATHASH6`.
pub fn page_name(id: &str, name: Option<&str>, chat: &str) -> Result<String> {
    let hash = chat_hash(chat);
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

/// The starting state, which must be JSON within the page API's bound.
pub fn starting_state(files: &Files) -> Result<Option<Vec<u8>>> {
    let Some(path) = files.app.state.as_deref() else {
        return Ok(None);
    };
    let bytes = files.get(path).context("No state file")?;
    ensure!(bytes.len() <= MAX_STATE, "The state is over 256 KiB");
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

/// What `use` did.
pub struct Used {
    pub instance: Instance,
    pub notes: Option<String>,
    pub started: bool,
    pub updated: bool,
}

impl Instances {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is not valid", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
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
        let page = page_name(id, name, chat)?;
        if let Some(other) = self.find(&page).filter(|i| i.app != full) {
            bail!(
                "This chat's page {page} is {} already: start this one with --name",
                other.app
            );
        }
        let files = store.files(full)?;
        let html = assembled(&files)?;
        let state = starting_state(&files)?;
        let pages = &store.paths.pages;
        std::fs::create_dir_all(pages)?;
        store::write_file(&page_file(pages, &page), html.as_bytes())?;
        let state_path = state_file(pages, &page);
        if let Some(state) = state
            && !state_path.exists()
        {
            store::write_file(&state_path, &state)?;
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
