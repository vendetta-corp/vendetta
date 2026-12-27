//! What the end of a streaming reply means while it is still being typed, so nothing it shows
//! turns into something else a word later. An open fence is code to the parser already.

use std::borrow::Cow;

/// Before a mark that is not to be read as one yet; [`super::read`] leaves it out. No text has
/// one: Unicode keeps it for a program's own use.
pub(super) const GUARD: char = '\u{FDD0}';

/// What the parser takes for blank around a row; any other space is a cell's text.
pub(super) const BLANK: [char; 4] = [' ', '\t', '\x0b', '\x0c'];

/// Where a row's pipes part cells: the parser takes one after any backslash for text.
pub(super) fn pipes(row: &str) -> impl Iterator<Item = usize> {
    let bytes = row.as_bytes();
    let parts = |at: &usize| *at == 0 || bytes[at - 1] != b'\\';
    row.match_indices('|').map(|(at, _)| at).filter(parts)
}

/// Cells a table's row has, by its pipes.
pub(super) fn cells(row: &str) -> usize {
    let row = row.trim_matches(BLANK);
    let row = row.strip_prefix('|').unwrap_or(row);
    let last = pipes(row).last();
    pipes(row).count() + usize::from(last.is_none_or(|at| at + 1 < row.len()))
}

/// The whole divider row under `header`, where `line` is one or the start of one: a table shows as
/// one before its divider has a mark for every column. Without pipes around the table only the
/// text's `last` line may be unfinished; any other is taken as written.
pub(super) fn divider(header: &str, line: &str, last: bool) -> Option<String> {
    let line = line.trim();
    if !line.contains('-') || !line.chars().all(|c| "|-: ".contains(c)) || !header.contains('|') {
        return None;
    }
    let led = line.starts_with('|') && header.trim_start_matches(BLANK).starts_with('|');
    let columns = cells(header);
    if cells(line) == columns && line.split('|').all(|c| c.is_empty() || c.contains('-')) {
        return (line.contains('|') || line.len() > 2).then(|| line.to_owned());
    }
    (led || last && (line.contains('|') || line.len() > 2)).then(|| "|-".repeat(columns) + "|")
}

/// Whether a line under a paragraph is too short to make it a heading: the start of a list or a
/// rule still being typed, or the `--` before a signature.
pub(super) fn underline(line: &str) -> bool {
    matches!(line.trim(), "-" | "--" | "=" | "==")
}

/// A line with [`GUARD`] where bold ends or starts between a mark and a letter: `**Note:**text`.
/// By CommonMark alone a mark there is neither end nor start, and shows.
pub(super) fn bold(line: &str) -> Cow<'_, str> {
    if !line.contains("**") {
        return line.into();
    }
    let mark = |c: char| !c.is_alphanumeric() && !c.is_whitespace() && c != '*';
    let mut out = String::with_capacity(line.len() + 8);
    let mut last = 0;
    let mut open = false;
    for (at, stars) in line.match_indices("**") {
        let before = line[..at].chars().next_back();
        let after = line[at + stars.len()..].chars().next();
        let (inside, outside) = if open {
            (before, after)
        } else {
            (after, before)
        };
        if inside.is_some_and(mark) && outside.is_some_and(char::is_alphanumeric) {
            let inside = if open { at } else { at + stars.len() };
            out.push_str(&line[last..inside]);
            out.push(GUARD);
            last = inside;
        }
        open = !open;
    }
    out.push_str(&line[last..]);
    out.into()
}

/// Whether emphasis at `start..end` of the text is bold missing its last mark, `**bold*`: raw
/// until the mark is there. `inside` is where the text of what it is in starts, `typed` where
/// the whole text ends.
pub(super) fn half_closed(
    text: &str,
    start: usize,
    end: usize,
    inside: usize,
    typed: usize,
) -> bool {
    end >= typed && start > inside && text.as_bytes()[start - 1] == text.as_bytes()[start]
}

/// The text with an end for the picture its last line is still typing, whose address is then
/// [`GUARD`] alone: `![The page](/tmp/pa`. Only its description shows meanwhile.
pub(super) fn picture(text: &str) -> Option<String> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let start = text.rfind("![")?;
    let (before, rest) = (&text[..start], &text[start + 2..]);
    // After a word it is code, as `vec![1`, and so is what follows a lone backtick.
    let joined = before.ends_with(|c: char| c.is_alphanumeric() || c == '_');
    if joined || rest.contains('\n') || before.matches('`').count() % 2 == 1 {
        return None;
    }
    let label = match rest.split_once("](") {
        Some((label, address)) => {
            let whole = address.strip_prefix('<');
            let whole = whole.map(|address| address.strip_suffix('>').unwrap_or(address));
            let ends = |c: char| ")>".contains(c) || whole.is_none() && c.is_whitespace();
            let address = whole.unwrap_or(address);
            let begun = |scheme: &&str| scheme.starts_with(address) || address.starts_with(*scheme);
            let shown = ["/", "file:///", "http://", "https://"].iter().any(begun);
            if !shown || address.starts_with("//") || address.contains(ends) {
                return None;
            }
            label
        }
        None => rest.strip_suffix(']').unwrap_or(rest),
    };
    (!label.contains(']')).then(|| format!("{before}![{label}]({GUARD})"))
}
