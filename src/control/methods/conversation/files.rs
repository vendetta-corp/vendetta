//! Linked agent file, image, and page readers and reply-link verification cache.

use super::super::*;

pub(super) fn read_agent_file(
    control: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    use vendetta_protocol::rpc::people as wire;
    let inside = vendetta_base::settings::sandboxes::inside();
    if name == "read_agent_file_image" {
        // A host agent's file, for a reader away from this disk: messaging on
        // another worker or the coordinator's app (`/photo PATH`). The owner
        // and the plugins this worker supervises, or another worker over the
        // coordinator's link, which checked its own caller.
        if !inside && !control.is_coordinator_link() {
            control.require_owner(name)?;
        }
        let args: wire::ReadAgentFileImage = serde_json::from_value(arguments)?;
        control.folder_of(&args.id)?;
        let image = vendetta_people::people::sandboxes::inside::file_image(&args.path)?;
        Ok(serde_json::to_value(wire::AgentFileImage {
            id: args.id,
            image,
        })?)
    } else {
        ensure!(inside, "{name} is for a sandbox agent");
        let args: wire::ReadAgentPage = serde_json::from_value(arguments)?;
        control.folder_of(&args.id)?;
        let data = vendetta_people::people::sandboxes::inside::page(&args.page)?;
        Ok(serde_json::to_value(wire::AgentPage {
            id: args.id,
            page: args.page,
            data,
        })?)
    }
}

/// `read_page`: a page of the pages folder where this runs. A sandbox's was
/// asked of it before this (`sandboxes::route`).
pub(super) fn read_page(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    use vendetta_protocol::rpc::people as wire;
    if !vendetta_base::settings::sandboxes::inside() {
        control.require_owner(name)?;
    }
    let args: wire::ReadPage = serde_json::from_value(arguments)?;
    let data = vendetta_people::people::sandboxes::inside::page(&args.page)?;
    let (person, sandbox) = vendetta_people::people::page_names::whose(&args.page);
    Ok(serde_json::to_value(wire::PageFile {
        page: args.page,
        data,
        copy: false,
        person,
        sandbox,
    })?)
}

/// `page_state`: the JSON a page of this worker's folder saved.
pub(super) fn page_state(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    use vendetta_protocol_rt::page_state;
    if !vendetta_base::settings::sandboxes::inside() {
        control.require_owner(name)?;
    }
    let args: vendetta_protocol::rpc::people::ReadPageState = serde_json::from_value(arguments)?;
    let pages = vendetta_protocol_rt::state_directory().join("pages");
    page_state::page_file(&pages, &args.page)?;
    // Taken first: a write in between is one the next read finds changed.
    let etag = page_state::etag(&pages, &args.page);
    let unchanged = args.etag.as_ref() == Some(&etag);
    let state = if unchanged {
        Value::Null
    } else {
        page_state::load(&pages, &args.page)?
    };
    Ok(serde_json::to_value(
        vendetta_protocol::rpc::people::PageState {
            page: args.page,
            state,
            etag,
            unchanged,
            sandbox: None,
        },
    )?)
}

/// `save_page_state`: replaces it.
pub(super) fn save_page_state(
    control: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    if !vendetta_base::settings::sandboxes::inside() {
        control.require_owner(name)?;
    }
    let args: vendetta_protocol::rpc::people::SavePageState = serde_json::from_value(arguments)?;
    let pages = vendetta_protocol_rt::state_directory().join("pages");
    vendetta_protocol_rt::page_state::save(&pages, &args.page, &args.state)?;
    Ok(serde_json::to_value(
        vendetta_protocol::rpc::people::SavedPageState {
            page: args.page,
            sandbox: None,
        },
    )?)
}

