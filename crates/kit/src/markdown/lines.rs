//! A message's text made ready for the parser, in one pass over its lines: tool calls stand
//! alone, and where agents write looser Markdown than CommonMark reads, it is spelled out.
use super::half_typed::{self, GUARD};
use super::{Block, tool};
use crate::text::trim_spaces;
use std::collections::HashSet;

pub(super) enum Piece {
    Text(String),
    Tool(Block),
}

/// How labels are compared.
pub(super) fn folded(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// What a line that starts with `[` may be to the parser.
enum Bracket<'a> {
    /// Text, a link, a checkbox or a callout's name.
    Inline,
    /// A definition a link could use, by its label.
    Definition(&'a str),
    /// The like of one, that no link could or that has a title, which would show nowhere: text.
    Text,
}

impl<'a> Bracket<'a> {
    fn of(line: &'a str) -> Self {
        let mut escaped = false;
        let end = line[1..].find(|c| {
            let ends = c == ']' && !escaped;
            escaped = c == '\\' && !escaped;
            ends
        });
        // A label may go on on the next line.
        let Some(end) = end else {
            return Self::Text;
        };
        let Some(rest) = line[end + 2..].strip_prefix(':') else {
            return Self::Inline;
        };
        let rest = rest.trim();
        let (target, title) = rest.split_once([' ', '\t']).unwrap_or((rest, ""));
        let target = target
            .strip_prefix('<')
            .and_then(|target| target.strip_suffix('>'))
            .unwrap_or(target);
        if title.is_empty() && super::link_target(target).is_some() {
            Self::Definition(&line[1..end + 1])
        } else {
            Self::Text
        }
    }
}

/// Columns a line's content may be moved to: nobody writes past it, and a hostile text must not
/// have every line made longer.
const FARTHEST: usize = 64;

/// Underscores in one paragraph that may be emphasis; the parser tries each against every mark
/// before it, so any more are only underscores.
const UNDERSCORES: usize = 1_000;

fn only_underscores(line: &str) -> String {
    line.replace('_', &format!("{GUARD}_{GUARD}"))
}

/// A line that is inline Markdown whatever it starts with, after `lead`.
pub(super) fn single(lead: char, line: &str) -> String {
    if line.bytes().filter(|b| *b == b'_').count() > UNDERSCORES {
        return format!("{lead}{}", only_underscores(line));
    }
    format!("{lead}{}", half_typed::bold(line))
}

/// A code block's opening fence.
pub(super) struct Fence {
    mark: char,
    length: usize,
    /// It opened in a quote, and ends with it.
    quoted: bool,
}

impl Fence {
    /// The fence a line opens, whatever list item or quote it is in.
    pub(super) fn opens(line: &str) -> Option<Self> {
        let (at, quoted) = content(line);
        let line = &line[at..];
        let mark = line.chars().next().filter(|c| "`~".contains(*c))?;
        let length = line.chars().take_while(|c| *c == mark).count();
        (length >= 3 && !(mark == '`' && line[length..].contains('`'))).then_some(Self {
            mark,
            length,
            quoted,
        })
    }

    pub(super) fn closes(&self, line: &str) -> bool {
        let line = line.trim();
        let line = if self.quoted {
            line.trim_start_matches(['>', ' ', '\t'])
        } else {
            line
        };
        line.len() >= self.length && line.chars().all(|c| c == self.mark)
    }

    /// The line is out of the quote the code was in.
    fn left(&self, line: &str) -> bool {
        self.quoted && !line.trim_start().starts_with('>')
    }
}

/// Where a line's text starts after the quotes and list markers it opens, and whether a quote is
/// among them.
pub(super) fn content(line: &str) -> (usize, bool) {
    let mut at = 0;
    let mut quoted = false;
    for _ in 0..super::read::DEEPEST {
        at += line[at..].len() - line[at..].trim_start_matches([' ', '\t']).len();
        let rest = &line[at..];
        if rest.starts_with('>') {
            quoted = true;
            at += 1;
        } else if let Some(marker) = marker(rest) {
            at += marker;
        } else {
            break;
        }
    }
    (at, quoted)
}

/// The length of a list marker and one space after it: `- `, `12. `.
fn marker(line: &str) -> Option<usize> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &line.as_bytes()[digits..];
    let marks: &[u8] = if digits > 0 { b".)" } else { b"-*+" };
    let is = digits <= 9
        && rest.first().is_some_and(|b| marks.contains(b))
        && rest.get(1).is_none_or(|b| b" \t".contains(b));
    is.then_some((digits + 2).min(line.len()))
}

