//! What a reply sounds like read aloud: its prose only. Code, tables, quotes,
//! HTML, and tool lines are left out; links read as their text and bare
//! addresses as "link"; each heading, paragraph, and list item ends as a
//! sentence. The server's narration and both apps read it the same way.
use crate::text::trim_spaces;

pub fn speakable(markdown: &str) -> String {
    let markdown = markdown.replace('\u{2029}', "\n\n");
    let mut sentences: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    // Skipped until a blank line: quotes, tables, and HTML blocks.
    let mut skipping = false;
    let mut fence: Option<char> = None;
    let flush = |current: &mut Vec<&str>, sentences: &mut Vec<String>| {
        let joined = inline(&current.join(" "));
        current.clear();
        let text = joined.split_whitespace().collect::<Vec<_>>().join(" ");
        // Tool calls render as their own `⏺ Tool(…)` lines.
        if text.is_empty() || text.starts_with('⏺') {
            return;
        }
        let ends = text.ends_with(['.', '!', '?', ':', ';', '…']);
        sentences.push(if ends { text } else { format!("{text}.") });
    };
    for raw in markdown.split('\n') {
        let line = trim_spaces(raw);
        if let Some(marker) = fence {
            if line.chars().take(3).filter(|&c| c == marker).count() == 3 {
                fence = None;
            }
            continue;
        }
        if line.starts_with("```") || line.starts_with("~~~") {
            flush(&mut current, &mut sentences);
            fence = line.chars().next();
            continue;
        }
        if line.is_empty() {
            flush(&mut current, &mut sentences);
            skipping = false;
            continue;
        }
        if skipping {
            continue;
        }
        if line.starts_with('>') || line.starts_with('|') || is_html(line) {
            flush(&mut current, &mut sentences);
            skipping = true;
            continue;
        }
        if is_rule(line) || line.chars().all(|c| c == '=') {
            // A rule, or a setext underline ending the paragraph above it.
            flush(&mut current, &mut sentences);
            continue;
        }
        if let Some(rest) = heading(line) {
            flush(&mut current, &mut sentences);
            current.push(rest);
            flush(&mut current, &mut sentences);
            continue;
        }
        if let Some(rest) = item(line) {
            flush(&mut current, &mut sentences);
            current.push(rest);
            continue;
        }
        current.push(line);
    }
    flush(&mut current, &mut sentences);
    sentences.join(" ")
}

/// `([-*_])( *\1){2,}`: three or more of one mark, spaces between.
fn is_rule(line: &str) -> bool {
    let Some(mark) = line.chars().next().filter(|c| "-*_".contains(*c)) else {
        return false;
    };
    line.chars().all(|c| c == mark || c == ' ') && line.chars().filter(|&c| c == mark).count() >= 3
}

/// `^#{1,6}(?:\s+|$)`, then the text without a closing `\s+#+$`.
fn heading(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|&c| c == '#').count();
    let rest = &line[hashes..];
    if !(1..=6).contains(&hashes) || rest.chars().next().is_some_and(|c| !c.is_whitespace()) {
        return None;
    }
    let rest = rest.trim_start();
    let open = rest.trim_end_matches('#');
    if open.len() < rest.len() && open.ends_with(char::is_whitespace) {
        return Some(open.trim_end());
    }
    Some(rest)
}

/// `^(?:[-*+]|\d{1,9}[.)])\s+(?:\[[ xX]\]\s+)?`: the item's text after its marker.
fn item(line: &str) -> Option<&str> {
    let rest = if let Some(rest) = line.strip_prefix(['-', '*', '+']) {
        rest
    } else {
        let digits = line.chars().take_while(char::is_ascii_digit).count();
        if !(1..=9).contains(&digits) {
            return None;
        }
        line[digits..].strip_prefix(['.', ')'])?
    };
    let body = rest.trim_start();
    if body.len() == rest.len() {
        return None;
    }
    if let Some(after) = ["[ ]", "[x]", "[X]"]
        .iter()
        .find_map(|box_| body.strip_prefix(box_))
    {
        let text = after.trim_start();
        if text.len() < after.len() {
            return Some(text);
        }
    }
    Some(body)
}

/// `<!--`, or `^</?[A-Za-z][A-Za-z0-9-]*(?:[\s>/]|$)`.
fn is_html(line: &str) -> bool {
    if line.starts_with("<!--") {
        return true;
    }
    let Some(rest) = line.strip_prefix('<') else {
        return false;
    };
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return false;
    }
    let name = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .unwrap_or(rest.len());
    match rest[name..].chars().next() {
        None => true,
        Some(c) => c.is_whitespace() || c == '>' || c == '/',
    }
}

const HOLD_OPEN: char = '\u{E000}';
const HOLD_CLOSE: char = '\u{E001}';

