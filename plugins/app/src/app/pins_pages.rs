//! Pages: the links a reply carries, their files and titles,
//! and the pages pinned to each chat.
use super::*;
use vendetta_chat_router::router::Home;
use vendetta_protocol::{PageNames, PageOwner};
pub(super) use vendetta_protocol_rt::page_state::{page_file, valid_page_name};

/// Pages whose chat is remembered; the oldest go first.
pub(super) const MAX_PAGE_CHATS: usize = 500;

/// The most pages one chat pins.
pub(crate) const MAX_PINS: usize = 10;

/// How often pinned pages are checked for a rewrite.
#[cfg(not(test))]
pub(super) const PIN_CHECK: Duration = Duration::from_secs(2);

#[cfg(test)]
pub(super) const PIN_CHECK: Duration = Duration::ZERO;

/// Where the page a device names is kept.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PageHome {
    /// In this pages folder, by this name.
    Here(String),
    /// In another worker's, by its name there; what is here is a copy, by the
    /// name the fleet has for it (`vendetta_protocol::fleet_page`).
    On { worker: String, page: String },
}

impl State {
    /// Where the page a device names `name` is kept: this worker's own may be
    /// named as the coordinator's app names it.
    pub(crate) fn page_home(&self, name: &str) -> PageHome {
        let own = self.self_worker.as_ref().map(|worker| &worker.name);
        let named = self
            .worker_names
            .iter()
            .chain(own)
            .filter_map(|worker| Some((worker, vendetta_protocol::page_of(worker, name)?)))
            .max_by_key(|(worker, _)| worker.len());
        match named {
            Some((worker, page)) if Some(worker) == own => PageHome::Here(page.to_owned()),
            Some((worker, page)) => PageHome::On {
                worker: worker.clone(),
                page: page.to_owned(),
            },
            None => PageHome::Here(name.to_owned()),
        }
    }

    /// Whether the page a web link names is another worker's, or a sandbox's of
    /// this one: what is here of it may be old, so `open` reads it there.
    pub(crate) fn page_elsewhere(&self, name: &str) -> bool {
        match self.page_home(name) {
            PageHome::On { .. } => true,
            PageHome::Here(page) => {
                // The coordinator's app reads a page it can't place on this worker.
                let own = self.own_worker.as_ref().map(|worker| worker.id.as_str());
                let own = self.own_id().or(own);
                let owner = (self.page_names(own)).map(|names| names.owner(&page));
                self.sandboxes.iter().any(|(topic, sandbox)| {
                    let on = self.topic_workers.get(topic);
                    (self.locals.contains(topic) || on.is_some_and(|at| own == Some(&*at.id)))
                        && match &owner {
                            Some(owner) => owner.as_ref().is_some_and(|owner| {
                                owner.person.is_none() && owner.sandbox == sandbox.name
                            }),
                            None => page
                                .strip_prefix(sandbox.name.as_str())
                                .is_some_and(|rest| rest.starts_with("--")),
                        }
                })
            }
        }
    }

    /// The sandboxes of the workers that just answered, by id (none for this
    /// app's). One that did not keeps those it last had.
    pub(crate) fn set_page_sandboxes(
        &mut self,
        answered: impl IntoIterator<Item = (Option<String>, BTreeSet<String>)>,
    ) {
        self.page_sandboxes.extend(answered);
    }

    /// The other people, by name, as just read.
    pub(crate) fn set_page_people(&mut self, people: Vec<String>) {
        self.page_people = Some(people);
    }