pub(super) fn read_agent_file_piece(
    control: &mut Control,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::MetadataExt;
    use vendetta_media::video::{Linked, Refusal};
    use vendetta_protocol::rpc::people as wire;

    let inside = vendetta_base::settings::sandboxes::inside();
    ensure!(
        !inside,
        "sandbox_unsupported: A sandbox agent's files stay in the project sandbox"
    );
    if control.is_coordinator_link() {
        ensure!(
            control.is_linked_owner(),
            "owner_only: {name} is only for the owner's workers"
        );
    } else {
        control.require_owner(name)?;
    }
    let args: wire::ReadAgentFile = serde_json::from_value(arguments)?;
    ensure!(
        control.sandbox_handles().get(&args.id).is_none(),
        "sandbox_unsupported: A sandbox agent's files stay in the project sandbox"
    );
    let cwd = control.folder_of(&args.id)?;
    ensure!(!args.anchor.is_empty(), "Name the reply by its anchor");
    let path = std::path::Path::new(&args.path);
    ensure!(path.is_absolute(), "Name the file by its absolute path");
    ensure!(
        !path.components().any(|component| matches!(
            component,
            std::path::Component::CurDir | std::path::Component::ParentDir
        )),
        "Name the file cleanly without . or .."
    );
    let normalized = vendetta_media::video::normalize_path(path);
    let kind = resolve_reply_link_kind(
        control,
        &args.id,
        &cwd,
        &args.anchor,
        args.message_id.as_deref(),
        args.cursor.as_deref(),
        &normalized,
    )?;

    let refuse = |size: u64, refusal: Refusal| -> Result<Value> {
        Ok(serde_json::to_value(wire::AgentFile {
            id: args.id.clone(),
            size,
            offset: args.offset,
            data: String::new(),
            stamp: None,
            refusal: Some(refusal.code().into()),
        })?)
    };

    let (mut file, before) = match vendetta_media::video::open_raw(&normalized) {
        Ok(opened) => opened,
        Err(refusal) => return refuse(0, refusal),
    };
    let size = before.len();
    let (kind_limit, kind_over) = match kind {
        Linked::File => (vendetta_media::file::MAX_FILE_BYTES, Refusal::FileTooLarge),
        Linked::Video | Linked::Audio => {
            (vendetta_media::video::MAX_VIDEO_BYTES, Refusal::TooLarge)
        }
        Linked::Subtitles => (
            vendetta_media::subtitles::MAX_BYTES as u64,
            Refusal::FileTooLarge,
        ),
    };
    if size > kind_limit {
        return refuse(size, kind_over);
    }
    if args.max_bytes.is_some_and(|limit| size > limit) {
        return refuse(size, Refusal::TooLargeHere);
    }
    let stamp = |meta: &std::fs::Metadata| {
        format!(
            "{}:{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec()
        )
    };
    let initial = stamp(&before);
    if args
        .stamp
        .as_deref()
        .is_some_and(|expected| expected != initial)
    {
        return refuse(size, Refusal::Unreadable);
    }
    if let Err(refusal) = probe_linked_file(kind, &normalized, &mut file, size) {
        return refuse(size, refusal);
    }
    ensure!(args.offset <= size, "Offset past end of file");
    if file.seek(SeekFrom::Start(args.offset)).is_err() {
        return refuse(size, Refusal::Unreadable);
    }
    let want = ((size - args.offset) as usize).min(wire::MAX_STAGED_PIECE);
    let mut piece = vec![0u8; want];
    if file.read_exact(&mut piece).is_err() {
        return refuse(size, Refusal::Unreadable);
    }
    let Ok(after) = file.metadata() else {
        return refuse(size, Refusal::Unreadable);
    };
    if stamp(&after) != initial {
        return refuse(size, Refusal::Unreadable);
    }
    Ok(serde_json::to_value(wire::AgentFile {
        id: args.id,
        size,
        offset: args.offset,
        data: STANDARD.encode(&piece),
        stamp: Some(initial),
        refusal: None,
    })?)
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct ReplyLinksKey {
    provider: String,
    session_id: String,
    conversation: String,
    cwd: String,
    anchor: String,
}

struct CachedReplyLinks {
    cached_at: std::time::Instant,
    links: Vec<(std::path::PathBuf, vendetta_media::video::Linked)>,
}

const REPLY_LINKS_TTL: std::time::Duration = std::time::Duration::from_secs(300);
const MAX_CACHED_REPLY_LINKS: usize = 32;

vendetta_instance::instance_local! {
    static REPLY_LINKS_CACHE: std::sync::Mutex<HashMap<ReplyLinksKey, CachedReplyLinks>> =
        std::sync::Mutex::new(HashMap::new());
}

#[cfg(test)]
pub(in crate::control::methods) static REPLY_LINK_LOOKUPS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

fn resolve_reply_link_kind(
    control: &mut Control,
    id: &str,
    cwd: &str,
    anchor: &str,
    message_id: Option<&str>,
    cursor: Option<&str>,
    requested: &std::path::Path,
) -> Result<vendetta_media::video::Linked> {
    let (provider, session_id, conversation, hint) = control.message_target(id)?;
    let key = ReplyLinksKey {
        provider: provider.clone(),
        session_id: session_id.clone(),
        conversation: conversation.clone(),
        cwd: cwd.to_owned(),
        anchor: anchor.to_owned(),
    };
    let now = std::time::Instant::now();
    {
        let mut cache = REPLY_LINKS_CACHE.lock().unwrap();
        cache.retain(|_, entry| now.duration_since(entry.cached_at) < REPLY_LINKS_TTL);
        if let Some(entry) = cache.get(&key) {
            return entry
                .links
                .iter()
                .find(|(path, _)| path == requested)
                .map(|(_, kind)| *kind)
                .context("not_linked: path is not linked in the referenced reply");
        }
    }
    #[cfg(test)]
    REPLY_LINK_LOOKUPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let reply = matching_reply_text(
        &provider,
        &session_id,
        &conversation,
        hint.as_deref(),
        anchor,
        message_id,
        cursor.map(|cursor| (cursor, control.agent_ended(id))),
    )?
    .context("not_linked: reply not found in this agent's transcript")?;
    let links = extract_reply_links(&reply, cwd);
    let matched = links
        .iter()
        .find(|(path, _)| path == requested)
        .map(|(_, kind)| *kind);
    let mut cache = REPLY_LINKS_CACHE.lock().unwrap();
    if cache.len() >= MAX_CACHED_REPLY_LINKS
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, entry)| entry.cached_at)
            .map(|(entry_key, _)| entry_key.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(
        key,
        CachedReplyLinks {
            cached_at: std::time::Instant::now(),
            links,
        },
    );
    matched.context("not_linked: path is not linked in the referenced reply")
}