/// A paragraph's words as they sound: markup gone, addresses as "link".
fn inline(text: &str) -> String {
    // Escaped characters are literal: hold them out of the markup below.
    let mut held: Vec<char> = Vec::new();
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && next.is_ascii_punctuation()
        {
            chars.next();
            out.push(HOLD_OPEN);
            out.push_str(&held.len().to_string());
            out.push(HOLD_CLOSE);
            held.push(next);
        } else {
            out.push(c);
        }
    }
    let mut text = links(&out);
    text = autolinks(&text);
    text = code_spans(&text);
    for marker in ["***", "**", "__", "~~"] {
        text = text.replace(marker, "");
    }
    text = stars(&text);
    text = underscores(&text);
    let text = text
        .split(' ')
        .map(|word| {
            if word.starts_with("http://") || word.starts_with("https://") {
                "link"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    restore(&text, &held)
}

fn restore(text: &str, held: &[char]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find(HOLD_OPEN) {
        out.push_str(&rest[..open]);
        let after = &rest[open + HOLD_OPEN.len_utf8()..];
        let digits = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        let index = after[..digits].parse::<usize>().ok();
        match (index, after[digits..].strip_prefix(HOLD_CLOSE)) {
            (Some(index), Some(tail)) if index < held.len() => {
                out.push(held[index]);
                rest = tail;
            }
            _ => {
                out.push(HOLD_OPEN);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `!?\[([^\]]*)\]\([^)]*\)` as its text.
fn links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        let start = rest
            .strip_prefix('!')
            .filter(|r| r.starts_with('['))
            .unwrap_or(rest);
        if let Some(inner) = start.strip_prefix('[')
            && let Some(close) = inner.find(']')
            && let Some(target) = inner[close + 1..].strip_prefix('(')
            && let Some(end) = target.find(')')
        {
            out.push_str(&inner[..close]);
            index = text.len() - target[end + 1..].len();
            continue;
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        index += c.len_utf8();
    }
    out
}

/// `<(https?:\/\/[^>\s]+)>` as the address.
fn autolinks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        if let Some(inner) = rest.strip_prefix('<')
            && let Some(address) = inner
                .strip_prefix("https://")
                .or_else(|| inner.strip_prefix("http://"))
        {
            let end = address
                .find(|c: char| c == '>' || c.is_whitespace())
                .unwrap_or(address.len());
            if end > 0 && address[end..].starts_with('>') {
                let length = inner.len() - address.len() + end;
                out.push_str(&inner[..length]);
                index += 1 + length + 1;
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        index += c.len_utf8();
    }
    out
}

/// ``` `+([^`]*)`+ ``` as its content.
fn code_spans(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'`' {
            let c = text[index..].chars().next().unwrap_or_default();
            out.push(c);
            index += c.len_utf8();
            continue;
        }
        let run = bytes[index..].iter().take_while(|&&b| b == b'`').count();
        let open = index + run;
        match text[open..].find('`') {
            Some(content) => {
                let close = open + content;
                let after = close + bytes[close..].iter().take_while(|&&b| b == b'`').count();
                out.push_str(&text[open..close]);
                index = after;
            }
            // No closing run: one less opening backtick closes it, empty.
            None if run >= 2 => index = open,
            None => {
                out.push('`');
                index += 1;
            }
        }
    }
    out
}

/// `\*(\S(?:[^*]*\S)?)\*` as its content.
fn stars(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '*'
            && let Some(end) = star_end(&chars, i)
        {
            out.extend(&chars[i + 1..end]);
            i = end + 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Where the closing `*` of a span opening at `open` is, as the regex finds it.
fn star_end(chars: &[char], open: usize) -> Option<usize> {
    let first = *chars.get(open + 1)?;
    if first.is_whitespace() {
        return None;
    }
    // The longest `[^*]*\S` first, its last character possibly a `*`.
    let next_star = chars[open + 2..]
        .iter()
        .position(|&c| c == '*')
        .map(|at| open + 2 + at);
    if let Some(star) = next_star {
        if chars.get(star + 1) == Some(&'*') {
            return Some(star + 1);
        }
        if star > open + 2 && !chars[star - 1].is_whitespace() {
            return Some(star);
        }
    }
    (chars.get(open + 2) == Some(&'*')).then_some(open + 2)
}

/// `(^|[^A-Za-z0-9_])_([^_]+)_(?![A-Za-z0-9])` without its underscores.
fn underscores(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        // The opening underscore: at the start, or after a non-word character.
        let open = if i == 0 && chars[0] == '_' {
            Some(0)
        } else if !word(chars[i]) && chars.get(i + 1) == Some(&'_') {
            Some(i + 1)
        } else {
            None
        };
        if let Some(open) = open
            && let Some(length) = chars[open + 1..].iter().position(|&c| c == '_')
            && length > 0
            && !chars
                .get(open + 1 + length + 1)
                .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            out.extend(&chars[i..open]);
            out.extend(&chars[open + 1..open + 1 + length]);
            i = open + 1 + length + 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}
