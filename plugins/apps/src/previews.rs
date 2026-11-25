//! Every app shows itself (docs/dev/plans/marketplace.md): a preview page per app that
//! may run, `preview-SOURCE-ID` in the pages folder with its starting state, written when
//! the app is first listed or changes and removed with it; an added source's files are
//! fetched for it, a little each publish. A reviewed source's app waiting for the owner
//! gets one only when its page is opened, from files fetched then.

use crate::instances;
use crate::store::{self, Files, Store, digest};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long one sync fetches added sources' files before leaving the rest to the next.
const FETCH_BUDGET: Duration = Duration::from_secs(20);
/// How long an app whose files did not fetch waits before the next try.
const RETRY: Duration = Duration::from_secs(600);

/// A preview page's name: `preview-SOURCE-ID`.
pub fn page_of(full: &str) -> String {
    format!("preview-{}", full.replacen('/', "-", 1))
}

/// Whether a page is a preview, never an app in use.
pub fn is_preview(page: &str) -> bool {
    page.starts_with("preview-")
}

/// The previews written, by app, with the digest each was written from.
#[derive(Default, Deserialize, Serialize)]
pub struct Previews {
    written: BTreeMap<String, String>,
    #[serde(skip)]
    path: PathBuf,
    /// Apps whose files did not fetch, by the digest tried, and when.
    #[serde(skip)]
    failed: BTreeMap<String, (String, Instant)>,
}

impl Previews {
    pub fn load(store: &Store) -> Result<Self> {
        let path = store.paths.state.join("previews.json");
        let mut previews: Self = store::load_json(&path)?;
        previews.path = path;
        Ok(previews)
    }

    /// The preview page an app has now, if any.
    pub fn page(&self, full: &str) -> Option<String> {
        self.written.contains_key(full).then(|| page_of(full))
    }

    /// The app's preview when it was written from what the app is now: the version that
    /// runs, else (a reviewed source's app waiting for the owner) the one listed.
    pub fn current(&self, store: &Store, full: &str) -> Option<String> {
        let now = match store.runnable(full) {
            Ok(app) => digest(&app),
            Err(_) => digest(store.listed(full).ok()?.1),
        };
        (self.written.get(full) == Some(&now)).then(|| page_of(full))
    }

