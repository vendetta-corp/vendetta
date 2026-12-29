//! The app wire types (`vendetta_app_wire`) and what only the server derives
//! for them: conversions from worker listings, content keys, and links.
use sha2::{Digest, Sha256};
pub use vendetta_app_wire::*;

/// What a media key starts with; text keys are hex.
pub const MEDIA_KEY: &str = "r";

/// Blob IDs of pinned media start with this, then 32 hex digits of the hash.
pub const PINNED_PREFIX: &str = "m-";

/// The content key of a photo or video a final reply attached: the same for
/// its live message and its reply's history copy, which carries it as a blob.
pub fn media_key(anchor: &str, blob: &str) -> String {
    let digest = Sha256::digest(format!("agent\nmedia\n{anchor}\n{blob}"));
    let hex: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{MEDIA_KEY}{hex}")
}

/// A listing's `declared`.
pub(crate) fn declared_from_info(declared: &vendetta_protocol::Declared) -> Declared {
    Declared {
        folder: declared.folder.clone(),
        worker: declared.worker.clone(),
        id: declared.id.clone(),
        paused: declared.paused,
        idle_stopped: declared.idle_stopped,
        failed: declared.failed.clone(),
    }
}

/// A worker entry's `declared`.
pub fn declared_from_entry(entry: &serde_json::Value) -> Option<Declared> {
    let declared = entry.get("declared")?;
    Some(Declared {
        folder: declared["folder"].as_str()?.to_owned(),
        worker: declared["worker"].as_str().map(str::to_owned),
        id: declared["id"].as_str()?.to_owned(),
        paused: declared["paused"] == true,
        idle_stopped: declared["idle_stopped"] == true,
        failed: declared["failed"].as_str().map(str::to_owned),
    })
}

/// The checkout an agent works in, as the apps group a project's chats,
/// with its branch and the agent's folder in it.
pub(crate) fn checkout_from_ref(
    checkout: &vendetta_protocol::rpc::projects::CheckoutRef,
    branch: &str,
    cwd: &str,
) -> Option<TopicCheckout> {
    (!checkout.place.is_empty() && !checkout.path.is_empty() && checkout.path.len() <= 4096).then(
        || TopicCheckout {
            place: checkout.place.clone(),
            path: checkout.path.clone(),
            name: folder_name(&checkout.path),
            branch: (!branch.is_empty() && branch.len() <= 255).then(|| branch.to_owned()),
            cwd: (!cwd.is_empty() && cwd.len() <= 4096).then(|| home_short(cwd)),
        },
    )
}

/// A worker entry's `checkout`, `branch`, and `cwd`.
pub fn checkout_from_entry(entry: &serde_json::Value) -> Option<TopicCheckout> {
    checkout_from_ref(
        &serde_json::from_value(entry["checkout"].clone()).ok()?,
        entry["branch"].as_str().unwrap_or_default(),
        entry["cwd"].as_str().unwrap_or_default(),
    )
}

/// `path` with this host's home folder written `~`.
pub fn home_short(path: &str) -> String {
    let home = vendetta_instance::var("HOME").unwrap_or_default();
    home_short_in(path, home.trim_end_matches('/'))
}

fn home_short_in(path: &str, home: &str) -> String {
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
            format!("~{rest}")
        }
        _ => path.to_owned(),
    }
}

/// What a press tells the owner of a card it can no longer answer.
pub fn unanswerable_notice(answerable: &Answerable) -> &'static str {
    match (answerable.by, answerable.reason) {
        (AnswerBy::Message, _) | (_, Some(UnanswerableReason::Exited)) => {
            "The agent exited, so this can no longer be answered here. Send a message to continue its conversation. Nothing was sent."
        }
        (_, Some(UnanswerableReason::Restarted)) => {
            "The agent restarted, so this can no longer be answered. Nothing was sent."
        }
        (_, Some(UnanswerableReason::VendettaRestarted)) => {
            "Vendetta restarted since this was asked, so it can no longer be answered here. One still open is asked again. Nothing was sent."
        }
        (_, Some(UnanswerableReason::Answered)) => "This was answered already. Nothing was sent.",
        (_, Some(UnanswerableReason::Unreachable)) => {
            "Vendetta cannot reach the agent's session to answer this. Answer it in the agent's terminal. Nothing was sent."
        }
        _ => "This closed or changed in the agent's terminal. Nothing was sent.",
    }
}

