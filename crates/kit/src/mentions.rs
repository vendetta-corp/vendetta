//! Naming an agent or task with @ in a message: the message keeps the
//! readable `@Name`, and the server adds a references block for each one the
//! text still names. The apps show the text without that block, each name it
//! lists as a link.

/// The @ word being typed at the end of the text: after a space or at the
/// start, up to the end, with no space in it yet.
pub fn typing(text: &str) -> Option<&str> {
    let at = text.rfind('@')?;
    if text[..at]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        return None;
    }
    let term = &text[at + 1..];
    (term.chars().count() <= 40 && !term.contains(char::is_whitespace)).then_some(term)
}

/// The text with the @ word being typed replaced by this name.
#[cfg_attr(feature = "ffi", uniffi::export(name = "mention_inserted"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = mentionInserted))]
pub fn inserted(name: &str, text: &str) -> String {
    match typing(text).and(text.rfind('@')) {
        Some(at) => format!("{}@{name} ", &text[..at]),
        None => format!("{text}@{name} "),
    }
}

/// Whether the name or one of its details has the term, ignoring case.
pub fn matches(fields: &[&str], term: &str) -> bool {
    let term = term.to_lowercase();
    term.is_empty()
        || fields
            .iter()
            .any(|field| field.to_lowercase().contains(&term))
}

/// The agents @ lists in the chat `open`, whose project's group is `group`,
/// each once: its project's first, exactly as that project's page lists them,
/// then the Master, then every other section's, in the list's order. The
/// Master's chat and a chat in no project put none ahead.
pub fn agents<'a>(
    list: &'a vendetta_app_wire::ChatList,
    open: Option<&str>,
    group: Option<&str>,
) -> Vec<&'a str> {
    let master = list.master.as_deref();
    let group = group.filter(|_| open.is_none() || open != master);
    let (own, others): (Vec<_>, Vec<_>) = list
        .sections
        .iter()
        .partition(|section| group == Some(section.id.as_str()));
    let rows = |section: &'a vendetta_app_wire::ListSection| {
        section.rows.iter().map(|row| row.topic.as_str())
    };
    let mut seen = std::collections::HashSet::new();
    own.into_iter()
        .flat_map(rows)
        .chain(master)
        .chain(others.into_iter().flat_map(rows))
        .filter(|topic| seen.insert(*topic))
        .collect()
}

/// The indexes of the mentions a sent message names, each kind and ID once,
/// for the server's references block.
pub fn references(text: &str, mentions: &[(&str, &str, &str)]) -> Vec<usize> {
    let mut named: Vec<usize> = Vec::new();
    for (index, (kind, id, name)) in mentions.iter().enumerate() {
        let seen = named
            .iter()
            .any(|&other| (mentions[other].0, mentions[other].1) == (*kind, *id));
        if !seen && names(text, name) {
            named.push(index);
        }
    }
    named
}

/// Whether the text has `@name` as a whole name: `@Photo 1` is not in `@Photo 10`.
fn names(text: &str, name: &str) -> bool {
    let word = format!("@{name}");
    text.match_indices(&word)
        .any(|(at, _)| whole(text, &word, at + word.len()))
}

/// A name ending in a digit ends where the text's digits do.
fn whole(text: &str, word: &str, end: usize) -> bool {
    !(word.ends_with(|c: char| c.is_ascii_digit())
        && text[end..].starts_with(|c: char| c.is_ascii_digit()))
}

/// What the composer says while a message in a shared chat names a person:
/// it goes to the people of the chat as a note, never to the agent.
pub const NOTE_WARNING: &str = "Only people see this; the agent won't.";

