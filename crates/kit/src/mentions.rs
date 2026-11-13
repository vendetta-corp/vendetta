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

/// The indexes of the mentions a sent message names, each kind and ID once,
/// for the server's references block.
pub fn references(text: &str, mentions: &[(&str, &str, &str)]) -> Vec<usize> {
    let mut named: Vec<usize> = Vec::new();
    for (index, (kind, id, name)) in mentions.iter().enumerate() {
        let seen = named
            .iter()
            .any(|&other| (mentions[other].0, mentions[other].1) == (*kind, *id));
        if !seen && text.contains(&format!("@{name}")) {
            named.push(index);
        }
    }
    named
}

/// How the server's references block starts, after the owner's text.
const REFERENCES: &str = "\n\nMuxscope references:\n";

/// What a mention names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    /// An agent's chat, by its conversation key.
    Agent,
    /// A personal hub task, by its ID.
    Task,
}

/// One `@Name` an owner message's references block names, drawn as a link.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Link {
    pub name: String,
    pub kind: LinkKind,
    /// The agent's conversation key, or the task's ID.
    pub id: String,
    /// What it opens: `muxscope://conversation/HASH`, the reference link to
    /// the agent's chat, or `muxscope://task/ID`.
    pub link: String,
    /// Where the shown text has `@Name`, as UTF-16 start and end offsets.
    pub at: Vec<[u32; 2]>,
}

/// An owner message as the apps show it: the text before the server's
/// references block, and each `@Name` the block names as a link. None when
/// the text ends in no such block.
pub fn shown(text: &str) -> Option<(String, Vec<Link>)> {
    let start = text.rfind(REFERENCES)?;
    let shown = &text[..start];
    let mut links: Vec<Link> = Vec::new();
    for line in text[start + REFERENCES.len()..].lines() {
        let line = line.strip_prefix("- @")?;
        let link = if let Some((name, reference)) = line.split_once(": Muxscope agent") {
            reference
                .rsplit_once(", conversation_key ")
                .map(|(_, key)| (name, LinkKind::Agent, key.trim()))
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
            && !links.iter().any(|link| link.name == name)
        {
            links.push(Link {
                name: name.to_owned(),
                kind,
                id: id.to_owned(),
                link: link_to(kind, id),
                at: Vec::new(),
            });
        }
    }
    // A longer name wins where one name starts another.
    let mut order: Vec<usize> = (0..links.len()).collect();
    order.sort_by_key(|&index| std::cmp::Reverse(links[index].name.len()));
    let mut taken: Vec<(usize, usize)> = Vec::new();
    for index in order {
        let word = format!("@{}", links[index].name);
        for (at, _) in shown.match_indices(&word) {
            let end = at + word.len();
            if taken.iter().any(|&(s, e)| at < e && s < end) {
                continue;
            }
            taken.push((at, end));
            let utf16 = |byte: usize| shown[..byte].encode_utf16().count() as u32;
            links[index].at.push([utf16(at), utf16(end)]);
        }
    }
    links.retain(|link| !link.at.is_empty());
    Some((shown.to_owned(), links))
}

/// The link a mention opens: an agent's chat by the reference link to its
/// conversation (the first 32 hex digits of SHA-256 over its key), a task by
/// the app's route to it.
fn link_to(kind: LinkKind, id: &str) -> String {
    use sha2::Digest;
    match kind {
        LinkKind::Agent => {
            let digest = sha2::Sha256::digest(id.as_bytes());
            let hash: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
            format!("muxscope://conversation/{hash}")
        }
        LinkKind::Task => {
            let mut path = String::new();
            for byte in id.bytes() {
                if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                    path.push(byte as char);
                } else {
                    path.push_str(&format!("%{byte:02X}"));
                }
            }
            format!("muxscope://task/{path}")
        }
    }
}
