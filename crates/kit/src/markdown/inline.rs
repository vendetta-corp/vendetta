//! Styled runs of text, the links they may open, and the web and email addresses written bare.
use super::half_typed::GUARD;
use super::read;
use serde::Serialize;

/// A stretch of text in one style. Raw HTML is text like any other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct TextRun {
    pub text: String,
    #[serde(skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub strike: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub code: bool,
    /// An image, by its description: clients link to it.
    #[serde(skip_serializing_if = "is_false")]
    pub image: bool,
    /// Where it leads: only what [`link_target`] lets through.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl TextRun {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub(super) fn same_style(&self, other: &Self) -> bool {
        (self.bold, self.italic, self.strike, self.code, self.image)
            == (
                other.bold,
                other.italic,
                other.strike,
                other.code,
                other.image,
            )
    }
}

/// The link a client may open, as written, or none: the one list of schemes for every client.
/// Text decides nothing else, so a scheme spelled with entities, spaces or control characters
/// is read as the browser would read it, or refused.
pub fn link_target(link: &str) -> Option<&str> {
    let link = link.trim_matches(' ');
    if link.chars().any(char::is_control) {
        return None;
    }
    let (scheme, rest) = link.split_once(':')?;
    let is = |name: &str| scheme.eq_ignore_ascii_case(name);
    let open = is("http") || is("https") || is("mailto") || is("file");
    let own = is("vendetta") && rest.strip_prefix("//").is_some_and(opens);
    (open && !rest.is_empty() || own).then_some(link)
}

/// The places of this app's own links that a message may open.
const OPENED: [&str; 16] = [
    "conversation",
    "topic",
    "root",
    "project",
    "tasks",
    "task",
    "schedules",
    "schedule",
    "settings",
    "bottom-bar",
    "history",
    "overview",
    "shortcuts",
    "p",
    "page",
    "photo",
];

/// Whether a link of this app's own, from its place on, opens a chat or a screen. Its links that
/// do something, for the lock screen and other apps to use, are no message's.
fn opens(place: &str) -> bool {
    let end = place.find(['/', '?', '#']).unwrap_or(place.len());
    OPENED.contains(&&place[..end])
}

/// One stretch of text whose lines are all inline Markdown: a thought, a choice's label.
#[cfg_attr(feature = "ffi", uniffi::export(name = "markdown_inline"))]
pub fn inline(text: &str) -> Vec<TextRun> {
    let mut out: Vec<TextRun> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if index > 0 {
            push(&mut out, TextRun::plain("\n"));
        }
        let marked = |b: u8| b"\\`*_~[<&@:".contains(&b);
        if !line.bytes().any(marked) && !line.contains("www.") {
            push(&mut out, TextRun::plain(line));
            continue;
        }
        for run in read::line(line) {
            push(&mut out, run);
        }
    }
    out
}

/// Whether a client may open the address a message's link has, by [`link_target`].
#[cfg_attr(feature = "ffi", uniffi::export(name = "message_link_opens"))]
pub fn link_opens(link: &str) -> bool {
    link_target(link).is_some()
}

/// Plain text with its bare web and email addresses as links.
#[cfg_attr(feature = "ffi", uniffi::export(name = "markdown_linked"))]
pub fn linked(text: &str) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut last = 0;
    let mut at = 0;
    while let Some(start) = address_start(text, at, text.len()) {
        match address(text, start, text.len(), false) {
            Some(found) => {
                push(&mut out, TextRun::plain(&text[last..start]));
                out.push(TextRun {
                    link: Some(found.link),
                    ..TextRun::plain(found.text)
                });
                last = found.end;
                at = last;
            }
            None => at = start + 1,
        }
    }
    push(&mut out, TextRun::plain(&text[last..]));
    emails(out)
}

/// Adds a run, to the one before where they look the same.
pub(super) fn push(out: &mut Vec<TextRun>, run: TextRun) {
    if run.text.is_empty() {
        return;
    }
    match out.last_mut() {
        Some(last) if last.link.is_none() && run.link.is_none() && last.same_style(&run) => {
            last.text.push_str(&run.text);
        }
        _ => out.push(run),
    }
}

/// A bare address found in a text.
pub(super) struct Address {
    /// Where it ends in the source.
    pub end: usize,
    pub text: String,
    pub link: String,
}

/// Where the next bare web address or `vendetta://` link may start in `text[from..to]`.
pub(super) fn address_start(text: &str, from: usize, to: usize) -> Option<usize> {
    let bytes = &text.as_bytes()[..to];
    let apart = |at: usize| {
        !text[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric())
    };
    for at in from..to {
        match bytes[at] {
            b':' if bytes[at..].starts_with(b"://") => {
                for scheme in ["https", "http", "vendetta"] {
                    let Some(start) = at.checked_sub(scheme.len()).filter(|&s| s >= from) else {
                        continue;
                    };
                    if bytes[start..at].eq_ignore_ascii_case(scheme.as_bytes()) && apart(start) {
                        return Some(start);
                    }
                }
            }
            b'w' if bytes[at..].starts_with(b"www.") && apart(at) => return Some(at),
            _ => {}
        }
    }
    None
}