/// Whether text after [`content`]'s markers still opens lists or quotes, and is no rule.
fn deeper(rest: &str) -> bool {
    let rest = rest.trim_start();
    let mut marks = rest.chars().filter(|c| *c != ' ');
    let first = marks.next();
    (rest.starts_with('>') || marker(rest).is_some()) && !marks.all(|c| Some(c) == first)
}

/// A table's row with no more cells than its columns: what a pipe too many cuts off stays in
/// the last.
fn fitted(row: &str, columns: usize) -> std::borrow::Cow<'_, str> {
    let (marks, cells) = unquoted(row);
    let ends = row.trim_end_matches(half_typed::BLANK).len();
    // The parser takes a lone pipe, a row just begun, for text.
    if cells.trim_end_matches(half_typed::BLANK) == "|" {
        return format!("{} |", &row[..ends]).into();
    }
    if half_typed::cells(cells) <= columns {
        return row.into();
    }
    let mut out = String::with_capacity(row.len() + 8);
    let mut last = 0;
    let parts = half_typed::pipes(row).filter(|at| *at != marks.len() && at + 1 != ends);
    for at in parts.skip(columns - 1) {
        out.push_str(&row[last..at]);
        out.push('\\');
        last = at;
    }
    out.push_str(&row[last..]);
    out.into()
}

/// A line's indent in columns, and its length in bytes.
fn indent(line: &str) -> (usize, usize) {
    let mut columns = 0;
    for (at, b) in line.bytes().enumerate() {
        match b {
            b' ' => columns += 1,
            b'\t' => columns += 4 - columns % 4,
            _ => return (columns, at),
        }
    }
    (columns, line.len())
}

/// What a line starts with: its quote marks, and the blank after them.
struct Lead {
    quotes: usize,
    /// Where the last quote mark ends, and the line's text starts.
    quoted: usize,
    body: usize,
    /// The columns between the two, less the one a quote mark takes with it.
    columns: usize,
}

impl Lead {
    /// Up to `within` quote marks are any; more are text.
    fn of(line: &str, within: usize) -> Self {
        let (mut quotes, mut quoted, mut column, mut from) = (0, 0, 0usize, 0);
        let mut body = line.len();
        for (at, b) in line.bytes().enumerate() {
            match b {
                b' ' => column += 1,
                b'\t' => column += 4 - column % 4,
                b'>' if quotes < within => {
                    quotes += 1;
                    quoted = at + 1;
                    column += 1;
                    from = column + 1;
                }
                _ => {
                    body = at;
                    break;
                }
            }
        }
        let columns = column.saturating_sub(from);
        Self {
            quotes,
            quoted,
            body,
            columns,
        }
    }
}

/// The quote marks and spaces a line starts with, and the rest.
fn unquoted(line: &str) -> (&str, &str) {
    line.split_at(line.len() - line.trim_start_matches(['>', ' ', '\t']).len())
}

#[derive(Default)]
struct Lines {
    out: Vec<Piece>,
    text: String,
    /// An open code block, and the column its fence stands at.
    fence: Option<(Fence, usize)>,
    /// In a list: the column its last outermost item's text starts at, and how much farther its
    /// nested lines go to be in it (`1. a`, then `  - b`), once one is seen.
    list: Option<(usize, Option<usize>)>,
    /// How much of an indent the whole list stands at is taken off: at four columns it would be code.
    outdent: usize,
    /// How many quotes the line before is in, and in them the columns that the text of its list
    /// items starts at.
    quotes: usize,
    items: Vec<usize>,
    /// A fence was too far in: lines from this column on are moved this much towards the edge.
    moved: Option<(usize, usize)>,
    /// In a table: whether its rows start with a pipe, and its columns.
    table: Option<(bool, usize)>,
    /// Labels of the link definitions in the text; the line before is one.
    defined: HashSet<String>,
    after_defined: bool,
    /// Underscores in the paragraph so far.
    underscores: usize,
    /// The line before has text; it is a quote's.
    after_text: bool,
    after_quote: bool,
}

impl Lines {
    fn push(&mut self, line: &str) {
        self.text.push_str(line);
        self.text.push('\n');
    }

    fn spaces(&mut self, count: usize) {
        self.text.extend(std::iter::repeat_n(' ', count));
    }

    /// Ends what the line before is in, keeping to the quote both are in.
    fn part(&mut self, quote: &str) {
        if self.after_text {
            self.push(quote.trim_end());
        }
        self.after_text = false;
    }

    fn flush(&mut self) {
        let text = std::mem::take(&mut self.text);
        self.defined.clear();
        if !text.trim().is_empty() {
            self.out.push(Piece::Text(text));
        }
    }