fn matching_reply_text(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&std::path::Path>,
    anchor: &str,
    message_id: Option<&str>,
    // The cursor the reply was read from, and whether its agent has ended.
    cursor: Option<(&str, bool)>,
) -> Result<Option<String>> {
    const MAX_REPLY_TEXT: usize = 256 * 1024;
    let matches = |text: &str, msg_id: Option<&str>| {
        if vendetta_protocol::reference::reply_anchor(text) == anchor {
            return true;
        }
        message_id.is_some()
            && message_id == msg_id
            && text.len() > MAX_REPLY_TEXT
            && {
                let mut cut = text.to_owned();
                let said = format!(
                    "\n\n_Cut here: the reply was {} KiB, past the {} KiB a reply carries; the rest is in the agent's terminal._",
                    cut.len().div_ceil(1024),
                    MAX_REPLY_TEXT / 1024
                );
                let mut end = MAX_REPLY_TEXT.saturating_sub(said.len());
                while !cut.is_char_boundary(end) {
                    end -= 1;
                }
                cut.truncate(end);
                cut.push_str(&said);
                vendetta_protocol::reference::reply_anchor(&cut) == anchor
            }
    };
    if let Some((cursor, ended)) = cursor {
        let read = transcripts::read(
            provider,
            session_id,
            conversation,
            hint,
            Some(cursor),
            None,
            ended,
        )?;
        if let Some(found) = read.messages.into_iter().find(|message| {
            (message.final_reference.is_some() || message.id.starts_with("vendetta-part:"))
                && matches(&message.text, Some(&message.id))
        }) {
            return Ok(Some(found.text));
        }
    }
    if let Some(entries) = transcripts::history_of(
        provider,
        session_id,
        hint,
        transcripts::MAX_HISTORY_ENTRIES,
        transcripts::HistoryContent::default(),
        None,
        None,
    )? && let Some(found) = entries.into_iter().rev().find(|entry| {
        !entry.owner
            && !entry.response
            && entry.anchor.is_some()
            && (entry.anchor.as_deref() == Some(anchor) || matches(&entry.text, None))
    }) {
        return Ok(Some(found.text));
    }
    Ok(None)
}

fn extract_reply_links(
    reply: &str,
    cwd: &str,
) -> Vec<(std::path::PathBuf, vendetta_media::video::Linked)> {
    let base = (!cwd.is_empty()).then(|| std::path::Path::new(cwd));
    let mut links = Vec::new();
    for reference in vendetta_media::video::media_references(reply) {
        let Some((kind, path)) = vendetta_media::video::media_reference_path(&reference.target)
        else {
            continue;
        };
        let resolved = if path.is_absolute() {
            path
        } else if let Some(base) = base {
            base.join(path)
        } else {
            continue;
        };
        links.push((vendetta_media::video::normalize_path(&resolved), kind));
    }
    links
}

