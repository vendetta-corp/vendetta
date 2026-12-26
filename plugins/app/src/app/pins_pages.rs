//! Pages: the links a reply carries, their files, titles, and saved state,
//! and the pages pinned to each chat.
use super::*;

/// Pages whose chat is remembered; the oldest go first.
pub(super) const MAX_PAGE_CHATS: usize = 500;

/// The most pages one chat pins.
pub(crate) const MAX_PINS: usize = 10;

/// The largest state a page saves, serialized.
pub(crate) const MAX_PAGE_STATE: usize = 256 * 1024;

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
            PageHome::Here(page) => self.sandboxes.iter().any(|(topic, sandbox)| {
                self.locals.contains(topic)
                    && page
                        .strip_prefix(sandbox.name.as_str())
                        .is_some_and(|rest| rest.starts_with("--"))
            }),
        }
    }

    /// A chat's pinned pages as their files now are; a page whose file is
    /// gone is left out.
    pub(super) fn pins(&self, topic: &TopicMeta) -> Vec<wire::Pin> {
        topic
            .pins
            .iter()
            .filter_map(|page| {
                let info = self.page_info(page)?;
                Some(wire::Pin {
                    page: page.clone(),
                    title: info.title,
                    blob: info.blob,
                })
            })
            .collect()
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
        // Only pinned pages stay cached, so the cache stays bounded.
        if self
            .persisted
            .topics
            .values()
            .any(|topic| !topic.deleted && topic.pins.iter().any(|pinned| pinned == page))
        {
            self.page_cache
                .borrow_mut()
                .insert(page.to_owned(), info.clone());
        }
        Some(info)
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
    /// title, and the chat it was last delivered or pinned in (`null` for
    /// the root chat or none). `copy`: what is here of another worker's may be
    /// older than the page, as is all that is left of a worker's no longer in
    /// the fleet.
    pub(crate) fn open_page(&self, page: &str, copy: bool) -> Result<Value> {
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
        let topic = self.page_topic(page);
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
        if !meta.pins.contains(&page) {
            // Pages whose files are gone make room first.
            let mut pins: Vec<String> = meta
                .pins
                .iter()
                .filter(|pinned| meta.pins.len() < MAX_PINS || self.page_info(pinned).is_some())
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
        let pinned: HashSet<&String> = self
            .persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted)
            .flat_map(|topic| &topic.pins)
            .collect();
        self.page_cache
            .borrow_mut()
            .retain(|page, _| pinned.contains(page));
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
/// exactly `<web base>?page=<name>` for the endpoint's `public_url`, also
/// written bare. Anything outside the folder, or not a regular `.html` file, is
/// ignored.
pub(crate) fn page_links(
    text: &str,
    directory: &Path,
    public_url: Option<&str>,
    elsewhere: impl Fn(&str) -> bool,
) -> Linked {
    use pulldown_cmark::{Event, Parser, Tag};
    let mut linked = Linked::default();
    let base = public_url.and_then(vendetta_protocol::web_base);
    let web = |link: &str| {
        let page = vendetta_protocol::linked_page(link, public_url?)?;
        valid_page_name(&page).then_some(page)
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
                let Some(base) = &base else { continue };
                let prefix = format!("{base}?page=");
                for (at, _) in text.match_indices(&prefix) {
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

/// A page's file name without `.html`: one path component, not hidden, and
/// short enough to name its state file.
pub(super) fn valid_page_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|ch| ch == '/' || ch.is_control() || wire::LINE_BREAKS.contains(&ch))
}

/// The pages folder and a page's file in it, both canonical: a regular file
/// inside the folder, never one a link leads elsewhere.
pub(super) fn page_file(directory: &Path, page: &str) -> Result<(PathBuf, PathBuf)> {
    ensure!(valid_page_name(page), "That is not a page");
    let gone = || anyhow::anyhow!("That page is no longer in the pages folder");
    let root = fs::canonicalize(directory).map_err(|_| gone())?;
    let path = fs::canonicalize(root.join(format!("{page}.html"))).map_err(|_| gone())?;
    ensure!(
        path.parent() == Some(root.as_path())
            && fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()),
        "That page is no longer in the pages folder"
    );
    Ok((root, path))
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

/// The JSON a page saved, or `null` before its first save. The agent may
/// write the file too, so it is read as it is: a regular file, never a link.
pub(crate) fn load_page_state(directory: &Path, blob: &str) -> Result<Value> {
    load_state_of(directory, page_name(blob).context("That is not a page")?)
}

/// [`load_page_state`] for a page by its name.
pub(crate) fn load_state_of(directory: &Path, page: &str) -> Result<Value> {
    let (root, _) = page_file(directory, page)?;
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(root.join(format!("{page}.state.json")))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(_) => bail!("The page's saved state cannot be read"),
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.uid() == vendetta_protocol_rt::process::uid(),
        "The page's saved state cannot be read"
    );
    let mut raw = Vec::new();
    file.take(MAX_PAGE_STATE as u64 + 1)
        .read_to_end(&mut raw)
        .context("The page's saved state cannot be read")?;
    ensure!(
        raw.len() <= MAX_PAGE_STATE,
        "The page's saved state is over 256 KiB"
    );
    serde_json::from_slice(&raw).context("The page's saved state is not valid JSON")
}

pub(super) static PAGE_SAVES: AtomicU64 = AtomicU64::new(0);

/// Replaces a page's saved JSON with `data`, at most 256 KiB, written
/// atomically as a private file beside the page.
pub(crate) fn save_page_state(directory: &Path, blob: &str, data: &Value) -> Result<()> {
    let page = page_name(blob).context("That is not a page")?;
    let raw = serde_json::to_vec(data)?;
    ensure!(raw.len() <= MAX_PAGE_STATE, "A page saves at most 256 KiB");
    let (root, _) = page_file(directory, page)?;
    let temporary = root.join(format!(
        ".{page}.state-{}-{}.tmp",
        std::process::id(),
        PAGE_SAVES.fetch_add(1, Ordering::Relaxed)
    ));
    vendetta_protocol_rt::write_atomic(
        &temporary,
        &root.join(format!("{page}.state.json")),
        &raw,
        vendetta_protocol_rt::Atomic::PRIVATE,
    )
    .context("The page's state could not be saved")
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