    /// The line with its indent changed to where its list needs it.
    fn placed(&mut self, line: &str) -> String {
        let (columns, bytes) = indent(line);
        let body = &line[bytes..];
        if self.list.is_none() && (4..=FARTHEST).contains(&columns) {
            let list = !self.after_text && marker(body).is_some_and(|at| at < body.len());
            if list || Fence::opens(body).is_some() {
                self.outdent = columns;
            }
        }
        // Lists nested past any use go no deeper.
        let deep = columns > FARTHEST && marker(body).is_some();
        let columns = if deep { FARTHEST } else { columns };
        let columns = columns.saturating_sub(self.outdent);
        let mut pad = 0;
        if let Some((text, nested)) = &mut self.list
            && columns >= 2
        {
            pad = *nested.get_or_insert(text.saturating_sub(columns));
        }
        if pad == 0 && self.outdent == 0 && !deep {
            return line.to_owned();
        }
        format!("{}{body}", " ".repeat(columns + pad))
    }

    /// The line, moved with a fence that stands too far in to be one in its item or quote, as
    /// agents indent it under its text; the outermost list's own indent is [`Self::placed`]'s.
    fn set_in(&mut self, line: String, code: bool) -> String {
        let within = if code { self.quotes } else { usize::MAX };
        let lead = Lead::of(&line, within);
        let body = &line[lead.body..];
        if body.is_empty() {
            return line;
        }
        if !code {
            if lead.quotes != self.quotes {
                self.quotes = lead.quotes;
                self.items.clear();
                self.moved = None;
            }
            while self
                .items
                .last()
                .is_some_and(|column| *column > lead.columns)
            {
                self.items.pop();
            }
            if self.moved.is_some_and(|(from, _)| lead.columns < from) {
                self.moved = None;
            }
        }
        let base = self.items.last().copied().unwrap_or(0);
        let inner = lead.quotes > 0 || !self.items.is_empty();
        if !code
            && inner
            && self.moved.is_none()
            && lead.columns >= base + 4
            && body.starts_with(['`', '~'])
            && Fence::opens(body).is_some()
        {
            self.moved = Some((lead.columns, lead.columns - base));
        }
        let by = self.moved.map_or(0, |(_, by)| by);
        let columns = lead.columns.saturating_sub(by).max(base.min(lead.columns));
        if !code {
            self.opened(body, columns);
        }
        if by == 0 {
            return line;
        }
        let gap = usize::from(lead.quotes > 0);
        format!(
            "{}{}{body}",
            &line[..lead.quoted],
            " ".repeat(gap + columns)
        )
    }

    /// Keeps the columns that the text of the list items a line opens starts at.
    fn opened(&mut self, mut body: &str, mut column: usize) {
        if body.chars().all(|c| "-*_ \t".contains(c)) {
            return;
        }
        while let Some(length) = marker(body).filter(|_| self.items.len() < super::read::DEEPEST) {
            let rest = body[length..].trim_start_matches(' ');
            let gap = body.len() - length - rest.len();
            let gap = if gap < 4 { gap } else { 0 };
            column += length + gap;
            self.items.push(column);
            body = &body[length + gap..];
        }
    }