#[cfg(test)]
mod home_tests {
    #[test]
    fn the_home_folder_is_written_as_a_tilde() {
        let short = |path| super::home_short_in(path, "/home/u");
        assert_eq!(short("/home/u/projects/x"), "~/projects/x");
        assert_eq!(short("/home/u"), "~");
        assert_eq!(short("/home/user/x"), "/home/user/x");
        assert_eq!(short("/work/x"), "/work/x");
        assert_eq!(super::home_short_in("/work/x", ""), "/work/x");
    }
}

/// A checkout's folder name, as lists show it.
pub fn folder_name(path: &str) -> String {
    let path = path.trim_end_matches('/');
    path.rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_owned()
}

/// A listing's `sandbox`, when it names a valid sandbox.
/// Another worker's, as an app's topic names it.
pub(crate) fn worker_from_info(worker: &vendetta_protocol::AgentWorker) -> Option<TopicWorker> {
    (vendetta_protocol::rpc::coordinator::valid_worker_id(&worker.id)
        && !worker.name.is_empty()
        && worker.name.len() <= 64)
        .then(|| TopicWorker {
            id: worker.id.clone(),
            name: worker.name.clone(),
        })
}

/// A deletion that waits for its computer, as the worker lists it.
pub(crate) fn deletion_from_info(
    deletion: vendetta_protocol::rpc::deletions::DeletionAsked,
) -> TopicDeletion {
    use vendetta_protocol::rpc::deletions::WaitingState;
    TopicDeletion {
        state: match deletion.state {
            WaitingState::Waits => DeletionState::Waits,
            WaitingState::Sent => DeletionState::Sent,
            WaitingState::Refused => DeletionState::Refused,
        },
        computer: deletion.computer,
        reason: deletion.reason,
    }
}

pub(crate) fn sandbox_from_info(sandbox: &vendetta_protocol::Sandbox) -> Option<AgentSandbox> {
    vendetta_protocol::valid_sandbox_name(&sandbox.name).then(|| AgentSandbox {
        name: sandbox.name.clone(),
        state: match sandbox.state {
            vendetta_protocol::SandboxState::Running => SandboxState::Running,
            vendetta_protocol::SandboxState::Stopped => SandboxState::Stopped,
            vendetta_protocol::SandboxState::Unreachable => SandboxState::Unreachable,
            vendetta_protocol::SandboxState::Unavailable => SandboxState::Unavailable,
            vendetta_protocol::SandboxState::Updating => SandboxState::Updating,
        },
    })
}

/// A worker entry's `sandbox`, when it names a valid sandbox.
pub fn sandbox_from_entry(entry: &serde_json::Value) -> Option<AgentSandbox> {
    let sandbox = entry.get("sandbox")?;
    let name = sandbox["name"].as_str()?;
    vendetta_protocol::valid_sandbox_name(name).then(|| AgentSandbox {
        name: name.to_owned(),
        state: serde_json::from_value(sandbox["state"].clone())
            .unwrap_or(SandboxState::Unreachable),
    })
}

/// A listing's received share, from its typed field.
pub(crate) fn shared_from_info(shared: &vendetta_protocol::Shared) -> SharedFrom {
    SharedFrom {
        by: shared.by.clone(),
        state: match shared.state {
            vendetta_protocol::SharedState::Linked => PeerState::Linked,
            vendetta_protocol::SharedState::Unreachable => PeerState::Unreachable,
        },
    }
}

/// A worker entry's `shared`, when it names its sharer.
pub fn shared_from_entry(entry: &serde_json::Value) -> Option<SharedFrom> {
    let shared: vendetta_protocol::Shared =
        serde_json::from_value(entry.get("shared")?.clone()).ok()?;
    (vendetta_protocol::valid_person_name(&shared.person) && !shared.by.is_empty())
        .then(|| shared_from_info(&shared))
}

/// A listing's given share.
pub(crate) fn share_from_given(share: &vendetta_protocol::ShareGiven) -> ShareTo {
    ShareTo {
        id: share.id.clone(),
        name: share.name.clone(),
    }
}

/// A worker entry's `shares`; those it cannot read are left out.
pub(crate) fn shares_from_entry(entry: &serde_json::Value) -> Vec<ShareTo> {
    entry["shares"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|share| serde_json::from_value(share.clone()).ok())
        .map(|share: vendetta_protocol::ShareGiven| share_from_given(&share))
        .collect()
}

