//! The pages a reply links (docs/app-protocol.md, "Pages") whose files are not in
//! this pages folder: a sandbox agent's, and in the app those of an agent on
//! another machine. Each is read where the agent runs and copied here under a
//! name of its own, and the link pointed at the copy.

use super::{Agent, Router, progress::escape_markdown};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde_json::json;
use std::{
    io::Write,
    ops::Range,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use vendetta_protocol::{
    PageNames, PageOwner, fleet_page, page_of, sandbox_page, shared_page, splits_once, web_base,
};
use vendetta_protocol_rt::deadline;

/// The largest page copied, as the app's own pages.
const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
/// The most pages one reply carries.
const MAX_PAGES: usize = 3;
/// How long one reply's pages take in all: the router's thread, and every chat
/// with it, waits for them.
const PAGES_TIME: Duration = Duration::from_secs(20);

/// A page link in a reply: where its target is written, and the page it names,
/// its file name without `.html`.
#[derive(Debug, PartialEq, Eq)]
struct PageLink {
    target: Range<usize>,
    /// The whole link and its label's source, for a link whose page
    /// cannot be copied: it shows as its label.
    link: Option<(Range<usize>, Range<usize>)>,
    /// Written as plain text, neither a Markdown link nor in `<…>`.
    bare: bool,
    named: Named,
}

/// What a link target names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Named {
    page: String,
    /// The own web client of the server a web link names; none for a file.
    web: Option<String>,
    /// A file in a folder that is where a worker's pages folder is, under its
    /// state root (`vendetta_protocol_rt::state_directory`).
    kept: bool,
}

/// The page a link target names: a `.html` file (`file://` or a path), or a
/// web link's ([`vendetta_protocol::web::linked_page`]).
fn linked_page(target: &str) -> Option<Named> {
    let lower = target.to_ascii_lowercase();
    let (mut web, mut kept) = (None, false);
    let page = if lower.starts_with("http://") || lower.starts_with("https://") {
        let link = match target.split_once("/?page=") {
            Some(_) => target.split(['&', '#']).next()?,
            None => target,
        };
        let (server, page) = vendetta_protocol::web::linked_page(link)?;
        web = Some(server);
        page
    } else {
        let path = target.strip_prefix("file://").unwrap_or(target);
        let path = vendetta_protocol::percent_decode(path)?;
        let path = Path::new(&path);
        kept = path
            .parent()
            .is_some_and(|folder| folder.ends_with("vendetta/pages"));
        let file = path.file_name()?.to_str()?;
        file.strip_suffix(".html")?.to_owned()
    };
    valid_name(&page).then_some(Named { page, web, kept })
}

/// A page's file name without `.html`, as the app takes one.
fn valid_name(page: &str) -> bool {
    !page.is_empty()
        && page.len() <= 200
        && !page.starts_with('.')
        && !page.chars().any(|ch| ch == '/' || ch.is_control())
}

/// Each page link in Markdown, outside code: link targets, and bare web
/// links in text, which pages also attach.
fn page_links(text: &str) -> Vec<PageLink> {
    let mut found = Vec::new();
    let mut code = 0usize;
    let mut links = 0usize;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code += 1,
            Event::End(TagEnd::CodeBlock) => code = code.saturating_sub(1),
            Event::Start(Tag::Link { dest_url, .. }) => {
                links += 1;
                if code > 0 {
                    continue;
                }
                let Some(named) = linked_page(&dest_url) else {
                    continue;
                };
                let source = &text[range.clone()];
                let Some(at) = source.rfind(dest_url.as_ref()) else {
                    continue;
                };
                let label = source[..at].rfind("](").and_then(|close| {
                    source
                        .starts_with('[')
                        .then(|| range.start + 1..range.start + close)
                });
                found.push(PageLink {
                    target: range.start + at..range.start + at + dest_url.len(),
                    link: label.map(|label| (range.clone(), label)),
                    bare: false,
                    named,
                });
            }
            Event::End(TagEnd::Link) => links = links.saturating_sub(1),
            Event::Text(_) if code == 0 && links == 0 => {
                let source = &text[range.clone()];
                let lower = source.to_ascii_lowercase();
                let mut from = 0;
                while let Some(at) = ["http://", "https://"]
                    .iter()
                    .filter_map(|scheme| lower[from..].find(scheme))
                    .min()
                    .map(|at| from + at)
                {
                    let tail = &source[at..];
                    let end = tail
                        .find(|c: char| c.is_whitespace() || "<>()[]\"'`".contains(c))
                        .unwrap_or(tail.len());
                    let token = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
                    if let Some(named) = linked_page(token) {
                        found.push(PageLink {
                            target: range.start + at..range.start + at + token.len(),
                            link: None,
                            bare: true,
                            named,
                        });
                    }
                    from = at + end.max(1);
                }
            }
            _ => {}
        }
    }
    found
}