    /// The names the pages of the worker `id` start with: those listed, and
    /// those the chats here name. None until that worker's were read.
    fn page_names(&self, id: Option<&str>) -> Option<PageNames> {
        let own = self.own_worker.as_ref().or(self.self_worker.as_ref());
        let own = self.own_id().or(own.map(|own| own.id.as_str()));
        let here = |at: Option<&str>| at.or(own) == id.or(own);
        let at = id.filter(|id| Some(*id) != own).map(str::to_owned);
        let mut names = PageNames {
            sandboxes: self.page_sandboxes.get(&at)?.clone(),
            ..PageNames::default()
        };
        // The pages of other workers are kept beside this one's.
        if at.is_none() {
            let own = self.worker_ids.iter().position(|id| Some(&**id) == own);
            let others = self.worker_names.iter().enumerate();
            let others = others.filter(|(index, _)| Some(*index) != own);
            names.workers = others.map(|(_, name)| name.clone()).collect();
        }
        for person in self.page_people.as_ref()? {
            names.people.entry(person.clone()).or_default();
        }
        for key in self.conversation_keys.values() {
            let (at, inner) = match vendetta_protocol::worker_identity(key) {
                Some((at, inner)) => (Some(at), inner),
                None => (None, key.as_str()),
            };
            let (person, inner) = match vendetta_protocol::peer_identity(inner) {
                Some((person, inner)) => (Some(person), inner),
                None => (None, inner),
            };
            if person.is_none() && !here(at) {
                continue;
            }
            if let Some((sandbox, _)) = vendetta_protocol::sandbox_identity(inner) {
                names.add(PageOwner {
                    person: person.map(str::to_owned),
                    sandbox: sandbox.to_owned(),
                });
            }
        }
        Some(names)
    }

    /// [`Home::shows`], by the names known here.
    pub(super) fn home_shows(&self, home: &Home, page: &str) -> Option<bool> {
        // Every chat outside a sandbox comes here too.
        if home.sandbox.is_none() {
            return home.shows(page, None);
        }
        let id = vendetta_protocol::worker_identity(&home.key).map(|(id, _)| id);
        home.shows(page, self.page_names(id).as_ref())
    }

    /// A chat's pinned pages as their files now are; a page whose file is
    /// gone, or that its agent may not show, is left out.
    pub(super) fn pins(&self, topic: &TopicMeta) -> Vec<wire::Pin> {
        topic
            .pins
            .iter()
            .filter_map(|page| {
                let info = self.pin_info(&topic.id, page)?;
                Some(wire::Pin {
                    page: page.clone(),
                    title: info.title,
                    blob: info.blob,
                })
            })
            .collect()
    }

    /// A page pinned to `topic`, while its chat shows it.
    fn pin_info(&self, topic: &str, page: &str) -> Option<PageInfo> {
        self.page_info(page)
            .filter(|_| self.shown_in(topic, page) != Some(false))
    }

    /// A page's current blob ID and title, read again only when its file changed.
    pub(super) fn page_info(&self, page: &str) -> Option<PageInfo> {
        let (_, path) = page_file(&self.pages, page).ok()?;
        let metadata = fs::metadata(&path).ok()?;
        let stamp = (
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ino(),
        );
        if let Some(info) = self
            .page_cache
            .borrow()
            .get(page)
            .filter(|info| info.stamp == stamp)
        {
            return Some(info.clone());
        }
        let read = read_page(&path, &self.pages)?;
        let info = PageInfo {
            stamp,
            blob: page_blob_id(&read),
            title: page_title(&read.bytes, page),
        };
        let mut cache = self.page_cache.borrow_mut();
        if cache.len() >= MAX_PAGE_CHATS {
            cache.clear();
        }
        cache.insert(page.to_owned(), info.clone());
        Some(info)
    }