/// Web links in Markdown or bare text, in order and without repeats.
pub(crate) fn links(text: &str) -> Vec<String> {
    use pulldown_cmark::{Event, Parser, Tag};
    let web = |url: &str| {
        let lower = url.to_ascii_lowercase();
        lower.starts_with("http://") || lower.starts_with("https://")
    };
    let mut found: Vec<String> = Parser::new(text)
        .filter_map(|event| match event {
            Event::Start(Tag::Link { dest_url, .. }) if web(&dest_url) => {
                Some(dest_url.to_string())
            }
            _ => None,
        })
        .collect();
    let mut rest = text;
    while let Some(at) = rest
        .find("https://")
        .into_iter()
        .chain(rest.find("http://"))
        .min()
    {
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || "<>()[]\"'`".contains(c))
            .unwrap_or(tail.len());
        // Sentence punctuation after a link is not part of it.
        let url = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if url.len() > "https://".len() {
            found.push(url.to_owned());
        }
        rest = &tail[end.max(1)..];
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|url| seen.insert(url.clone()));
    found
}

/// What a message shows, one string per separately shown part: a voice note's
/// transcript and each response of a running turn. The agent's transcript
/// records each of these on its own.
fn shown(message: &Message) -> Vec<&str> {
    // A reply's video, audio, or document message shows its link's text at most, which
    // no transcript records on its own: only its media key ties it.
    if matches!(message.kind, Kind::Video | Kind::Audio)
        || (message.kind == Kind::Document && message.from == Sender::Agent)
    {
        return Vec::new();
    }
    if message.format == TextFormat::Progress {
        return message.responses.iter().map(String::as_str).collect();
    }
    let text = match (message.kind, &message.transcript) {
        (Kind::Voice, Some(transcript)) => transcript.as_str(),
        _ => message.text.as_str(),
    };
    vec![text]
}

/// The owner's `text` as their agent gets it: first in a chat of their own,
/// then in one shared with them, where they are a person to its sharer's worker.
pub fn as_sent(text: &str) -> [String; 2] {
    use vendetta_protocol::{
        prompt_lines::written,
        rpc::conversation::{Origin, OriginKind},
    };
    [Origin::owner(), Origin::of(OriginKind::Person, None)].map(|from| written(&from, text))
}

/// Fills what the server derives from the content: links, references
/// (without their chats, which the hub knows), and match keys.
pub fn derive(message: &mut Message) {
    // A prompt someone else sent (another person of a shared chat, an agent,
    // a schedule) is never one this chat sent: the same words from the owner
    // must not hide it.
    let sender = match (message.from, &message.origin) {
        (Sender::Agent, _) => "agent".to_owned(),
        (Sender::Owner, None) => "owner".to_owned(),
        (Sender::Owner, Some(origin)) => format!(
            "owner\n{}\n{}",
            serde_json::to_string(&origin.kind).unwrap_or_default(),
            origin.name.as_deref().unwrap_or_default()
        ),
    };
    let parts: Vec<String> = shown(message).into_iter().map(str::to_owned).collect();
    let text = parts.join("\n\n");
    message.links = links(&text);
    message.refs = crate::references::find(&text)
        .into_iter()
        .map(|(link, reference)| Ref {
            link,
            topic: None,
            anchor: reference.anchor,
        })
        .collect();
    // A note's one key is its own, set when it is made: never a prompt's.
    if message.note.is_some() {
        return;
    }
    // Media keys tie a reply's photos and videos to it; they come from
    // the reply, not from what the message shows, so they are kept.
    let media: Vec<String> = message
        .same
        .iter()
        .filter(|key| key.starts_with(MEDIA_KEY))
        .cloned()
        .collect();
    message.same = parts
        .iter()
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
        .flat_map(|text| {
            // The owner's words match as their agent's transcript shows them.
            let mut texts = if sender == "owner" {
                as_sent(text).to_vec()
            } else {
                vec![text.to_owned()]
            };
            texts.dedup();
            texts
        })
        .map(|text| {
            let digest = Sha256::digest(format!("{sender}\n{text}"));
            digest[..8]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        })
        .chain(media)
        .collect();
}

/// A running turn's responses, which of them are thinking, and the log row each becomes, with
/// when it was said.
#[derive(Debug, Default, PartialEq)]
pub struct Responses {
    pub responses: Vec<String>,
    pub thinking: Vec<u32>,
    pub sources: Vec<String>,
    pub said: Vec<i64>,
}