/// Whether `page` is that of an app the chat `key` uses: it ends in the chat's
/// hash, by the key its worker has for it.
fn app_page(key: &str, page: &str) -> bool {
    use sha2::Digest;
    let chat = vendetta_protocol::on_its_worker(key);
    let hash: String = sha2::Sha256::digest(chat.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    page.rsplit_once('-')
        .is_some_and(|(_, digits)| digits.len() >= 6 && hash.starts_with(digits))
}

/// Writes a page into the pages folder, privately and whole.
fn write_page(directory: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    std::fs::create_dir_all(directory)?;
    let path = directory.join(format!("{name}.html"));
    static WRITTEN: AtomicU64 = AtomicU64::new(0);
    let temporary = directory.join(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        WRITTEN.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, &path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.map(|()| path)
}

/// Whose pages the links in an agent's reply name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Home {
    /// The agent's worker is another machine: nothing it names is here.
    pub away: bool,
    /// Its worker's name in the fleet.
    pub worker: Option<String>,
    /// Its worker's own web client, whose links name that worker's pages.
    pub client: Option<String>,
    /// The coordinator's, whose links name each worker's with that worker
    /// ([`fleet_page`]).
    pub fleet: Option<String>,
    /// The sandbox it runs in.
    pub sandbox: Option<String>,
    /// Who shares it.
    pub person: Option<String>,
    /// Its conversation's key.
    pub key: String,
}

/// A page a link may name, by its name in the pages folder of the agent's
/// worker.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    /// The worker's own.
    Own(String),
    /// Its sandbox's, `inside` there: what the worker has is a copy.
    Sandboxed { name: String, inside: String },
}

impl Home {
    /// The pages a link may name, likeliest first; none for a link to
    /// something else, or to this machine's own file.
    fn pages(&self, named: &Named) -> Vec<Page> {
        let of_worker = self
            .worker
            .as_ref()
            .and_then(|worker| page_of(worker, &named.page));
        let in_client = |client: &Option<String>| named.web.is_some() && named.web == *client;
        // Another worker's: the agent's own may have a copy, and is not asked for it.
        if in_client(&self.fleet)
            && !in_client(&self.client)
            && of_worker.is_none()
            && (self.sandbox.is_none() || named.page.contains('~'))
        {
            return Vec::new();
        }
        // A link of a web client's comes from the worker: an app's page is
        // there, whoever uses it. Another person's worker is none of the fleet's.
        let workers = self.person.is_none()
            && match &named.web {
                Some(_) => in_client(&self.client) || in_client(&self.fleet),
                None => self.sandbox.is_none() && self.away && named.kept,
            };
        let own = of_worker.unwrap_or(&named.page);
        // A sandbox's agent names no other page of its host's.
        let own = (workers && (self.sandbox.is_none() || app_page(&self.key, own)))
            .then(|| Page::Own(own.to_owned()));
        let sandboxed = self.sandbox.as_ref().map(|sandbox| Page::Sandboxed {
            name: match &self.person {
                Some(person) => shared_page(person, sandbox, &named.page),
                None => sandbox_page(sandbox, &named.page),
            },
            inside: named.page.clone(),
        });
        own.into_iter().chain(sandboxed).collect()
    }

    /// The name `page` has in this machine's pages folder; none while its
    /// worker has no name yet.
    fn kept_as(&self, page: &Page) -> Option<String> {
        let (Page::Own(there) | Page::Sandboxed { name: there, .. }) = page;
        match self.away && self.person.is_none() {
            true => Some(fleet_page(self.worker.as_ref()?, there)),
            false => Some(there.clone()),
        }
    }

    /// Whose the pages of the agent's sandbox are; none outside one.
    fn owner(&self) -> Option<PageOwner> {
        Some(PageOwner {
            person: self.person.clone(),
            sandbox: self.sandbox.clone()?,
        })
    }