/// The people of a shared chat a message names with `@Name`, as indexes
/// into `names`, their display names, each once in order. A message that
/// names any is a note.
pub fn people_named(text: &str, names: &[&str]) -> Vec<usize> {
    // Where `@name` stands whole: not inside a longer word, nor a longer
    // name of the chat at the same place (`@Bob Ray` is not `@Bob`).
    let at = |name: &str| -> Vec<usize> {
        let word = format!("@{name}");
        text.match_indices(&word)
            .filter(|(start, _)| {
                let end = start + word.len();
                !text[end..].starts_with(|c: char| c.is_alphanumeric())
                    && !names.iter().any(|longer| {
                        longer.len() > name.len()
                            && longer.starts_with(name)
                            && text[start + 1..].starts_with(longer)
                    })
            })
            .map(|(start, _)| start)
            .collect()
    };
    let mut named: Vec<usize> = Vec::new();
    for (index, name) in names.iter().enumerate() {
        if !name.is_empty()
            && !named.iter().any(|&other| names[other] == *name)
            && !at(name).is_empty()
        {
            named.push(index);
        }
    }
    named
}

/// A note's heading: who wrote it to whom, "You" and "you" for this person.
/// "Ana to you", "You to Bob and Cara", "Ana to Bob, Cara, and you".
pub fn note_heading(by: &str, mine: bool, mentions: &[(&str, bool)]) -> String {
    let names: Vec<&str> = mentions
        .iter()
        .map(|&(name, me)| if me { "you" } else { name })
        .collect();
    let to = match names.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    };
    format!("{} to {to}", if mine { "You" } else { by })
}

/// A note's heading from its wire form.
pub fn heading(note: &vendetta_app_wire::Note) -> String {
    let mentions: Vec<(&str, bool)> = note
        .mentions
        .iter()
        .map(|person| (person.display_name.as_str(), person.me))
        .collect();
    note_heading(&note.by.display_name, note.by.me, &mentions)
}

/// What an attached photo is named: `Photo N`, N its place among the
/// message's attachments from 1, as the agent is told it (album member N).
const PHOTO: &str = "Photo ";
/// How the server's references block line for a photo ends.
const PHOTO_REFERENCE: &str = "photo attached to this message";

/// The name of the message's Nth attachment, a photo.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = photoName))]
pub fn photo_name(number: u32) -> String {
    format!("{PHOTO}{number}")
}

/// The photo number a name like `Photo 2` gives.
pub fn photo_number(name: &str) -> Option<u32> {
    name.strip_prefix(PHOTO)?
        .parse()
        .ok()
        .filter(|&number| number > 0)
}

/// What the server's references block says of `@Photo N`, a message's Nth
/// of `attachments` attachments: album member N when there are several.
pub fn photo_reference(number: u32, attachments: usize) -> String {
    if attachments > 1 {
        format!("album member {number}, a {PHOTO_REFERENCE}")
    } else {
        format!("the {PHOTO_REFERENCE}")
    }
}

/// A message still on its way as Vendetta will have it: the text, then the
/// references block's lines for the photos it names, so they show as chips
/// before the server's copy arrives.
pub fn with_photo_references(text: &str, named: &[u32], attachments: usize) -> String {
    let lines: Vec<String> = named
        .iter()
        .filter(|&&number| number >= 1 && number as usize <= attachments)
        .map(|&number| {
            format!(
                "- @{}: {}",
                photo_name(number),
                photo_reference(number, attachments)
            )
        })
        .collect();
    if lines.is_empty() {
        text.to_owned()
    } else {
        format!("{text}{}{}", block_start(), lines.join("\n"))
    }
}

/// The photos a message about to go names with `@Photo N`, once each in
/// order, of `photos`, the numbers of its attachments that are photos.
pub fn photo_references(text: &str, photos: &[u32]) -> Vec<u32> {
    let mut named: Vec<u32> = photos
        .iter()
        .copied()
        .filter(|&number| names(text, &photo_name(number)))
        .collect();
    named.sort_unstable();
    named.dedup();
    named
}