/// Splits running-turn text into its responses: U+2029 begins each one, then the marks that say
/// it is the agent's thinking, and which record it is from.
pub fn responses(text: &str) -> Responses {
    let mut out = Responses::default();
    for part in text.split('\u{2029}') {
        let (thinking, piece, part) = vendetta_protocol::response_of(part.trim());
        let part = part.replace(
            [vendetta_protocol::THINKING, vendetta_protocol::SOURCE_MARK],
            "",
        );
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if thinking {
            out.thinking.push(out.responses.len() as u32);
        }
        out.responses.push(part.to_owned());
        let piece = piece.unwrap_or_default();
        out.sources.push(piece.source);
        // Tool lines alone say no time: at the earliest that of the one before.
        let before = out.said.last().copied().unwrap_or_default();
        out.said.push(match piece.ts_ms {
            0 => before,
            ts_ms => ts_ms,
        });
    }
    if out.said.iter().all(|said| *said == 0) && out.sources.iter().all(String::is_empty) {
        out.sources.clear();
        out.said.clear();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_come_from_markdown_and_bare_text_once() {
        assert_eq!(
            links("See [docs](https://a.dev/x) and https://b.dev/y. Again https://a.dev/x"),
            ["https://a.dev/x", "https://b.dev/y"]
        );
        assert!(links("[file](/tmp/x.html)").is_empty());
    }

    #[test]
    fn same_keys_match_a_voice_transcript_and_each_response() {
        let message = |from, kind, format, text: &str| Message {
            format,
            ..Message::new("1".into(), None, from, 0, kind, text.into())
        };
        let mut voice = message(Sender::Owner, Kind::Voice, TextFormat::Plain, "");
        voice.transcript = Some(" hello there ".into());
        crate::app_wire::derive(&mut voice);
        let mut prompt = message(Sender::Owner, Kind::Text, TextFormat::Plain, "hello there");
        crate::app_wire::derive(&mut prompt);
        assert_eq!(voice.same, prompt.same);
        let mut progress = message(Sender::Agent, Kind::Text, TextFormat::Progress, "");
        progress.responses = responses("\u{2029}First\u{2029} Second ").responses;
        crate::app_wire::derive(&mut progress);
        let mut second = message(Sender::Agent, Kind::Text, TextFormat::Markdown, "Second");
        crate::app_wire::derive(&mut second);
        assert_eq!(progress.same.len(), 2);
        assert_eq!(progress.same[1], second.same[0]);
        let mut agent = message(Sender::Agent, Kind::Text, TextFormat::Plain, "hello there");
        crate::app_wire::derive(&mut agent);
        assert_ne!(agent.same, prompt.same);
        // The same words from someone else, such as another person of a
        // shared chat, never match the owner's own prompt, or another sender's.
        let from = |kind, name: &str| {
            let mut theirs = message(Sender::Owner, Kind::Text, TextFormat::Plain, "hello there");
            theirs.origin = Some(Origin {
                kind,
                name: Some(name.into()),
                topic: None,
                via: None,
                computer: None,
                target: None,
            });
            crate::app_wire::derive(&mut theirs);
            theirs.same
        };
        let georgi = from(OriginKind::Person, "Georgi");
        assert_ne!(georgi, prompt.same);
        assert_ne!(georgi, from(OriginKind::Person, "Ana"));
        assert_ne!(georgi, from(OriginKind::Agent, "Georgi"));
        assert_eq!(georgi, from(OriginKind::Person, "Georgi"));
        // Thinking responses have content keys like any other.
        let split = responses("\u{2029}\u{FDD0}Hmm\u{2029}\n\n\u{2029}Second");
        progress.responses = split.responses;
        progress.thinking = split.thinking;
        crate::app_wire::derive(&mut progress);
        assert_eq!(progress.thinking, [0]);
        assert_eq!(progress.same.len(), 2);
        assert_eq!(progress.same[1], second.same[0]);
    }

    #[test]
    fn responses_mark_thinking_by_index_without_the_marker() {
        let split = responses(
            "Before any\n\n\u{2029}\u{FDD0}Weigh it\n\n> carefully\u{2029}\n\n⏺ Bash(ls)\
             \n\n\u{2029}Looking\n\n\u{2029}\u{FDD0}  \u{2029}\n\n\u{2029}\u{FDD0}Then\u{2029}",
        );
        assert_eq!(
            split.responses,
            [
                "Before any",
                "Weigh it\n\n> carefully",
                "⏺ Bash(ls)",
                "Looking",
                "Then"
            ]
        );
        assert_eq!(split.thinking, [1, 4]);
        // A tail cut inside thinking starts with its marker, before or after the ellipsis.
        let cut = responses("\u{FDD0}…\nrest of it\u{2029}\n\n\u{2029}Next");
        assert_eq!(cut.responses, ["…\nrest of it", "Next"]);
        assert_eq!(cut.thinking, [0]);
        let plain = responses("\u{2029}No thinking here");
        assert!(plain.thinking.is_empty());
    }
}