    /// Writes a preview for every app that may run whose was not written from what it is
    /// now, and removes those of apps no longer listed. True when any changed. An added
    /// source's files are fetched within [`FETCH_BUDGET`]; one that fails waits [`RETRY`].
    pub fn sync(&mut self, store: &Store) -> Result<bool> {
        let started = Instant::now();
        let mut changed = false;
        let mut listed = Vec::new();
        for catalog in store.sources() {
            let Some(index) = &catalog.index else {
                continue;
            };
            for app in &index.apps {
                let full = format!("{}/{}", catalog.name, app.id);
                listed.push(full.clone());
                let Ok(runs) = store.runnable(&full) else {
                    continue;
                };
                let now = digest(&runs);
                let file = instances::page_file(&store.paths.pages, &page_of(&full));
                if self.written.get(&full) == Some(&now) && file.is_file() {
                    continue;
                }
                if !store.fetched(&full) {
                    let failed = self
                        .failed
                        .get(&full)
                        .is_some_and(|(at, when)| *at == now && when.elapsed() < RETRY);
                    if failed || started.elapsed() >= FETCH_BUDGET {
                        continue;
                    }
                    if let Err(error) = store.fetch_runnable(&full) {
                        eprintln!("vendetta-apps: preview of {full}: {error:#}");
                        self.failed.insert(full, (now, Instant::now()));
                        continue;
                    }
                }
                // One app's failure leaves that app without a preview, never the others.
                match store
                    .files(&full)
                    .and_then(|files| write(store, &full, &files))
                {
                    Ok(()) => {
                        self.written.insert(full, now);
                        changed = true;
                    }
                    Err(error) => eprintln!("vendetta-apps: preview of {full}: {error:#}"),
                }
            }
        }
        let gone: Vec<String> = self
            .written
            .keys()
            .filter(|full| !listed.contains(full))
            .cloned()
            .collect();
        for full in gone {
            remove(store, &full);
            self.written.remove(&full);
            changed = true;
        }
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    /// The preview an app's page shows: as `sync` keeps it, or for a reviewed source's app
    /// waiting for the owner, written now from files fetched and checked as listed.
    pub fn ensure(&mut self, store: &Store, full: &str) -> Result<String> {
        if store.runnable(full).is_ok() {
            self.sync(store)?;
            return self
                .page(full)
                .ok_or_else(|| anyhow::anyhow!("No preview of {full}"));
        }
        let (_, listed) = store.listed(full)?;
        let now = digest(listed);
        let file = instances::page_file(&store.paths.pages, &page_of(full));
        if self.written.get(full) != Some(&now) || !file.is_file() {
            store.fetch_files(full)?;
            let files = store.listed_files(full)?;
            write(store, full, &files)?;
            self.written.insert(full.to_owned(), now);
            self.save()?;
        }
        Ok(page_of(full))
    }

    fn save(&self) -> Result<()> {
        store::save_json(&self.path, &self.written_only())
    }

    fn written_only(&self) -> Self {
        Self {
            written: self.written.clone(),
            path: PathBuf::new(),
            failed: BTreeMap::new(),
        }
    }
}

/// The app assembled with its preview state (else its starting state), as the preview page.
fn write(store: &Store, full: &str, files: &Files) -> Result<()> {
    let page = page_of(full);
    let pages = &store.paths.pages;
    std::fs::create_dir_all(pages)?;
    let html = instances::assembled(files)?;
    store::write_file(&instances::page_file(pages, &page), html.as_bytes())?;
    let state = instances::state_file(pages, &page);
    match instances::preview_state(files)? {
        Some(bytes) => store::write_file(&state, &bytes)?,
        None => {
            let _ = std::fs::remove_file(state);
        }
    }
    Ok(())
}

fn remove(store: &Store, full: &str) {
    let page = page_of(full);
    let _ = std::fs::remove_file(instances::page_file(&store.paths.pages, &page));
    let _ = std::fs::remove_file(instances::state_file(&store.paths.pages, &page));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::{Fake, sources};

    #[test]
    fn every_app_that_runs_keeps_a_preview_rewritten_when_it_changes_and_removed_with_it() {
        let root = tempfile::tempdir().unwrap();
        let store = sources(root.path(), &Fake::default());
        let mut previews = Previews::load(&store).unwrap();
        assert!(previews.sync(&store).unwrap(), "first listed: written");
        let page = instances::page_file(&store.paths.pages, "preview-vendetta-gym");
        assert!(page.is_file());
        assert_eq!(
            previews.page("vendetta/gym").as_deref(),
            Some("preview-vendetta-gym")
        );
        assert!(
            !previews.sync(&store).unwrap(),
            "unchanged: not written again"
        );
        // A preview that went missing comes back.
        std::fs::remove_file(&page).unwrap();
        assert!(previews.sync(&store).unwrap());
        assert!(page.is_file());
        // A new version is written over it.
        let official = store.paths.market.join("vendetta");
        std::fs::write(
            official.join("gym/index.html"),
            crate::store::tests::PAGE.replace("<p>Hi</p>", "<p>Two</p>"),
        )
        .unwrap();
        let index = crate::manifest::index_of(&official, Some("Vendetta")).unwrap();
        std::fs::write(
            official.join("index.json"),
            crate::manifest::to_text(&index).unwrap(),
        )
        .unwrap();
        let mut store = store;
        store.read_all();
        assert!(previews.sync(&store).unwrap(), "changed: written again");
        assert!(
            std::fs::read_to_string(&page)
                .unwrap()
                .contains("<p>Two</p>")
        );
        // An app's preview state is the preview's, never an instance's.
        std::fs::write(
            official.join("gym/preview.json"),
            "{\"version\":1,\"shown\":true}",
        )
        .unwrap();
        let app = official.join("gym/app.json");
        let manifest = std::fs::read_to_string(&app).unwrap();
        std::fs::write(
            &app,
            manifest.replace(
                "\"state\":\"state.json\"",
                "\"state\":\"state.json\",\"preview_state\":\"preview.json\"",
            ),
        )
        .unwrap();
        let index = crate::manifest::index_of(&official, Some("Vendetta")).unwrap();
        std::fs::write(
            official.join("index.json"),
            crate::manifest::to_text(&index).unwrap(),
        )
        .unwrap();
        store.read_all();
        assert!(previews.sync(&store).unwrap());
        let state = instances::state_file(&store.paths.pages, "preview-vendetta-gym");
        assert_eq!(
            std::fs::read_to_string(state).unwrap(),
            "{\"version\":1,\"shown\":true}"
        );
        let used = crate::instances::Instances::default()
            .start(&store, "vendetta/gym", None, "chat-a")
            .unwrap();
        let started = instances::state_file(&store.paths.pages, &used.instance.page);
        assert_eq!(std::fs::read_to_string(started).unwrap(), "{\"version\":1}");
        // Kept across restarts.
        assert!(!Previews::load(&store).unwrap().sync(&store).unwrap());
        // An app no longer listed loses its preview.
        previews.written.insert("vendetta/gone".into(), "x".into());
        std::fs::write(
            instances::page_file(&store.paths.pages, "preview-vendetta-gone"),
            "x",
        )
        .unwrap();
        assert!(previews.sync(&store).unwrap());
        assert!(!instances::page_file(&store.paths.pages, "preview-vendetta-gone").exists());
        assert!(is_preview("preview-vendetta-gym") && !is_preview("gym-log-a1b2c3"));
    }

    #[test]
    fn an_added_source_s_app_shows_itself_on_its_tile_once_fetched() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let mut store = sources(root.path(), &fake);
        store
            .add_source("ana", "https://ana.example/apps/index.json", false)
            .unwrap();
        let mut previews = Previews::load(&store).unwrap();
        assert!(previews.sync(&store).unwrap());
        assert_eq!(
            previews.current(&store, "ana/timer").as_deref(),
            Some("preview-ana-timer")
        );
        // A source that stops serving leaves the app without one, tried again later.
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let mut store = sources(root.path(), &fake);
        store
            .add_source("ana", "https://ana.example/apps/index.json", false)
            .unwrap();
        fake.0
            .borrow_mut()
            .retain(|url, _| url.ends_with("index.json"));
        let mut previews = Previews::load(&store).unwrap();
        previews.sync(&store).unwrap();
        let asked = fake.1.borrow().len();
        previews.sync(&store).unwrap();
        assert_eq!(fake.1.borrow().len(), asked, "not tried again at once");
        assert_eq!(previews.page("ana/timer"), None);
    }

    #[test]
    fn a_reviewed_source_s_app_waiting_gets_its_preview_only_when_its_page_opens() {
        let root = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let mut store = sources(root.path(), &fake);
        store
            .add_source("ana", "https://ana.example/apps/index.json", true)
            .unwrap();
        let mut previews = Previews::load(&store).unwrap();
        previews.sync(&store).unwrap();
        assert_eq!(previews.page("ana/timer"), None, "none on its tile");
        let asked = fake.1.borrow().len();
        assert_eq!(
            previews.ensure(&store, "ana/timer").unwrap(),
            "preview-ana-timer"
        );
        assert!(fake.1.borrow().len() > asked, "its files were fetched then");
        assert!(instances::page_file(&store.paths.pages, "preview-ana-timer").is_file());
        assert!(store.waits("ana/timer"), "and it still waits");
    }
}
