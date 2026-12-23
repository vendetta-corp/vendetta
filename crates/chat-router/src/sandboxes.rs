//! Agents in project sandboxes (docs/sandboxes.md): the worker's refusals, which
//! say nothing reached the sandbox, the pages a sandbox agent links, copied to
//! this host's pages folder, and `/photo PATH`, read inside the sandbox.
//! Nothing here opens a path a sandbox agent names on this host.

use super::{Agent, Router};
use crate::app_wire::Refusal;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde_json::json;
use std::{fmt, io::Write, ops::Range, os::unix::fs::OpenOptionsExt, path::Path};
use vendetta_media::Image;

/// The largest page a sandbox hands over, as the app's own pages.
const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
/// The most pages one reply carries.
const MAX_PAGES: usize = 3;

/// The worker refused a request about a sandbox before it reached it: never
/// uncertain, and its sentence is for the owner.
#[derive(Debug)]
pub(super) struct SandboxRefused {
    sentence: String,
    /// The worker's code; none for a refusal the router itself makes.
    reason: Option<Refusal>,
    /// The conversation it names can't continue: its record or transcript is gone.
    pub(super) gone: bool,
}

impl SandboxRefused {
    /// A refusal the router itself makes, nothing having been sent.
    pub(crate) fn new(sentence: &str) -> Self {
        Self {
            sentence: sentence.to_owned(),
            reason: None,
            gone: false,
        }
    }

    /// [`Self::new`], for a conversation that can't continue.
    pub(crate) fn gone(sentence: &str) -> Self {
        Self {
            gone: true,
            ..Self::new(sentence)
        }
    }

    /// The refusal a worker error is, from its text.
    pub(super) fn from_error(error: &anyhow::Error) -> Option<Self> {
        let text = error.to_string();
        let (reason, sentence) = Refusal::parse(&text)?;
        Some(Self {
            reason: Some(reason),
            sentence: sentence
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .take(300)
                .collect(),
            gone: false,
        })
    }
}

impl fmt::Display for SandboxRefused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.sentence)
    }
}

impl std::error::Error for SandboxRefused {}

/// The sandbox refusal anywhere in an error's chain.
pub(super) fn refused(error: &anyhow::Error) -> Option<&SandboxRefused> {
    error.chain().find_map(|source| source.downcast_ref())
}

/// Whether a read by handle says that its agent, or the sandbox, worker or
/// share it was on, is there no more. One that only cannot be asked now is not.
pub(super) fn not_there(error: &anyhow::Error) -> bool {
    match refused(error) {
        Some(refused) => matches!(
            refused.reason,
            Some(
                Refusal::Unavailable
                    | Refusal::WorkerUnreachable
                    | Refusal::ShareNone
                    | Refusal::ShareRevoked
            )
        ),
        None => super::delivery_diagnostics::unknown_agent(error),
    }
}

/// The conversation a final reference names, as this host keys it: a
/// sandbox's reference carries the sandbox's own key and the sandbox's name.
/// Another person's reference carries their own key, wrapped here with their
/// name, and another worker's its own, wrapped with its id.
pub(super) fn final_conversation(reference: &vendetta_protocol::FinalReference) -> Option<String> {
    let own = match &reference.sandbox {
        Some(name) => vendetta_protocol::sandbox_key(name, &reference.conversation)?,
        None => reference.conversation.clone(),
    };
    let shared = match &reference.peer {
        Some(person) => vendetta_protocol::peer_key(person, &own)?,
        None => own,
    };
    match &reference.worker {
        Some(worker) => vendetta_protocol::worker_key(worker, &shared),
        None => Some(shared),
    }
}

/// A delivered final's reference as a topic under `key` names its
/// conversation: its worker follows the key's, as the relay moved; none when
/// `key` names another conversation.
pub(super) fn final_for_key(
    reference: &vendetta_protocol::FinalReference,
    key: &str,
) -> Option<vendetta_protocol::FinalReference> {
    let mut moved = reference.clone();
    moved.worker = vendetta_protocol::worker_identity(key).map(|(id, _)| id.to_owned());
    (final_conversation(&moved).as_deref() == Some(key)).then_some(moved)
}

/// Whether a final reference belongs to this agent: the same conversation,
/// session, and provider, and read through the same sandbox, or none.
pub(super) fn final_belongs(reference: &vendetta_protocol::FinalReference, agent: &Agent) -> bool {
    reference.provider == agent.provider
        && reference.session_id == agent.session_id
        && reference.sandbox.as_deref() == agent.sandbox.as_ref().map(|m| m.name.as_str())
        && final_conversation(reference).as_deref() == Some(agent.conversation_key.as_str())
}