    /// Whose pages the replies in a chat link, by its conversation's key: that
    /// names its worker, person and sandbox once its agent is gone too. None
    /// while the chat, or its worker's name, is not known.
    fn pages_home(&self, topic: &str) -> Option<Home> {
        let key = self.conversation_keys.get(topic)?;
        let (id, inner) = match vendetta_protocol::worker_identity(key) {
            Some((id, inner)) => (Some(id), inner),
            None => (None, key.as_str()),
        };
        let own = self.own_worker.as_ref().or(self.self_worker.as_ref());
        let other = id.filter(|id| {
            self.own_id() != Some(*id) && own.is_none_or(|own| own.id.as_str() != *id)
        });
        let (person, inner) = match vendetta_protocol::peer_identity(inner) {
            Some((person, inner)) => (Some(person.to_owned()), inner),
            None => (None, inner),
        };
        // The coordinator's app runs away from every worker, the one it is relayed through too.
        let relayed = self.own_worker.is_some();
        let server = self.web.as_ref().map(|web| web.own().to_owned());
        let at = other.or(own.map(|own| own.id.as_str()));
        let address = || {
            let worker = self.workers.iter().find(|worker| Some(&*worker.id) == at)?;
            vendetta_protocol::web_base(worker.url.as_deref()?)
        };
        Some(Home {
            away: other.is_some() || relayed,
            worker: match other {
                Some(id) => Some(self.worker_name(id)?.to_owned()),
                None => own.map(|own| own.name.clone()),
            },
            client: match other.is_some() || relayed {
                true => address(),
                false => server.clone(),
            },
            fleet: match relayed {
                true => server,
                false => (self.coordinator_app.as_deref()).and_then(vendetta_protocol::web_base),
            },
            sandbox: vendetta_protocol::sandbox_identity(inner).map(|(name, _)| name.to_owned()),
            person,
            key: key.clone(),
        })
    }

    /// Whether the agent of the chat `topic` may show `page`, as a device names
    /// it, by the one rule its cards follow ([`Home::shows`]). None while whose
    /// pages the chat has is not known.
    fn shown_in(&self, topic: &str, page: &str) -> Option<bool> {
        let home = self.pages_home(topic)?;
        let page = match self.page_home(page) {
            PageHome::Here(own) => own,
            PageHome::On { .. } => page.to_owned(),
        };
        // The coordinator's app has its worker's pages by their own names too.
        let own = (self.own_worker.as_ref())
            .filter(|_| !page.contains('~') && home.person.is_none())
            .map(|own| vendetta_protocol::fleet_page(&own.name, &page));
        match own.map(|page| self.home_shows(&home, &page)) {
            Some(Some(false)) | None => self.home_shows(&home, &page),
            Some(shown) => shown,
        }
    }

    /// Refuses the page `reply` holds, as a worker answered for the chat
    /// `topic`, when it says that the page is another sandbox's.
    pub(crate) fn check_takes(&self, topic: Option<&str>, reply: &Value) -> Result<()> {
        let home = topic.and_then(|topic| self.pages_home(topic));
        ensure!(
            home.is_none_or(|home| home.takes(reply)),
            "page_not_shown: This chat's agent has no page of that name."
        );
        Ok(())
    }

    /// Refuses a page that the agent of the chat `topic` may not show, however a
    /// device came to name it. The root chat, `None`, has no agent.
    pub(crate) fn check_shown(&self, topic: Option<&str>, page: &str) -> Result<()> {
        let Some(topic) = topic else { return Ok(()) };
        let shown = self
            .shown_in(topic, page)
            .context("Which pages this chat has is not known yet. Try again in a moment.")?;
        ensure!(
            shown,
            "page_not_shown: This chat's agent has no page of that name."
        );
        Ok(())
    }

    /// A final reply as its agent wrote it, with its page links pointed at the
    /// pages kept here, and those pages; none where it links none.
    pub(super) fn linked_pages(
        &self,
        topic: Option<&str>,
        text: &str,
    ) -> Option<(String, Vec<wire::BlobRef>)> {
        // Every row drawn comes here: most name no page.
        let names = [".html", "?page=", "/view/"];
        if !names.iter().any(|name| text.contains(name)) {
            return None;
        }
        let home = self.pages_home(topic?)?;
        let web = self.web.as_ref();
        let ours = |server: &str| {
            let known = [&home.client, &home.fleet];
            known.iter().any(|known| known.as_deref() == Some(server))
                || web.is_some_and(|web| web.own() == server)
        };
        let text = home.point_at_kept(text, &self.pages, ours, |page| Some(web?.page(page)));
        let linked = page_links(&text, &self.pages, web, |page| self.page_elsewhere(page));
        let pages = linked.files.iter().filter_map(|path| {
            let name = Path::new(path).file_stem()?.to_str()?;
            let shown = self.home_shows(&home, name) == Some(true);
            let info = shown.then(|| self.page_info(name))??;
            Some(wire::BlobRef {
                id: info.blob,
                mime: "text/html".into(),
                size: u32::try_from(info.stamp.0).ok()?,
                width: None,
                height: None,
                file_name: Some(name.to_owned()),
                duration: None,
                subtitles: Vec::new(),
                duration_ms: None,
                frame_rate: None,
            })
        });
        let pages = pages.collect();
        Some((text, pages))
    }