/// The text after attachment `removed` (from 1) left the message: each
/// `@Photo` naming it goes, with the space after it, and those after it
/// count one lower, as the agent will number them.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = photoRemoved))]
pub fn photo_removed(text: &str, removed: u32) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let marker = format!("@{PHOTO}");
    while let Some(at) = rest.find(&marker) {
        out.push_str(&rest[..at]);
        let after = &rest[at + marker.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        match after[..digits].parse::<u32>() {
            Ok(number) if number == removed => {
                let tail = &after[digits..];
                rest = tail.strip_prefix(' ').unwrap_or(tail);
            }
            Ok(number) if number > removed => {
                out.push_str(&marker);
                out.push_str(&(number - 1).to_string());
                rest = &after[digits..];
            }
            _ => {
                out.push_str(&marker);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// How the server's references block starts, after the owner's text.
fn block_start() -> String {
    format!("\n\n{}\n", vendetta_app_wire::REFERENCES_START)
}

/// What a mention names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    /// An agent's chat, by its conversation key.
    Agent,
    /// A personal hub task, by its ID.
    Task,
    /// A photo attached to the same message, by its place among the attachments.
    Photo,
}

/// One `@Name` an owner message's references block names, drawn as a link.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Link {
    pub name: String,
    pub kind: LinkKind,
    /// The agent's conversation key, the task's ID, or the photo's number.
    pub id: String,
    /// What it opens: `vendetta://conversation/HASH`, the reference link to
    /// that very agent's chat, never a copy of its session elsewhere,
    /// `vendetta://task/ID`, or `vendetta://photo/N`, the message's own Nth
    /// attachment.
    pub link: String,
    /// Where the shown text has `@Name`, as UTF-16 start and end offsets.
    pub at: Vec<[u32; 2]>,
}

/// An owner message as the apps show it: the text before the server's
/// references block, and each `@Name` the block names as a link. None when
/// the text ends in no such block.
pub fn shown(text: &str) -> Option<(String, Vec<Link>)> {
    let (shown, block) = block(text)?;
    let mut links: Vec<Link> = block.into_iter().map(|(_, link)| link).collect();
    place(shown, &mut links);
    links.retain(|link| !link.at.is_empty());
    Some((shown.to_owned(), links))
}

/// A queued owner message after its shown text was edited to `edited`: the
/// new text with the block's line for each `@Name` it still names, so the
/// agent still gets the references. The edit alone when `queued` has no block
/// or the edit names none of it.
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = mentionEdited))]
pub fn edited(queued: &str, edited: &str) -> String {
    let Some((_, block)) = block(queued) else {
        return edited.to_owned();
    };
    let (lines, mut links): (Vec<&str>, Vec<Link>) = block.into_iter().unzip();
    place(edited, &mut links);
    let kept: Vec<&str> = lines
        .into_iter()
        .zip(&links)
        .filter(|(_, link)| !link.at.is_empty())
        .map(|(line, _)| line)
        .collect();
    if kept.is_empty() {
        return edited.to_owned();
    }
    format!("{edited}{}{}", block_start(), kept.join("\n"))
}

/// The text before the references block, and each of its lines with the
/// link it names, each name once; none unless every line is a reference.
fn block(text: &str) -> Option<(&str, Vec<(&str, Link)>)> {
    let opening = block_start();
    let start = text.rfind(&opening)?;
    let mut links: Vec<(&str, Link)> = Vec::new();
    for whole in text[start + opening.len()..].lines() {
        let line = whole.strip_prefix("- @")?;
        let mut named = None;
        let link = if let Some((name, reference)) = line.split_once(": ")
            && reference.ends_with(PHOTO_REFERENCE)
        {
            photo_number(name).map(|_| (name, LinkKind::Photo, &name[PHOTO.len()..]))
        } else if let Some((name, reference)) = line.split_once(": Vendetta agent") {
            reference
                .rsplit_once(", conversation_key ")
                .map(|(head, key)| {
                    named = head
                        .rsplit_once(", link ")
                        .and_then(|(_, link)| crate::references::parse(link));
                    (name, LinkKind::Agent, key.trim())
                })
        } else {
            let (name, reference) = line.split_once(": personal hub task ")?;
            reference
                .split_whitespace()
                .next()
                .map(|id| (name, LinkKind::Task, id))
        };
        if let Some((name, kind, id)) = link
            && !name.is_empty()
            && !id.is_empty()
            && !links.iter().any(|(_, link)| link.name == name)
        {
            let link = Link {
                name: name.to_owned(),
                kind,
                id: id.to_owned(),
                link: named
                    .as_ref()
                    .map_or_else(|| link_to(kind, id), crate::references::link),
                at: Vec::new(),
            };
            links.push((whole, link));
        }
    }
    Some((&text[..start], links))
}