/// The bare address starting at `start`, without the punctuation of the sentence around it.
/// `markdown`: its escapes are read, and a cell of a table ends it.
pub(super) fn address(text: &str, start: usize, to: usize, markdown: bool) -> Option<Address> {
    let source = &text[start..to];
    let named = !source.starts_with("www.");
    let head = if named {
        source.find("://")? + "://".len()
    } else {
        "www.".len()
    };
    let closes = |c: char| ".,;:!?'*_~\\(".contains(c) || c == GUARD;
    // Where only the end of the sentence may follow: after a place of the app's own that nothing
    // else is said of. Told before the end is looked for, as a text may have one every few letters.
    let mut closing = source.len();
    if source[..head].eq_ignore_ascii_case("vendetta://") {
        let rest = &source[head..];
        let place = rest.trim_start_matches(|c: char| c.is_ascii_lowercase() || c == '-');
        if !OPENED.contains(&&rest[..rest.len() - place.len()]) {
            return None;
        }
        if !place.starts_with(['/', '?', '#']) {
            closing = source.len() - place.len();
        }
    }
    let mut parens = 0usize;
    let mut end = source.len();
    let mut before = '\0';
    for (at, c) in source.char_indices().skip_while(|(at, _)| *at < head) {
        let stops = match c {
            '<' | '>' | '"' | '`' | '[' | ']' => true,
            '(' => {
                parens += 1;
                false
            }
            ')' if parens == 0 => true,
            ')' => {
                parens -= 1;
                false
            }
            '|' => markdown && before != '\\',
            _ => c.is_whitespace() || c.is_control(),
        };
        if stops {
            end = at;
            break;
        }
        if at >= closing && !closes(c) {
            return None;
        }
        before = c;
    }
    loop {
        let body = &source[..end];
        let last = body.chars().next_back()?;
        if last == ';'
            && markdown
            && let Some(at) = entity(body)
        {
            end = at;
        } else if closes(last) {
            end -= last.len_utf8();
        } else {
            break;
        }
        if end <= head {
            return None;
        }
    }
    let body = &source[head..end];
    if body.is_empty() || !named && !body.contains('.') {
        return None;
    }
    let shown = if markdown {
        unescaped(&source[..end])
    } else {
        source[..end].to_owned()
    };
    let link = if named {
        shown.clone()
    } else {
        format!("http://{shown}")
    };
    link_target(&link)?;
    Some(Address {
        end: start + end,
        text: shown,
        link,
    })
}

/// Where the entity a text ends with starts: `&amp;`.
fn entity(text: &str) -> Option<usize> {
    let name = text[..text.len() - 1]
        .bytes()
        .rev()
        .take(32)
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'#')
        .count();
    let at = (text.len() - 1 - name).checked_sub(1)?;
    (text.as_bytes()[at] == b'&').then_some(at)
}

/// An address without the backslashes and entities Markdown lets one be written with.
pub(super) fn unescaped(text: &str) -> String {
    if !text.contains(['\\', '&', GUARD]) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(next) if c == '\\' && next.is_ascii_punctuation() => out.extend(chars.next()),
            _ if c == GUARD => {}
            _ => out.push(c),
        }
    }
    out.replace("&amp;", "&")
}

/// Whether text is one bare address and nothing else, as agents often quote them in code.
pub(super) fn only_address(text: &str) -> bool {
    address_start(text, 0, text.len()) == Some(0)
        && !text.starts_with("www.")
        && address(text, 0, text.len(), false).is_some_and(|found| found.end == text.len())
}

/// The runs with the email addresses in their text as links.
pub(super) fn emails(runs: Vec<TextRun>) -> Vec<TextRun> {
    if !runs.iter().any(|run| run.text.contains('@')) {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len());
    for run in runs {
        if run.link.is_some() || run.code || run.image || !run.text.contains('@') {
            out.push(run);
            continue;
        }
        let text = run.text.as_str();
        let part = |text: &str, link: Option<String>| TextRun {
            link,
            text: text.to_owned(),
            ..run.clone_style()
        };
        let mut last = 0;
        for (at, _) in text.match_indices('@') {
            if at < last {
                continue;
            }
            let Some((start, end)) = email(text, last, at) else {
                continue;
            };
            if start > last {
                out.push(part(&text[last..start], None));
            }
            let address = &text[start..end];
            out.push(part(address, Some(format!("mailto:{address}"))));
            last = end;
        }
        if last < text.len() {
            out.push(part(&text[last..], None));
        }
    }
    out
}

impl TextRun {
    fn clone_style(&self) -> Self {
        Self {
            text: String::new(),
            link: None,
            ..*self
        }
    }
}

/// Whether text is one email address and nothing else.
pub(super) fn is_email(text: &str) -> bool {
    text.find('@')
        .and_then(|at| email(text, 0, at))
        .is_some_and(|found| found == (0, text.len()))
}

/// The email address around the `@` at `at`: `name@host.tld`, whole words only.
fn email(text: &str, from: usize, at: usize) -> Option<(usize, usize)> {
    let named = |c: char| c.is_ascii_alphanumeric() || "_.+-".contains(c);
    let hosted = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    let name = text[from..at]
        .chars()
        .rev()
        .take_while(|c| named(*c))
        .count();
    let start = at - name;
    // The name is ASCII, so its characters are its bytes.
    let before = text[..start].chars().next_back();
    let host = &text[at + 1..];
    let host = &host[..host.find(|c| !hosted(c)).unwrap_or(host.len())];
    let host = host.trim_end_matches(['.', '-', '_']);
    let end = at + 1 + host.len();
    let after = text[end..].chars().next();
    let (rest, top) = host.rsplit_once('.')?;
    let whole = name > 0
        && !before.is_some_and(char::is_alphanumeric)
        && !after.is_some_and(|c| c.is_alphanumeric() || c == '@')
        && rest.split('.').all(|label| !label.is_empty())
        && top.len() >= 2
        && top.bytes().all(|b| b.is_ascii_alphabetic());
    whole.then_some((start, end))
}