    /// Remembers the chat a page was delivered or pinned in, for `open`.
    /// The caller saves.
    pub(super) fn page_seen(&mut self, page: &str, topic: Option<&str>) {
        let chats = &mut self.persisted.page_chats;
        chats.retain(|chat| chat.page != page);
        chats.push(PageChat {
            page: page.to_owned(),
            topic: topic.map(str::to_owned),
        });
        let excess = chats.len().saturating_sub(MAX_PAGE_CHATS);
        chats.drain(..excess);
    }

    /// The chat a page was last delivered or pinned in, while it still exists.
    fn page_topic(&self, page: &str) -> Option<String> {
        self.persisted
            .page_chats
            .iter()
            .find(|chat| chat.page == page)
            .and_then(|chat| chat.topic.clone())
            .filter(|topic| self.topic(topic).is_some())
    }

    /// A page by name as the web client opens it: its current blob ID and
    /// title, and the chat it was last delivered or pinned in, while that one's
    /// agent may show it, else `from`, the chat it is opened from (`null` for
    /// the root chat or none). `copy`: what is here of another worker's may be
    /// older than the page, as is all that is left of a worker's no longer in
    /// the fleet.
    pub(crate) fn open_page(&self, from: Option<&str>, page: &str, copy: bool) -> Result<Value> {
        self.check_shown(from, page)?;
        let (own, left) = match self.page_home(page) {
            PageHome::Here(own) => {
                let left = own.contains('~');
                (own, left)
            }
            PageHome::On { .. } => (page.to_owned(), false),
        };
        let page = own.as_str();
        ensure!(valid_page_name(page), "That is not a page");
        let info = self
            .page_info(page)
            .context("That page is no longer in the pages folder")?;
        let topic = self
            .page_topic(page)
            .filter(|topic| self.shown_in(topic, page) != Some(false))
            .or_else(|| from.map(str::to_owned));
        let mut opened = json!({"blob": info.blob, "title": info.title, "topic": topic});
        if copy || left {
            opened["copy"] = json!(true);
        }
        Ok(opened)
    }

    /// Where the agent of `topic` finds `page`, whose file here is `path`: the
    /// copy of a page made elsewhere is in the agent's own pages folder, under
    /// its own name.
    pub(super) fn page_place(&self, topic: Option<&str>, page: &str, path: &Path) -> String {
        let worker = topic.and_then(|topic| self.listed_worker(topic));
        let mut own = worker
            .and_then(|worker| vendetta_protocol::page_of(&worker.name, page))
            .unwrap_or(page);
        if let Some(sandbox) = topic.and_then(|topic| self.sandboxes.get(topic)) {
            own = own
                .strip_prefix(sandbox.name.as_str())
                .and_then(|rest| rest.strip_prefix("--"))
                .unwrap_or(own);
        }
        if own == page {
            path.display().to_string()
        } else {
            format!("{own}.html in your pages folder")
        }
    }