    /// One line, and the one after it; whether that one is taken too, as a table's divider.
    fn line(&mut self, raw: &str, next: Option<&str>, after: bool) -> bool {
        if let Some((fence, column)) = self.fence.take() {
            if !fence.left(raw) {
                let closes = fence.closes(raw);
                let line = self.placed(raw);
                let line = self.set_in(line, true);
                // Code nearer the edge than its fence would end the list item it is in.
                let (columns, bytes) = indent(&line);
                if columns < column && column <= FARTHEST && bytes < line.len() && !fence.quoted {
                    self.spaces(column);
                    self.push(&line[bytes..]);
                } else {
                    self.push(&line);
                }
                if !closes {
                    self.fence = Some((fence, column));
                }
                self.after_text = !closes;
                return false;
            }
            self.part("");
        }
        let trimmed = trim_spaces(raw);
        if let Some(call) = tool(trimmed) {
            self.flush();
            *self = Self {
                out: std::mem::take(&mut self.out),
                ..Self::default()
            };
            self.out.push(Piece::Tool(call));
            return false;
        }
        if trimmed.is_empty() {
            self.push("");
            self.table = None;
            self.after_text = false;
            self.after_quote = false;
            return false;
        }
        if !raw.starts_with([' ', '\t']) {
            self.outdent = 0;
        }
        let line = self.placed(raw);
        let line = self.set_in(line, false);
        let (columns, bytes) = indent(&line);
        let body = &line[bytes..];
        let item = marker(body);
        // The next item of a list, or a paragraph's next line that may yet become one.
        let next_item = item.is_some() && self.list.is_some() && columns < 2;
        let typing = self.after_text && !next_item && half_typed::underline(unquoted(&line).1);
        let item = item.filter(|_| !typing);
        if columns < 2 {
            if let Some(at) = item {
                let gap = body[at..].len() - body[at..].trim_start_matches(' ').len();
                self.list = Some((columns + at + if gap < 4 { gap } else { 0 }, None));
                self.table = None;
            } else if self.list.take().is_some() {
                // A line back at the edge is not the item's.
                self.part("");
            }
        }
        let quote = body.starts_with('>');
        if self.after_quote && !quote {
            self.part("");
        }
        self.after_quote = quote;

        let (marks, rest) = unquoted(&line);
        if self
            .table
            .is_some_and(|(led, _)| led && !rest.starts_with('|'))
        {
            self.table = None;
            self.part(marks);
        }
        let (at, _) = content(&line);
        let whole = if self.table.is_none() && next.is_some() {
            let next = next.unwrap_or_default();
            half_typed::divider(&line[at..], unquoted(next).1, !after)
        } else {
            None
        };
        if whole.is_some() && item.is_none() {
            self.part(marks);
        }
        // A list may start at any number right under text; the line put between is no blank line.
        let numbered = marker(rest).is_some() && rest.starts_with(|c: char| c.is_ascii_digit());
        if numbered && self.after_text && !next_item && self.table.is_none() {
            self.text.push_str(marks.trim_end());
            self.push("\t");
        }
        // One this far in is the text above going on, but for a list's.
        let fence = Fence::opens(&line).filter(|_| self.list.is_some() || indent(&line).0 < 4);
        // HTML is text, and Markdown in it is Markdown: no line starts a block of it.
        let html = line[at..].strip_prefix('<').is_some_and(|rest| {
            rest.starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c))
        });
        let bracket = if fence.is_none() && line[at..].starts_with('[') {
            Bracket::of(&line[at..])
        } else {
            Bracket::Inline
        };
        let mut plain = html;
        let defines = match bracket {
            Bracket::Inline => false,
            Bracket::Text => {
                plain = true;
                false
            }
            Bracket::Definition(label) => {
                let label = folded(label);
                // Of two the parser takes the first, and would drop the other.
                plain = !self.defined.insert(label);
                !plain
            }
        };
        // It is no title for the definition before it.
        plain |= self.after_defined && line[at..].starts_with(['"', '\'', '(']);
        self.after_defined = defines;
        let guarded = if typing {
            line.len() - rest.len()
        } else if plain || deeper(&line[at..]) {
            at
        } else {
            0
        };
        let row = self.table.map(|(_, columns)| fitted(&line, columns));
        let line = row.as_deref().unwrap_or(&line);
        if guarded > 0 || plain || typing {
            self.text.push_str(&line[..guarded]);
            self.text.push(GUARD);
        }
        if item.is_some() || !self.after_text || self.table.is_some() {
            self.underscores = 0;
        }
        self.underscores += line.bytes().filter(|b| *b == b'_').count();
        if self.underscores > UNDERSCORES && fence.is_none() {
            self.push(&only_underscores(&line[guarded..]));
        } else if fence.is_none() {
            self.push(&half_typed::bold(&line[guarded..]));
        } else {
            self.push(&line[guarded..]);
        }
        self.after_text = true;
        if let Some(fence) = fence {
            self.fence = Some((fence, line[..at].chars().count()));
            return false;
        }
        let Some(whole) = whole else {
            return false;
        };
        self.table = Some((line[at..].starts_with('|'), half_typed::cells(&whole)));
        // The divider stands where its header does, in its item or quote.
        let lead: String = line[..at]
            .chars()
            .map(|c| if ">\t".contains(c) { c } else { ' ' })
            .collect();
        self.text.push_str(&lead);
        self.push(&whole);
        true
    }
}

/// The text cut at its tool-call lines, each stretch between them ready for the parser.
pub(super) fn pieces(text: &str) -> Vec<Piece> {
    let mut lines = Lines::default();
    lines.text.reserve(text.len() + 64);
    let mut rest = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .peekable();
    while let Some(line) = rest.next() {
        let mut ahead = rest.clone();
        let next = ahead.next();
        if lines.line(line, next, ahead.next().is_some()) {
            rest.next();
        }
    }
    lines.flush();
    lines.out
}