    /// Whether the agent's replies may show the page kept here as `name`: any, but for one in a
    /// sandbox, which has its sandbox's and, unless someone shares it, those of its chat's apps.
    /// `names` are those the pages of its worker start with. None while they are not known and
    /// the page may be another's.
    pub fn shows(&self, name: &str, names: Option<&PageNames>) -> Option<bool> {
        let Some(own) = self.owner() else {
            return Some(self.person.is_none());
        };
        let there = match (self.away && self.person.is_none(), &self.worker) {
            (true, Some(worker)) => page_of(worker, name),
            (true, None) => None,
            (false, _) => Some(name),
        };
        let Some(there) = there else {
            return Some(false);
        };
        if self.person.is_none() && app_page(&self.key, there) {
            return Some(true);
        }
        if !there.starts_with(&own.prefix()) {
            return Some(false);
        }
        let Some(names) = names else {
            return splits_once(there).then_some(true);
        };
        let mut names = names.clone();
        names.add(own.clone());
        Some(names.owner(there) == Some(own))
    }

    /// Whether the agent may have the page a worker answered with (`read_page`), by whose it
    /// says it is. One of a sandbox that is gone is nobody's.
    pub fn takes(&self, reply: &serde_json::Value) -> bool {
        let Some(sandbox) = reply["sandbox"].as_str() else {
            return true;
        };
        self.owner().is_none_or(|own| {
            own.sandbox == sandbox && own.person.as_deref() == reply["person"].as_str()
        })
    }

    /// The name the app opens `page` by, reading it where it is; none for
    /// another person's, which only their agent's handle reaches.
    fn opened_as(&self, page: &Page) -> Option<String> {
        self.person.is_none().then(|| self.kept_as(page)).flatten()
    }

    /// `text` with `links` pointed at the address `find` gives for the pages
    /// each may name, asked once for each. Without one a link keeps only its
    /// label, so none ever names another's file here.
    fn point(
        &self,
        text: &str,
        links: Vec<PageLink>,
        mut find: impl FnMut(&[Page]) -> Option<String>,
    ) -> String {
        let mut found: Vec<(Vec<Page>, Option<String>)> = Vec::new();
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        for link in links {
            let pages = self.pages(&link.named);
            if pages.is_empty() {
                continue;
            }
            let known = found.iter().find(|(known, _)| *known == pages);
            let address = match known {
                Some((_, address)) => address.clone(),
                None => {
                    let address = (found.len() < MAX_PAGES).then(|| find(&pages)).flatten();
                    found.push((pages, address.clone()));
                    address
                }
            };
            match (address, link.link) {
                (Some(address), _) => {
                    // A file's address alone is no link: only a web client's is.
                    let address = match link.bare {
                        true => format!("[{}]({address})", escape_markdown(&link.named.page)),
                        false => address,
                    };
                    edits.push((link.target, address));
                }
                // It still opens in the web client it names.
                (None, _) if self.sandbox.is_none() && link.named.web.is_some() => {}
                (None, Some((whole, label))) => edits.push((whole, text[label].to_owned())),
                (None, None) => edits.push((link.target, format!("page {}", link.named.page))),
            }
        }
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (range, replacement) in edits {
            if range.start < at {
                continue;
            }
            out.push_str(&text[at..range.start]);
            out.push_str(&replacement);
            at = range.end;
        }
        out.push_str(&text[at..]);
        out
    }

    /// `text`, as its agent wrote it, with the pages it links pointed at what
    /// is in the pages folder `kept` by now, as [`Router::reply_pages`] left
    /// them there, else at the page's own web `link`. A web link is read only
    /// when it is to a server of `ours`: any other's stays as it is.
    pub fn point_at_kept(
        &self,
        text: &str,
        kept: &Path,
        ours: impl Fn(&str) -> bool,
        link: impl Fn(&str) -> Option<String>,
    ) -> String {
        let mut links = page_links(text);
        links.retain(|link| link.named.web.as_deref().is_none_or(&ours));
        self.point(text, links, |pages| {
            let mut files = pages.iter().filter_map(|page| self.kept_as(page));
            match files.find_map(|name| {
                let path = kept.join(format!("{name}.html"));
                path.is_file().then_some(path)
            }) {
                Some(path) => Some(file_link(&path)),
                None => link(&self.opened_as(pages.first()?)?),
            }
        })
    }
}

fn file_link(path: &Path) -> String {
    format!("file://{}", path.display()).replace(' ', "%20")
}