    /// Pins a page to a chat, after the chat's other pins; a page already
    /// pinned stays where it is. Every device gets the chat's `topic` event.
    pub(crate) fn pin_page(&mut self, topic: &str, blob: &str) -> Result<()> {
        let page = page_name(blob).context("That is not a page")?.to_owned();
        let meta = self
            .topic(topic)
            .context("Only agent chats have pinned pages")?
            .clone();
        self.page_info(&page)
            .context("That page is no longer in the pages folder")?;
        self.check_shown(Some(topic), &page)?;
        if !meta.pins.contains(&page) {
            // Pages the chat no longer shows make room first.
            let mut pins: Vec<String> = meta
                .pins
                .iter()
                .filter(|pinned| {
                    meta.pins.len() < MAX_PINS || self.pin_info(topic, pinned).is_some()
                })
                .cloned()
                .collect();
            ensure!(
                pins.len() < MAX_PINS,
                "A chat pins at most ten pages; unpin one first"
            );
            pins.push(page.clone());
            self.set_pins(topic, pins)?;
        }
        self.page_seen(&page, Some(topic));
        let _ = self.save();
        let meta = self.topic(topic).expect("checked").clone();
        self.emit_topic(&meta);
        Ok(())
    }

    /// Unpins a page from a chat by its name; every device gets the chat's
    /// `topic` event.
    pub(crate) fn unpin_page(&mut self, topic: &str, page: &str) -> Result<()> {
        let meta = self
            .topic(topic)
            .context("Only agent chats have pinned pages")?
            .clone();
        if meta.pins.iter().any(|pinned| pinned == page) {
            let pins = meta
                .pins
                .iter()
                .filter(|pinned| *pinned != page)
                .cloned()
                .collect();
            self.set_pins(topic, pins)?;
        }
        let meta = self.topic(topic).expect("checked").clone();
        self.emit_topic(&meta);
        Ok(())
    }

    pub(super) fn set_pins(&mut self, topic: &str, pins: Vec<String>) -> Result<()> {
        let meta = self.persisted.topics.get_mut(topic).expect("checked");
        let previous = std::mem::replace(&mut meta.pins, pins);
        if let Err(error) = self.save() {
            self.persisted.topics.get_mut(topic).expect("checked").pins = previous;
            return Err(error);
        }
        Ok(())
    }

    /// Tells every device about pinned pages that were rewritten, removed,
    /// or came back since the chat's last `topic` event. Bounded: a stat per
    /// pin, and a read of each changed page.
    pub(super) fn watch_pins(&mut self) {
        if self
            .pins_checked
            .is_some_and(|checked| checked.elapsed() < PIN_CHECK)
        {
            return;
        }
        self.pins_checked = Some(Instant::now());
        let changed: Vec<TopicMeta> = self
            .persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted)
            .filter(|topic| !topic.pins.is_empty() || self.shown_pins.contains_key(&topic.id))
            .filter(|topic| {
                self.pins(topic).as_slice()
                    != self
                        .shown_pins
                        .get(&topic.id)
                        .map_or(&[][..], Vec::as_slice)
            })
            .cloned()
            .collect();
        for topic in changed {
            self.emit_topic(&topic);
        }
    }
}

