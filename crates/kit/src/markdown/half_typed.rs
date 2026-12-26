//! What the end of a streaming reply means while it is still being typed, so nothing it shows
//! turns into something else a word later. An open fence is code to the parser already.

/// Before a mark that is not to be read as one yet; [`super::read`] leaves it out. No text has
/// one: Unicode keeps it for a program's own use.
pub(super) const GUARD: char = '\u{FDD0}';

/// Cells a table's row has, by its pipes.
pub(super) fn cells(row: &str) -> usize {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let mut escaped = false;
    let mut pipes = 0;
    let mut ends = false;
    for c in row.chars() {
        ends = c == '|' && !escaped;
        pipes += usize::from(ends);
        escaped = c == '\\' && !escaped;
    }
    pipes + usize::from(!ends)
}

/// The whole divider row under `header`, where `line` is one or the start of one: a table shows as
/// one before its divider has a mark for every column. Without pipes around the table only the
/// text's `last` line may be unfinished; any other is taken as written.
pub(super) fn divider(header: &str, line: &str, last: bool) -> Option<String> {
    let line = line.trim();
    if !line.contains('-') || !line.chars().all(|c| "|-: ".contains(c)) || !header.contains('|') {
        return None;
    }
    let led = line.starts_with('|') && header.trim_start().starts_with('|');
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