/// What became of a page a reply links.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Found {
    /// Its file here.
    Here(PathBuf),
    /// Where it is did not answer in time: opening it, by this name, asks again.
    Later(String),
    Nowhere,
}

impl Router {
    /// A reply's text with the pages it links pointed at files in this pages
    /// folder. A sandbox agent's are copied from its sandbox, and in the app
    /// those of an agent on another machine from there; one not handed over in
    /// time is linked by its name, to be asked for again when it is opened, and a
    /// link to a file that cannot be copied keeps only its label, so none ever
    /// names another's file here. In the app, this worker's own pages are linked
    /// by their files, however the coordinator's app names them.
    pub(super) fn reply_pages(&mut self, agent: &Agent, text: &str) -> String {
        if agent.sandbox.is_none() && !self.transport.capabilities().shows_pages {
            return text.to_owned();
        }
        let links = page_links(text);
        if links.is_empty() {
            return text.to_owned();
        }
        deadline::by(Instant::now() + PAGES_TIME, || {
            self.link_pages(agent, text, links)
        })
    }

    /// Whose pages a reply of `agent` may show ([`Home::shows`]).
    pub(super) fn page_home(&mut self, agent: &Agent) -> Home {
        match agent.sandbox.is_some() || agent.shared.is_some() {
            true => self.home(agent, false),
            false => Home::default(),
        }
    }

    fn link_pages(&mut self, agent: &Agent, text: &str, links: Vec<PageLink>) -> String {
        let home = self.home(agent, links.iter().any(|link| link.named.web.is_some()));
        let mut silent = false;
        home.point(text, links, |pages| {
            match self.page_here(agent, &home, pages, &mut silent) {
                Found::Here(path) => Some(file_link(&path)),
                Found::Later(name) => self.transport.page_link(&name),
                Found::Nowhere => None,
            }
        })
    }