fn probe_linked_file(
    kind: vendetta_media::video::Linked,
    path: &std::path::Path,
    file: &mut std::fs::File,
    size: u64,
) -> std::result::Result<(), vendetta_media::video::Refusal> {
    use std::io::{Read, Seek, SeekFrom};
    use vendetta_media::video::{Linked, Refusal};
    match kind {
        Linked::File => vendetta_media::file::probe(path, file, size)
            .map(|_| ())
            .map_err(|_| Refusal::UnsupportedFile),
        Linked::Audio => vendetta_media::video::probe_linked(Linked::Audio, file, size)
            .map(|_| ())
            .map_err(|_| Refusal::UnsupportedAudio),
        Linked::Video => {
            if vendetta_media::video::probe_linked(Linked::Video, file, size).is_ok() {
                return Ok(());
            }
            if file.seek(SeekFrom::Start(0)).is_err() {
                return Err(Refusal::Unreadable);
            }
            let mut head = [0u8; 16];
            let n = file.read(&mut head).map_err(|_| Refusal::Unreadable)?;
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            let container_ok = match ext.as_deref() {
                Some("mp4" | "m4v" | "mov") => n >= 8 && &head[4..8] == b"ftyp",
                Some("webm" | "mkv") => n >= 4 && head[..4] == [0x1a, 0x45, 0xdf, 0xa3],
                Some("avi") => n >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"AVI ",
                _ => false,
            };
            if container_ok {
                Ok(())
            } else {
                Err(Refusal::Unsupported)
            }
        }
        Linked::Subtitles => {
            if size > vendetta_media::subtitles::MAX_BYTES as u64 {
                return Err(Refusal::FileTooLarge);
            }
            if file.seek(SeekFrom::Start(0)).is_err() {
                return Err(Refusal::Unreadable);
            }
            let mut raw = Vec::with_capacity(size as usize);
            file.read_to_end(&mut raw)
                .map_err(|_| Refusal::Unreadable)?;
            let vtt = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("vtt"));
            if vendetta_media::subtitles::parse(&raw, vtt, u32::MAX).is_ok() {
                Ok(())
            } else {
                Err(Refusal::UnsupportedFile)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_links_cache_serves_repeated_lookups_for_same_reply() {
        let key = ReplyLinksKey {
            provider: "fixture".into(),
            session_id: "s-cache".into(),
            conversation: "c-cache".into(),
            cwd: "/wt".into(),
            anchor: "anchor-cache".into(),
        };
        let target = std::path::PathBuf::from("/wt/docs/a.md");
        {
            let mut cache = REPLY_LINKS_CACHE.lock().unwrap();
            cache.insert(
                key.clone(),
                CachedReplyLinks {
                    cached_at: std::time::Instant::now(),
                    links: vec![(target.clone(), vendetta_media::video::Linked::File)],
                },
            );
        }
        let found = {
            let cache = REPLY_LINKS_CACHE.lock().unwrap();
            cache.get(&key).and_then(|entry| {
                entry
                    .links
                    .iter()
                    .find(|(path, _)| path == &target)
                    .map(|(_, kind)| *kind)
            })
        };
        assert_eq!(found, Some(vendetta_media::video::Linked::File));
        assert_eq!(
            extract_reply_links("Read [a](file:///wt/docs/../docs/a.md).", "/wt"),
            vec![(target, vendetta_media::video::Linked::File)]
        );
    }

    #[test]
    fn reply_links_cache_is_isolated_per_instance() {
        let first = vendetta_instance::Instance::new("first");
        let second = vendetta_instance::Instance::new("second");
        let key = ReplyLinksKey {
            provider: "fixture".into(),
            session_id: "s-isolated".into(),
            conversation: "c-isolated".into(),
            cwd: "/wt".into(),
            anchor: "anchor-isolated".into(),
        };
        let target = std::path::PathBuf::from("/wt/docs/a.md");
        first.run(|| {
            REPLY_LINKS_CACHE.lock().unwrap().insert(
                key.clone(),
                CachedReplyLinks {
                    cached_at: std::time::Instant::now(),
                    links: vec![(target.clone(), vendetta_media::video::Linked::File)],
                },
            );
        });
        assert!(first.run(|| REPLY_LINKS_CACHE.lock().unwrap().contains_key(&key)));
        assert!(!second.run(|| REPLY_LINKS_CACHE.lock().unwrap().contains_key(&key)));
    }
}