/// A reply anchor as `vendetta_protocol::reference` makes them.
pub(super) fn valid_anchor(anchor: &str) -> bool {
    anchor.len() == vendetta_protocol::reference::ANCHOR_LEN
        && anchor
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The most pages one reply carries, and the largest page.
pub(super) const MAX_PAGES: usize = 3;

pub(super) const MAX_PAGE_BYTES: u64 = 2 * 1024 * 1024;

/// The pages a reply links.
#[derive(Default)]
pub(crate) struct Linked {
    /// Those inside the pages folder, as canonical paths.
    pub(crate) files: Vec<String>,
    /// Those kept elsewhere, by name: read there when they are opened.
    pub(crate) elsewhere: Vec<String>,
}

/// Links in a reply to HTML pages: `file://` and absolute paths, and web links
/// to one of this endpoint's, as `web` makes them, also written bare. Anything outside the folder, or not a regular `.html` file, is
/// ignored.
pub(crate) fn page_links(
    text: &str,
    directory: &Path,
    web: Option<&vendetta_protocol::WebClient>,
    elsewhere: impl Fn(&str) -> bool,
) -> Linked {
    use pulldown_cmark::{Event, Parser, Tag};
    let mut linked = Linked::default();
    let web = |link: &str| {
        let (server, page) = vendetta_protocol::web::linked_page(link)?;
        (server == web?.own() && valid_page_name(&page)).then_some(page)
    };
    let mut targets = Vec::new();
    let mut named = |page: String, targets: &mut Vec<PathBuf>| {
        if !elsewhere(&page) {
            targets.push(directory.join(format!("{page}.html")));
        } else if !linked.elsewhere.contains(&page) && linked.elsewhere.len() < MAX_PAGES {
            linked.elsewhere.push(page);
        }
    };
    for event in Parser::new(text) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                let target = dest_url.as_ref();
                if let Some(page) = web(target) {
                    named(page, &mut targets);
                    continue;
                }
                let raw = target.strip_prefix("file://").unwrap_or(target);
                targets.push(PathBuf::from(raw.replace("%20", " ")));
            }
            // A web link written bare.
            Event::Text(text) => {
                for (at, _) in text.match_indices("http") {
                    let link = text[at..]
                        .split(|ch: char| ch.is_whitespace() || "()<>[]\"'`".contains(ch))
                        .next()
                        .unwrap_or_default()
                        .trim_end_matches(['.', ',', ';', ':', '!', '?']);
                    if let Some(page) = web(link) {
                        named(page, &mut targets);
                    }
                }
            }
            _ => {}
        }
    }
    let Ok(root) = std::fs::canonicalize(directory) else {
        return linked;
    };
    let pages = &mut linked.files;
    for path in targets {
        if !path.is_absolute() || path.extension().is_none_or(|ext| ext != "html") {
            continue;
        }
        let Ok(path) = std::fs::canonicalize(path) else {
            continue;
        };
        let Some(path) = path
            .to_str()
            .filter(|_| path.starts_with(&root))
            .map(str::to_owned)
        else {
            continue;
        };
        if !pages.contains(&path) && pages.len() < MAX_PAGES {
            pages.push(path);
        }
    }
    linked
}

pub(super) struct Page {
    pub(super) name: String,
    pub(super) bytes: Vec<u8>,
}

/// A page's bytes, rechecked at delivery: still inside the folder, a regular
/// file, and within the size limit.
pub(super) fn read_page(path: &Path, directory: &Path) -> Option<Page> {
    let root = std::fs::canonicalize(directory).ok()?;
    let path = std::fs::canonicalize(path).ok()?;
    let metadata = std::fs::metadata(&path).ok()?;
    if !path.starts_with(&root) || !metadata.is_file() || metadata.len() > MAX_PAGE_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let name = path.file_stem()?.to_string_lossy().into_owned();
    Some(Page { name, bytes })
}

/// A page's blob ID names its file and pins its content, so the page can be
/// read again from the folder once the server no longer holds it.
pub(super) fn page_blob_id(page: &Page) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(&page.bytes);
    let hash: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("p{hash}.{}", page.name)
}

/// A page by its blob ID, from the folder, while its file still holds the
/// same content.
pub(crate) fn stored_page(id: &str, directory: &Path) -> Option<Blob> {
    let (_, name) = id.strip_prefix('p')?.split_once('.')?;
    let page = read_page(&directory.join(format!("{name}.html")), directory)?;
    (page_blob_id(&page) == id).then(|| Blob {
        bytes: Arc::new(page.bytes),
        mime: "text/html".into(),
        owner: false,
        topic: None,
        file_name: Some(page.name),
        duration: None,
    })
}

/// A page's current blob ID, for tests outside this module.
#[cfg(test)]
pub(crate) fn current_page_blob(directory: &Path, page: &str) -> Option<String> {
    read_page(&directory.join(format!("{page}.html")), directory).map(|page| page_blob_id(&page))
}