    /// Where `agent` runs, as its links name it; the web clients only when
    /// `web`, some link being one's.
    fn home(&mut self, agent: &Agent, web: bool) -> Home {
        let away = self.files_unreachable(agent);
        let mut home = Home {
            away,
            worker: agent.worker.as_ref().map(|worker| worker.name.clone()),
            client: None,
            fleet: None,
            sandbox: agent.sandbox.as_ref().map(|sandbox| sandbox.name.clone()),
            person: agent.shared.as_ref().map(|shared| shared.person.clone()),
            key: agent.conversation_key.clone(),
        };
        if !away && !web {
            return home;
        }
        let mut ask = |method| self.call(method, json!({})).unwrap_or_default();
        let fleet = ask("coordinator_status");
        let id = match &agent.worker {
            Some(worker) => Some(worker.id.as_str()),
            None => fleet["worker_id"].as_str(),
        };
        if home.worker.is_none() {
            home.worker = fleet["worker_name"].as_str().map(str::to_owned);
        }
        if web {
            let own = if away {
                ask("list_workers")["workers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|worker| id.is_some() && worker["id"].as_str() == id)
                    .map(|worker| worker["app_url"].clone())
            } else {
                Some(ask("app_address")["url"].clone())
            };
            home.client = own.and_then(|url| web_base(url.as_str()?));
            home.fleet = fleet["app_url"].as_str().and_then(web_base);
        }
        home
    }

    /// The first of `pages` there is: this worker's own file, else a copy made
    /// now. Once one of the reply's was not answered for, where it is is asked
    /// for no other: `silent`.
    fn page_here(
        &mut self,
        agent: &Agent,
        home: &Home,
        pages: &[Page],
        silent: &mut bool,
    ) -> Found {
        let mut missing = None;
        let mut later = None;
        for page in pages {
            let copied = match page {
                Page::Own(name) if !home.away => {
                    let path = self.pages.join(format!("{name}.html"));
                    if path.is_file() {
                        Ok(path)
                    } else {
                        Err(anyhow::anyhow!("No such page"))
                    }
                }
                _ if *silent => Err(vendetta_protocol_rt::Uncertain(
                    "Another page of the reply was not answered for".into(),
                )
                .into()),
                _ => self.copy_page(agent, home, page),
            };
            match copied {
                Ok(path) => return Found::Here(path),
                Err(error) => {
                    if super::delivery_diagnostics::unanswered(&error) {
                        *silent = true;
                        later = later.or_else(|| home.opened_as(page));
                    }
                    missing = Some(error);
                }
            }
        }
        if let Some(error) = missing {
            eprintln!("A page was not copied ({})", crate::diagnostic(&error));
        }
        later.map_or(Found::Nowhere, Found::Later)
    }

    /// Copies a page here: from another machine by its name there, from a
    /// sandbox of this one or of another person by its agent.
    fn copy_page(&mut self, agent: &Agent, home: &Home, page: &Page) -> Result<PathBuf> {
        let (Page::Own(there) | Page::Sandboxed { name: there, .. }) = page;
        let name = home
            .kept_as(page)
            .context("The agent's worker has no name yet")?;
        let (method, args) = match page {
            Page::Sandboxed { inside, .. } if !home.away || agent.shared.is_some() => {
                ("read_agent_page", json!({"id": agent.id, "page": inside}))
            }
            _ => {
                let worker = home
                    .worker
                    .as_deref()
                    .context("The agent's worker has no name yet")?;
                ("read_page", json!({"page": there, "at": worker}))
            }
        };
        let reply = self.call(method, args.clone())?;
        ensure!(
            reply["page"] == args["page"]
                && (args["id"].is_null() || reply["id"] == agent.id.as_str()),
            "Invalid page response"
        );
        ensure!(home.takes(&reply), "The page is another sandbox's");
        keep_page(&self.pages, &name, &reply)
    }
}

/// Writes the page a worker answered with into the pages folder `directory`
/// as `name`.
pub fn keep_page(directory: &Path, name: &str, reply: &serde_json::Value) -> Result<PathBuf> {
    ensure!(valid_name(name), "Page name exceeds bounds");
    let data = reply["data"].as_str().context("Missing page data")?;
    ensure!(
        data.len() <= MAX_PAGE_BYTES.div_ceil(3) * 4,
        "Page exceeds bounds"
    );
    let bytes = STANDARD.decode(data)?;
    ensure!(bytes.len() <= MAX_PAGE_BYTES, "Page exceeds bounds");
    write_page(directory, name, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_links_are_found_in_link_targets_and_bare_web_links_never_in_code() {
        let text = "See [the plan](file:///home/a/.local/state/vendetta/pages/plan.html), \
                    [web](https://host:8743/?page=my%20board) and https://x.ts.net/?page=list. \
                    In [the web app](https://web.ts.net/#/at/y.ts.net:8743/view/my%20plan).\n\n\
                    `file:///p/skip.html` [site](https://example.com/page)\n\n\
                    ```\n[code](file:///p/code.html)\n```\n";
        let found = page_links(text);
        let named: Vec<(&str, Option<&str>)> = found
            .iter()
            .map(|link| (link.named.page.as_str(), link.named.web.as_deref()))
            .collect();
        assert_eq!(
            named,
            [
                ("plan", None),
                ("my board", Some("https://host:8743/")),
                ("list", Some("https://x.ts.net/")),
                ("my plan", Some("https://y.ts.net:8743/"))
            ]
        );
        assert_eq!(
            &text[found[0].target.clone()],
            "file:///home/a/.local/state/vendetta/pages/plan.html"
        );
        assert_eq!(
            &text[found[2].target.clone()],
            "https://x.ts.net/?page=list"
        );
        assert_eq!(linked_page("/x/.hidden.html"), None);
        assert_eq!(linked_page("file:///x/notes.txt"), None);
    }

    #[test]
    fn an_apps_page_is_its_own_chats_on_every_machine() {
        use sha2::Digest;
        let chat = vendetta_protocol::sandbox_key(
            "groceries",
            &vendetta_protocol::conversation_key("boot", "claude", 5, "10", "s"),
        )
        .unwrap();
        let digest = sha2::Sha256::digest(chat.as_bytes());
        let hash = format!("{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2]);
        let elsewhere = vendetta_protocol::worker_key("57d7de7dc0f986f4", &chat).unwrap();
        for key in [&chat, &elsewhere] {
            assert!(app_page(key, &format!("gym-{hash}")), "{key}");
            assert!(app_page(key, &format!("gym-legs-{hash}")), "{key}");
            for other in ["gym-c0ffee", "gym", "gym-", &format!("gym-{}", &hash[..4])] {
                assert!(!app_page(key, other), "{key} {other}");
            }
        }
    }

    #[test]
    fn pages_are_written_privately_under_a_sandbox_prefixed_name() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_page(
            directory.path(),
            &sandbox_page("groceries", "plan"),
            b"<html></html>",
        )
        .unwrap();
        assert_eq!(path, directory.path().join("groceries--plan.html"));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