/// A page link in a sandbox agent's reply: where its target is written, and
/// the page it names, its file name without `.html`.
#[derive(Debug, PartialEq, Eq)]
struct PageLink {
    target: Range<usize>,
    /// The whole link and its label's source, for a link whose page
    /// cannot be copied: it shows as its label.
    link: Option<(Range<usize>, Range<usize>)>,
    page: String,
}

/// The page a link target names: a `.html` file (`file://` or a path), or a
/// web client link `…/?page=NAME`.
fn linked_page(target: &str) -> Option<String> {
    let lower = target.to_ascii_lowercase();
    let name = if lower.starts_with("http://") || lower.starts_with("https://") {
        let (_, query) = target.split_once("/?page=")?;
        vendetta_protocol::percent_decode(query.split(['&', '#']).next()?)?
    } else {
        let path = target.strip_prefix("file://").unwrap_or(target);
        let path = vendetta_protocol::percent_decode(path)?;
        let file = Path::new(&path).file_name()?.to_str()?;
        file.strip_suffix(".html")?.to_owned()
    };
    (!name.is_empty()
        && name.len() <= 150
        && !name.starts_with('.')
        && !name.chars().any(|ch| ch == '/' || ch.is_control()))
    .then_some(name)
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
                let Some(page) = linked_page(&dest_url) else {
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
                    page,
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
                    if let Some(page) = linked_page(token) {
                        found.push(PageLink {
                            target: range.start + at..range.start + at + token.len(),
                            link: None,
                            page,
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

/// The file name a sandbox's page takes in this host's pages folder.
pub(super) fn host_page(sandbox: &str, page: &str) -> String {
    format!("{sandbox}--{page}")
}

/// The file name a page of another person's shared sandbox agent takes here:
/// each person's copy is their own, its state too.
pub(super) fn shared_page(person: &str, sandbox: &str, page: &str) -> String {
    format!("{person}--{sandbox}--{page}")
}

/// Writes a page into the pages folder, privately and whole.
fn write_page(directory: &Path, name: &str, bytes: &[u8]) -> Result<std::path::PathBuf> {
    std::fs::create_dir_all(directory)?;
    let path = directory.join(format!("{name}.html"));
    let temporary = directory.join(format!(".{name}.{}.tmp", std::process::id()));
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

impl Router {
    /// A sandbox agent's reply with each page it links copied from the
    /// sandbox into this host's pages folder as `NAME--page`, and the
    /// link pointed there. A page that cannot be copied keeps only its
    /// label, so no link of a sandbox's reply ever names a file here.
    pub(super) fn sandbox_pages(&mut self, agent: &Agent, text: &str) -> String {
        let Some(sandbox) = &agent.sandbox else {
            return text.to_owned();
        };
        let directory = self.pages.clone();
        let mut copied: Vec<(String, Option<std::path::PathBuf>)> = Vec::new();
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        for link in page_links(text) {
            let known = copied.iter().find(|(page, _)| *page == link.page).cloned();
            let path = match known {
                Some((_, path)) => path,
                None => {
                    let path = (copied.len() < MAX_PAGES)
                        .then(|| self.copy_page(agent, &sandbox.name, &link.page, &directory))
                        .and_then(|copied| {
                            copied
                                .map_err(|error| {
                                    eprintln!(
                                        "Sandbox page was not copied ({})",
                                        crate::diagnostic(&error)
                                    )
                                })
                                .ok()
                        });
                    copied.push((link.page.clone(), path.clone()));
                    path
                }
            };
            match (path, link.link) {
                (Some(path), _) => edits.push((
                    link.target,
                    format!("file://{}", path.display()).replace(' ', "%20"),
                )),
                (None, Some((whole, label))) => edits.push((whole, text[label].to_owned())),
                (None, None) => edits.push((link.target, format!("page {}", link.page))),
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

    fn copy_page(
        &mut self,
        agent: &Agent,
        sandbox: &str,
        page: &str,
        directory: &Path,
    ) -> Result<std::path::PathBuf> {
        let reply = self.call("read_agent_page", json!({"id": agent.id, "page": page}))?;
        ensure!(
            reply["id"] == agent.id.as_str() && reply["page"] == page,
            "Invalid page response"
        );
        let data = reply["data"].as_str().context("Missing page data")?;
        ensure!(
            data.len() <= MAX_PAGE_BYTES.div_ceil(3) * 4,
            "Page exceeds bounds"
        );
        let bytes = STANDARD.decode(data)?;
        ensure!(bytes.len() <= MAX_PAGE_BYTES, "Page exceeds bounds");
        let name = match &agent.shared {
            Some(shared) => shared_page(&shared.person, sandbox, page),
            None => host_page(sandbox, page),
        };
        write_page(directory, &name, &bytes)
    }

    /// `/photo PATH` for an agent whose files this router cannot open: the
    /// image at PATH inside its sandbox or on its worker, read and validated
    /// there and checked again here.
    pub(super) fn agent_photo(&mut self, agent: &Agent, path: &Path) -> Result<Image> {
        let path = path.to_str().context("Invalid photo path")?;
        let reply = self.call(
            "read_agent_file_image",
            json!({"id": agent.id, "path": path}),
        )?;
        ensure!(reply["id"] == agent.id.as_str(), "Invalid photo response");
        let data = reply["image"]["data"].as_str().context("Missing photo")?;
        ensure!(
            data.len() <= vendetta_media::MAX_IMAGE_BYTES.div_ceil(3) * 4,
            "Photo exceeds bounds"
        );
        let image = Image::from_bytes(STANDARD.decode(data)?)?;
        ensure!(
            reply["image"]["mime_type"] == image.mime(),
            "Photo type does not match its bytes"
        );
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_workers_final_reply_belongs_to_its_wrapped_conversation() {
        let reference = vendetta_protocol::FinalReference {
            provider: "claude".into(),
            session_id: "s".into(),
            conversation: "vendetta:conversation:v1/6:claude/1:s".into(),
            path: "/tmp/t.jsonl".into(),
            record_id: "r".into(),
            digest: "0".repeat(64),
            offset: 0,
            sandbox: None,
            peer: None,
            worker: Some("00112233aabbccdd".into()),
        };
        assert_eq!(
            final_conversation(&reference),
            vendetta_protocol::worker_key("00112233aabbccdd", &reference.conversation)
        );
        let on_sandbox = vendetta_protocol::FinalReference {
            sandbox: Some("groceries".into()),
            ..reference.clone()
        };
        let inner = vendetta_protocol::sandbox_key("groceries", &reference.conversation).unwrap();
        assert_eq!(
            final_conversation(&on_sandbox),
            vendetta_protocol::worker_key("00112233aabbccdd", &inner)
        );
    }

    #[test]
    fn a_reference_without_its_mark_is_not_the_sandbox_agents() {
        let own = "vendetta:conversation:v1/6:claude/1:s";
        let mut agent = crate::router::harness::agent("idle");
        agent["provider"] = "claude".into();
        agent["session_id"] = "s".into();
        agent["conversation_key"] = vendetta_protocol::sandbox_key("groceries", own)
            .unwrap()
            .into();
        agent["sandbox"] = serde_json::json!({"name": "groceries", "state": "running"});
        let agent: Agent = serde_json::from_value(agent).unwrap();
        let mut reference: vendetta_protocol::FinalReference =
            serde_json::from_value(serde_json::json!({
                "provider": "claude", "session_id": "s", "conversation": own, "path": "/x",
                "record_id": "r", "digest": "0".repeat(64), "offset": 0}))
            .unwrap();
        assert!(!final_belongs(&reference, &agent));
        reference.sandbox = Some("groceries".into());
        assert!(final_belongs(&reference, &agent));
    }

    #[test]
    fn refusals_are_told_apart_from_other_errors_by_their_code() {
        let error =
            anyhow::anyhow!("sandbox_unreachable: The sandbox groceries cannot be reached.");
        let refusal = SandboxRefused::from_error(&error).unwrap();
        assert_eq!(
            refusal.to_string(),
            "The sandbox groceries cannot be reached."
        );
        let wrapped = anyhow::Error::new(refusal).context("While sending");
        assert!(refused(&wrapped).is_some());
        assert!(SandboxRefused::from_error(&anyhow::anyhow!("No live agent")).is_none());
    }

    #[test]
    fn page_links_are_found_in_link_targets_and_bare_web_links_never_in_code() {
        let text = "See [the plan](file:///home/a/.local/state/vendetta/pages/plan.html), \
                    [web](https://host:8743/?page=my%20board) and https://x.ts.net/?page=list.\n\n\
                    `file:///p/skip.html` [site](https://example.com/page)\n\n\
                    ```\n[code](file:///p/code.html)\n```\n";
        let found = page_links(text);
        let pages: Vec<&str> = found.iter().map(|link| link.page.as_str()).collect();
        assert_eq!(pages, ["plan", "my board", "list"]);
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
    fn pages_are_written_privately_under_a_sandbox_prefixed_name() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_page(
            directory.path(),
            &host_page("groceries", "plan"),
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
