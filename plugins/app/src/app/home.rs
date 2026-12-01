//! Home Screen pins: the pages and apps the owner keeps on their phone's or
//! browser's Home Screen, each with the glance its saved state gives.
use super::*;

/// A pin's glance as its state file last read.
#[derive(Clone)]
pub(super) struct Glance {
    stamp: (u64, i64, i64, u64),
    text: Option<String>,
}

impl State {
    /// Every Home Screen pin as its page now is; a page whose file is gone is
    /// left out until it comes back.
    pub(crate) fn home_pins(&self) -> Vec<wire::HomePin> {
        self.persisted
            .home
            .iter()
            .filter_map(|page| {
                let info = self.page_info(page)?;
                Some(wire::HomePin {
                    page: page.clone(),
                    title: info.title,
                    blob: info.blob,
                    app: info.app,
                    icon: info.icon,
                    glance: self.glance(page),
                    topic: self.page_topic(page),
                })
            })
            .collect()
    }

    /// The chat a page was last delivered or pinned in, while it still exists.
    pub(super) fn page_topic(&self, page: &str) -> Option<String> {
        self.persisted
            .page_chats
            .iter()
            .find(|chat| chat.page == page)
            .and_then(|chat| chat.topic.clone())
            .filter(|topic| self.topic(topic).is_some())
    }

    /// The `glance` string of a page's saved state, one line, at most
    /// [`wire::MAX_GLANCE_CHARS`] characters; read again only when the file
    /// changed.
    fn glance(&self, page: &str) -> Option<String> {
        let path = self.pages.join(format!("{page}.state.json"));
        let Ok(metadata) = fs::metadata(&path) else {
            self.glance_cache.borrow_mut().remove(page);
            return None;
        };
        let stamp = (
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ino(),
        );
        if let Some(glance) = self.glance_cache.borrow().get(page)
            && glance.stamp == stamp
        {
            return glance.text.clone();
        }
        let text = (metadata.is_file() && metadata.len() as usize <= MAX_PAGE_STATE)
            .then(|| fs::read(&path).ok())
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|state| glance_text(&state["glance"]));
        self.glance_cache.borrow_mut().insert(
            page.to_owned(),
            Glance {
                stamp,
                text: text.clone(),
            },
        );
        text
    }

    /// Puts a page on the Home Screen after the others; one already there
    /// stays where it is. Every device gets the `home` event.
    pub(crate) fn pin_home(&mut self, page: &str) -> Result<()> {
        ensure!(valid_page_name(page), "That is not a page");
        self.page_info(page)
            .context("That page is no longer in the pages folder")?;
        if !self.persisted.home.iter().any(|pinned| pinned == page) {
            // Pages whose files are gone make room first.
            if self.persisted.home.len() >= wire::MAX_HOME_PINS {
                let kept: Vec<String> = self
                    .persisted
                    .home
                    .iter()
                    .filter(|pinned| self.page_info(pinned).is_some())
                    .cloned()
                    .collect();
                self.persisted.home = kept;
            }
            ensure!(
                self.persisted.home.len() < wire::MAX_HOME_PINS,
                "The Home Screen holds at most {} pins; remove one first",
                wire::MAX_HOME_PINS
            );
            self.persisted.home.push(page.to_owned());
            if let Err(error) = self.save() {
                self.persisted.home.pop();
                return Err(error);
            }
            // Cached from now on, as a pin.
            self.page_cache.borrow_mut().remove(page);
        }
        self.emit_home();
        Ok(())
    }

    /// Takes a page off the Home Screen by its name; every device gets the
    /// `home` event.
    pub(crate) fn unpin_home(&mut self, page: &str) -> Result<()> {
        if let Some(at) = self.persisted.home.iter().position(|pinned| pinned == page) {
            let removed = self.persisted.home.remove(at);
            if let Err(error) = self.save() {
                self.persisted.home.insert(at, removed);
                return Err(error);
            }
            self.glance_cache.borrow_mut().remove(page);
            let still_pinned = self
                .persisted
                .topics
                .values()
                .any(|topic| !topic.deleted && topic.pins.iter().any(|pinned| pinned == page));
            if !still_pinned {
                self.page_cache.borrow_mut().remove(page);
            }
        }
        self.emit_home();
        Ok(())
    }

    fn emit_home(&mut self) {
        let pins = self.home_pins();
        self.shown_home.clone_from(&pins);
        self.emit(json!({"type": "home", "pins": pins}));
    }

    /// Tells every device when a Home Screen pin's page or glance changed,
    /// went, or came back since the last `home` event. Checked with the
    /// chats' pins: a stat per pin, and a read of each changed file.
    pub(super) fn watch_home(&mut self) {
        if self.persisted.home.is_empty() && self.shown_home.is_empty() {
            return;
        }
        if self.home_pins() != self.shown_home {
            self.emit_home();
        }
    }
}

/// A glance as pins carry it: a string made one line and cut to
/// [`wire::MAX_GLANCE_CHARS`] characters; nothing when empty or not a string.
pub(super) fn glance_text(value: &Value) -> Option<String> {
    let line = value
        .as_str()?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut text: String = line
        .chars()
        .filter(|ch| !ch.is_control())
        .take(wire::MAX_GLANCE_CHARS)
        .collect();
    if line.chars().count() > wire::MAX_GLANCE_CHARS {
        text.pop();
        text.push('…');
    }
    (!text.is_empty()).then_some(text)
}