/// Where the text has each link's `@Name`; a longer name wins where one name
/// starts another.
fn place(text: &str, links: &mut [Link]) {
    let mut order: Vec<usize> = (0..links.len()).collect();
    order.sort_by_key(|&index| std::cmp::Reverse(links[index].name.len()));
    let mut taken: Vec<(usize, usize)> = Vec::new();
    for index in order {
        let word = format!("@{}", links[index].name);
        for (at, _) in text.match_indices(&word) {
            let end = at + word.len();
            if !whole(text, &word, end) || taken.iter().any(|&(s, e)| at < e && s < end) {
                continue;
            }
            taken.push((at, end));
            let utf16 = |byte: usize| text[..byte].encode_utf16().count() as u32;
            links[index].at.push([utf16(at), utf16(end)]);
        }
    }
}

/// The link a mention opens: a task by the app's route to it, an agent's chat,
/// when its line has no link, by the name a worker alone gives it: which one it
/// is on only the server knows, and it takes that name too.
fn link_to(kind: LinkKind, id: &str) -> String {
    match kind {
        LinkKind::Agent => crate::references::link(&crate::references::Reference {
            hash: crate::references::place_hash(id, None),
            anchor: None,
        }),
        LinkKind::Photo => format!("vendetta://photo/{id}"),
        LinkKind::Task => {
            let mut path = String::new();
            for byte in id.bytes() {
                if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                    path.push(byte as char);
                } else {
                    path.push_str(&format!("%{byte:02X}"));
                }
            }
            format!("vendetta://task/{path}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "\n\nVendetta references:\n";

    #[test]
    fn photo_references_name_whole_numbers_of_photos_only() {
        let text = "Compare @Photo 3 with @Photo 1 and @Photo 10, not @Photo 23 @Photo 1";
        assert_eq!(photo_references(text, &[1, 2, 3]), vec![1, 3]);
        assert_eq!(photo_references(text, &[1, 3, 10]), vec![1, 3, 10]);
        assert_eq!(photo_references("@Photo 10", &[1]), Vec::<u32>::new());
        assert_eq!(photo_references("no refs", &[1, 2]), Vec::<u32>::new());
        assert_eq!(photo_number("Photo 4"), Some(4));
        assert_eq!(photo_number("Photo 0"), None);
        assert_eq!(photo_number("Photos 4"), None);
        assert_eq!(photo_name(2), "Photo 2");
    }

    #[test]
    fn a_message_on_its_way_shows_its_photo_references_as_the_server_will() {
        let album = with_photo_references("See @Photo 2", &[2, 5], 3);
        assert_eq!(
            album,
            format!(
                "See @Photo 2{BLOCK}- @Photo 2: album member 2, a photo attached to this message"
            )
        );
        let (visible, links) = shown(&album).unwrap();
        assert_eq!(
            (visible.as_str(), links[0].link.as_str()),
            ("See @Photo 2", "vendetta://photo/2")
        );
        assert_eq!(
            with_photo_references("@Photo 1", &[1], 1),
            format!("@Photo 1{BLOCK}- @Photo 1: the photo attached to this message")
        );
        assert_eq!(with_photo_references("plain", &[], 2), "plain");
    }

    #[test]
    fn a_removed_photo_leaves_its_references_and_renumbers_the_rest() {
        assert_eq!(
            photo_removed("@Photo 1 vs @Photo 2 and @Photo 3, @Photo 12 @Photo", 2),
            "@Photo 1 vs and @Photo 2, @Photo 11 @Photo"
        );
        assert_eq!(photo_removed("see @Photo 1", 1), "see ");
        assert_eq!(photo_removed("@Photo 2", 3), "@Photo 2");
    }

    #[test]
    fn photo_lines_show_as_links_to_the_message_photos() {
        let text = format!(
            "Circle on @Photo 2, like @Photo 1 and @Agent{BLOCK}- @Photo 1: album member 1, a photo attached to this message\n- @Photo 2: album member 2, a photo attached to this message\n- @Agent: Vendetta agent, conversation_key k"
        );
        let (visible, links) = shown(&text).unwrap();
        assert_eq!(visible, "Circle on @Photo 2, like @Photo 1 and @Agent");
        let photos: Vec<(&str, &str, &str, Vec<[u32; 2]>)> = links
            .iter()
            .filter(|link| link.kind == LinkKind::Photo)
            .map(|link| {
                (
                    link.name.as_str(),
                    link.id.as_str(),
                    link.link.as_str(),
                    link.at.clone(),
                )
            })
            .collect();
        assert_eq!(
            photos,
            vec![
                ("Photo 1", "1", "vendetta://photo/1", vec![[25, 33]]),
                ("Photo 2", "2", "vendetta://photo/2", vec![[10, 18]]),
            ]
        );
        assert!(links.iter().any(|link| link.kind == LinkKind::Agent));
        // One photo alone is named as the photo attached.
        let one = format!("Look @Photo 1{BLOCK}- @Photo 1: the photo attached to this message");
        assert_eq!(shown(&one).unwrap().1[0].at, vec![[5, 13]]);
        // `@Photo 1` inside `@Photo 10` is not it.
        let ten =
            format!("@Photo 10{BLOCK}- @Photo 1: album member 1, a photo attached to this message");
        assert!(shown(&ten).unwrap().1.is_empty());
    }

    /// One session on a host and in its sandbox: each mention opens the copy it
    /// names, from the chats held, by the name the server gives it; on a line
    /// without one, by the name a worker joined to no coordinator gives it.
    #[test]
    fn a_mention_opens_the_copy_it_names() {
        use crate::references::{conversation_hash, parse, place_hash, topic_of};
        use serde_json::json;
        let host = "vendetta:conversation:v1/6:claude/7:session";
        let boxed = format!("vendetta:machine:v1/4:shop/{}:{host}", host.len());
        let worker = Some("00112233aabbccdd");
        let open = |key: &str, joined: Option<&str>, with_link: bool| {
            let topic = |id: &str, key: &str| {
                json!({"id": id, "title": id, "state": "idle", "group": "g", "master": false,
                    "manager": false, "read": "0", "created_ms": 1, "muted": false, "kept": false,
                    "ephemeral": false, "reload_pending": false,
                    "conversation": conversation_hash(key), "fleet_key": place_hash(key, joined)})
            };
            let mut chat = crate::chat::Chat::new();
            chat.apply(
                &json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d",
                "features": {}, "groups": [], "root_read": "0", "queues": [], "older": [],
                "topics": [topic("host", host), topic("boxed", &boxed)], "messages": []}),
            );
            let link = match with_link {
                true => format!(", link vendetta://conversation/{}", place_hash(key, joined)),
                false => String::new(),
            };
            let text = format!(
                "ask @Helper{BLOCK}- @Helper: Vendetta agent in project vendetta (claude){link}, conversation_key {key}"
            );
            let (_, links) = shown(&text).unwrap();
            assert_eq!(links[0].id, key);
            topic_of(&chat.state, &parse(&links[0].link).unwrap().hash, &[])
        };
        for (key, chat) in [(host, "host"), (&boxed, "boxed")] {
            assert_eq!(open(key, None, true).as_deref(), Some(chat));
            assert_eq!(open(key, worker, true).as_deref(), Some(chat));
            assert_eq!(open(key, None, false).as_deref(), Some(chat));
            // Joined, a line without its name is the server's to open, never a copy's.
            assert_eq!(open(key, worker, false), None);
        }
    }

    #[test]
    fn people_named_and_note_headings() {
        let names = ["Bob", "Bob Ray", "Cara", ""];
        assert_eq!(people_named("hi @Bob Ray and @Cara", &names), [1, 2]);
        assert_eq!(people_named("hi @Bob, @Bob", &names), [0]);
        assert!(people_named("@Bobby and @Carala", &names).is_empty());
        assert!(people_named("nobody", &names).is_empty());
        assert_eq!(note_heading("Ana", false, &[("Bob", true)]), "Ana to you");
        assert_eq!(
            note_heading("Ana", true, &[("Bob", false), ("Cara", false)]),
            "You to Bob and Cara"
        );
        assert_eq!(
            note_heading(
                "Ana",
                false,
                &[("Bob", false), ("Cara", false), ("Dan", true)]
            ),
            "Ana to Bob, Cara, and you"
        );
    }
}