/// The page a blob ID names: its file name without `.html`. Every blob ID a
/// page has had names it, whatever content it pinned.
pub(crate) fn page_name(blob: &str) -> Option<&str> {
    let (hash, name) = blob.strip_prefix('p')?.split_once('.')?;
    (hash.len() == 16
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        && valid_page_name(name))
    .then_some(name)
}

/// The most of a page searched for its title.
pub(super) const TITLE_SCAN: usize = 64 * 1024;

pub(super) const MAX_TITLE_CHARS: usize = 120;

/// A page's `<title>` as one line of plain text, else its file name made
/// readable.
pub(super) fn page_title(bytes: &[u8], page: &str) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(TITLE_SCAN)]);
    // ASCII lowercasing keeps every byte offset.
    let lower = head.to_ascii_lowercase();
    let end = lower.find("</head").unwrap_or(lower.len());
    let title = lower[..end]
        .match_indices("<title")
        .find(|(at, _)| {
            lower[at + 6..]
                .chars()
                .next()
                .is_some_and(|ch| ch == '>' || ch.is_ascii_whitespace())
        })
        .and_then(|(at, _)| {
            let start = at + lower[at..].find('>')? + 1;
            let length = lower[start..].find("</title")?;
            Some(unescape_html(&head[start..start + length]))
        })
        .map(|title| {
            title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .filter(|ch| !ch.is_control())
                .take(MAX_TITLE_CHARS)
                .collect::<String>()
        })
        .filter(|title| !title.is_empty());
    title.unwrap_or_else(|| readable_page_name(page))
}

/// `2026-10-29-arms-delts-core` reads as `Arms delts core`.
pub(super) fn readable_page_name(page: &str) -> String {
    let bytes = page.as_bytes();
    let dated = bytes.len() > 11
        && bytes[..10]
            .iter()
            .enumerate()
            .all(|(index, byte)| match index {
                4 | 7 => *byte == b'-',
                _ => byte.is_ascii_digit(),
            })
        && matches!(bytes[10], b'-' | b'_');
    let rest = if dated { &page[11..] } else { page };
    let words = rest
        .split(['-', '_', ' '])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first
            .to_uppercase()
            .chain(chars)
            .take(MAX_TITLE_CHARS)
            .collect(),
        None => page.chars().take(MAX_TITLE_CHARS).collect(),
    }
}

/// HTML character references in a title: the named ones titles use and
/// numeric ones. Anything else stays as written.
pub(super) fn unescape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let reference = rest[1..]
            .find(';')
            .filter(|end| *end <= 10)
            .map(|end| &rest[1..=end]);
        let decoded = reference.and_then(|name| match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "middot" => Some('·'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            _ => {
                let number = name.strip_prefix('#')?;
                let code = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => number.parse().ok()?,
                };
                char::from_u32(code)
            }
        });
        match (reference, decoded) {
            (Some(name), Some(ch)) => {
                out.push(ch);
                rest = &rest[name.len() + 2..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The line before what the owner sent from a page: which page, and its file
/// ([`State::page_place`]).
pub(super) const FROM_PAGE: &str = "Sent from the Vendetta page ";

pub(super) fn page_prompt(title: &str, place: &str, text: &str) -> String {
    format!(
        "{FROM_PAGE}{} ({}):\n{text}",
        wire::quoted_json(title),
        wire::single_line(place)
    )
}

/// The page's title and what the owner sent from it, from a prompt that
/// begins with [`page_prompt`]'s line.
pub(super) fn from_page(prompt: &str) -> Option<(String, &str)> {
    let rest = prompt.strip_prefix(FROM_PAGE)?;
    let (line, text) = rest.split_once('\n')?;
    let mut titles = serde_json::Deserializer::from_str(line).into_iter::<String>();
    let title = titles.next()?.ok()?;
    let after = &line[titles.byte_offset()..];
    (after.starts_with(" (") && after.ends_with("):")).then_some((title, text))
}
