//! Which backslashes are marks. CommonMark takes one before any punctuation; here it goes only
//! where the character after it would be read as a mark, so `\d+\.\d+` and `C:\.config` stay.
use super::half_typed::GUARD;
use super::lines::content;

/// How far around a character its other half is looked for, in bytes.
const NEAR: usize = 500;

/// Whether the character at `at`, after a backslash, would be a mark without it. `cell`: it is in
/// a table.
pub(super) fn is_mark(text: &str, at: usize, cell: bool) -> bool {
    let Some(c) = text[at..].chars().next() else {
        return false;
    };
    // An escaped backslash: what it stands before decides.
    if c == '\\' {
        let next = text[at + 1..].chars().next();
        return next.is_some_and(|c| c.is_ascii_punctuation() && c != '\\')
            && is_mark(text, at + 1, cell);
    }
    let back = text[..at].strip_suffix('\\').unwrap_or(&text[..at]);
    let before = &back[back.ceil_char_boundary(back.len().saturating_sub(NEAR))..];
    let before = before.rfind("\n\n").map_or(before, |end| &before[end..]);
    let after = &text[at + c.len_utf8()..];
    let after = &after[..after.floor_char_boundary(NEAR)];
    let after = after.find("\n\n").map_or(after, |end| &after[..end]);
    let previous = before.chars().rev().find(|c| *c != GUARD);
    let next = after.chars().find(|c| *c != GUARD);
    let ends = |rest: &str| rest.is_empty() || rest.starts_with([' ', '\t', '\n']);
    match c {
        '*' | '_' => {
            let is = |c: Option<char>, test: fn(char) -> bool| c.is_some_and(test);
            let inside = is(previous, char::is_alphanumeric) && is(next, char::is_alphanumeric);
            // One with text after it opens, one with text before it closes: each needs the other.
            let beside = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace());
            let opened = || {
                before
                    .split(c)
                    .skip(1)
                    .any(|rest| beside(rest.chars().next().or(next)))
            };
            let closed = || {
                let mut parts = after
                    .split(c)
                    .map(|part| part.strip_suffix('\\').unwrap_or(part));
                let last = parts.next_back();
                last.is_some() && parts.any(|part| beside(part.chars().next_back().or(Some(c))))
            };
            !inside && (beside(next) && closed() || beside(previous) && opened())
        }
        '~' => previous == Some('~') || after.starts_with('~') || after.starts_with("\\~"),
        '`' => before.contains(c) || after.contains(c),
        '[' => after.contains("](") || after.contains("]["),
        ']' => next.is_some_and(|c| "([".contains(c)) && before.contains('['),
        '(' => previous == Some(']'),
        '!' => next == Some('['),
        '<' => after.split_once('>').is_some_and(|(address, _)| {
            address.contains([':', '@']) && !address.contains(char::is_whitespace)
        }),
        '&' => after
            .split_once(';')
            .is_some_and(|(name, _)| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#')),
        '|' => cell,
        '>' | '#' | '-' | '+' | '=' | '.' | ')' => {
            let line = before.rfind('\n').map_or(before, |end| &before[end + 1..]);
            let lead = line[content(line).0..].trim_start_matches(GUARD);
            let rest = after.trim_start_matches(c);
            match c {
                '>' => lead.is_empty(),
                '#' => lead.is_empty() && ends(rest),
                '-' | '=' => lead.is_empty() && (ends(after) || ends(rest)),
                '+' => lead.is_empty() && ends(after),
                _ => !lead.is_empty() && lead.bytes().all(|b| b.is_ascii_digit()) && ends(after),
            }
        }
        _ => false,
    }
}
