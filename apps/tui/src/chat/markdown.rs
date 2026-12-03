//! Agent Markdown for a terminal: the kit's blocks (`markdown::blocks`)
//! drawn as lines of a given width, with inline bold, italic, code,
//! strikethrough, and links. Links show their text underlined and a web
//! URL dimmed after it; their spans carry which link they are (`links`) for
//! the transcript to make them OSC 8 hyperlinks where they land.
use crate::dialog::{BLUE, MUTED, PEACH};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::cell::RefCell;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use vendetta_kit::markdown::{self, Block, BlockItem};

/// Box borders, rules, quote bars, and tool calls.
pub(crate) fn dim() -> Style {
    Style::default().fg(MUTED)
}

/// Code boxes' and tables' borders: quieter than dim text.
pub(crate) fn rule() -> Style {
    Style::default().fg(RULE)
}

/// Italic added to `style` where the terminal draws it: a `screen` terminal,
/// as tmux's default names itself, has none, and tmux draws it reversed.
pub(crate) fn emphasis(style: Style) -> Style {
    static ITALICS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let italics = *ITALICS.get_or_init(|| italics(std::env::var("TERM").ok().as_deref()));
    if italics {
        style.add_modifier(Modifier::ITALIC)
    } else {
        style
    }
}

/// Whether a terminal named `term` draws italic.
fn italics(term: Option<&str>) -> bool {
    !term.is_some_and(|term| term.starts_with("screen"))
}

/// A quote's text: muted where it names no colour of its own.
fn quoted(style: Style) -> Style {
    if style.fg.is_none() {
        style.fg(MUTED)
    } else {
        style
    }
}

const RULE: ratatui::style::Color = ratatui::style::Color::Rgb(88, 91, 112);

// MARK: Links

thread_local! {
    /// The web links styled since `take_links`, by id.
    static LINKS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `style` marked as the link to `url`: its id in the underline colour, which
/// nothing else in the chat sets, for `link_of` to read off once the line is
/// placed.
fn link_style(style: Style, url: &str) -> Style {
    let id = LINKS.with(|links| {
        let mut links = links.borrow_mut();
        match links.iter().position(|known| known == url) {
            Some(id) => Some(id),
            None if links.len() < 1 << 16 => {
                links.push(url.to_owned());
                Some(links.len() - 1)
            }
            None => None,
        }
    });
    match id {
        Some(id) => style.underline_color(Color::Rgb(0, (id >> 8) as u8, id as u8)),
        None => style,
    }
}

/// The link a span's style marks, and the style without the mark.
pub(crate) fn link_of(style: Style) -> Option<(usize, Style)> {
    match style.underline_color {
        Some(Color::Rgb(0, high, low)) => {
            let mut plain = style;
            plain.underline_color = None;
            Some(((usize::from(high) << 8) | usize::from(low), plain))
        }
        _ => None,
    }
}

/// The links marked since the last call, by id, forgotten here.
pub(crate) fn take_links() -> Vec<String> {
    LINKS.with(|links| std::mem::take(&mut *links.borrow_mut()))
}

/// The web links `text` draws, in order, once each.
pub(crate) fn web_links(text: &str) -> Vec<String> {
    let held = take_links();
    markdown_lines(text, 400);
    let found = take_links();
    LINKS.with(|links| *links.borrow_mut() = held);
    found
}

/// A bare web address at the start of `rest`: how many bytes it runs,
/// without the punctuation that ends a sentence around it.
fn bare_url(rest: &str) -> Option<usize> {
    if !is_web(rest) {
        return None;
    }
    let mut end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`'))
        .unwrap_or(rest.len());
    loop {
        let body = &rest[..end];
        let last = body.chars().next_back()?;
        let unbalanced = last == ')' && body.matches('(').count() < body.matches(')').count();
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_') || unbalanced {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    (end > "https://".len()).then_some(end)
}

fn code_style() -> Style {
    Style::default().fg(PEACH)
}

/// `text` as lines at most `width` columns wide.
pub(crate) fn markdown_lines(text: &str, width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width).max(8);
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut previous: Option<&Block> = None;
    let blocks = markdown::blocks(text);
    for block in &blocks {
        // Tool calls in a row stay together, as a terminal shows them.
        let joined = matches!(
            (previous, block),
            (Some(Block::Tool { .. }), Block::Tool { .. })
        );
        if previous.is_some() && !joined {
            out.push(Line::default());
        }
        out.extend(block_lines(block, width));
        previous = Some(block);
    }
    out
}

fn block_lines(block: &Block, width: usize) -> Vec<Line<'static>> {
    match block {
        Block::Heading { level, text } => {
            let style = match level {
                1 => Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                2 => Style::default().add_modifier(Modifier::BOLD),
                _ => emphasis(Style::default().add_modifier(Modifier::BOLD)),
            };
            wrap(&inline(text, style), width, Vec::new(), Vec::new())
        }
        Block::Paragraph { text } => paragraph(text, Style::default(), width, &[], &[]),
        Block::Code { language, text } => code(language.as_deref(), text, width),
        Block::Quote { text } => {
            let bar = || vec![Span::styled("▎ ", dim())];
            markdown_lines(text, (width - 2) as u16)
                .into_iter()
                .map(|line| {
                    let mut spans = bar();
                    spans.extend(line.spans.into_iter().map(|span| {
                        let style = quoted(span.style);
                        span.style(style)
                    }));
                    Line::from(spans)
                })
                .collect()
        }
        Block::List { items } => items
            .iter()
            .flat_map(|item| list_item(item, width))
            .collect(),
        Block::Table { header, rows } => table(header, rows, width),
        Block::Rule => vec![Line::styled("─".repeat(width), dim())],
        Block::Tool { name, detail } => {
            let text = format!("⏺ {}", markdown::tool_text(name, detail.as_deref()));
            wrap(
                &[Span::styled(text, dim())],
                width,
                Vec::new(),
                vec![Span::raw("  ")],
            )
        }
    }
}

/// Text whose lines break where it breaks, each wrapped, the first after
/// `first` and the rest after `rest`.
pub(crate) fn paragraph(
    text: &str,
    style: Style,
    width: usize,
    first: &[Span<'static>],
    rest: &[Span<'static>],
) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for (index, line) in text.split('\n').enumerate() {
        let lead = if index == 0 { first } else { rest };
        out.extend(wrap(
            &inline(line, style),
            width,
            lead.to_vec(),
            rest.to_vec(),
        ));
    }
    out
}

fn list_item(item: &BlockItem, width: usize) -> Vec<Line<'static>> {
    let indent = " ".repeat(item.depth as usize * 2);
    let marker = match item.checked {
        Some(true) => "☑".to_owned(),
        Some(false) => "☐".to_owned(),
        None => item.marker.clone(),
    };
    let marker_style = if item.marker == "•" {
        dim()
    } else {
        Style::default()
    };
    let hang = " ".repeat(indent.width() + marker.width() + 1);
    let first = vec![
        Span::raw(indent),
        Span::styled(marker, marker_style),
        Span::raw(" "),
    ];
    let style = if item.checked == Some(true) {
        dim()
    } else {
        Style::default()
    };
    paragraph(&item.text, style, width, &first, &[Span::raw(hang)])
}

fn code(language: Option<&str>, text: &str, width: usize) -> Vec<Line<'static>> {
    let inner = width.saturating_sub(4).max(1);
    let label = language.map(|l| format!(" {l} ")).unwrap_or_default();
    let label = clip(&label, width.saturating_sub(4));
    let mut out = vec![Line::from(vec![
        Span::styled("╭─", rule()),
        Span::styled(label.clone(), rule()),
        Span::styled(
            format!("{}╮", "─".repeat(width.saturating_sub(3 + label.width()))),
            rule(),
        ),
    ])];
    for line in text.replace('\t', "    ").split('\n') {
        for (at, piece) in hard_wrap(line, inner).into_iter().enumerate() {
            let pad = inner.saturating_sub(piece.width());
            // A line too long for the box goes on under a mark, so it never
            // reads as a line of its own.
            let lead = if at == 0 {
                Span::styled("│ ", rule())
            } else {
                Span::styled("│↪", rule())
            };
            out.push(Line::from(vec![
                lead,
                Span::styled(piece, code_style()),
                Span::raw(" ".repeat(pad)),
                Span::styled(" │", rule()),
            ]));
        }
    }
    out.push(Line::styled(
        format!("╰{}╯", "─".repeat(width.saturating_sub(2))),
        rule(),
    ));
    out
}

/// Columns' widths: each as wide as its widest cell, the widest given up
/// first until they fit; none when not even three columns each fit.
fn column_widths(natural: &[usize], available: usize) -> Option<Vec<usize>> {
    const NARROWEST: usize = 3;
    if available < natural.len() * NARROWEST {
        return None;
    }
    let mut widths: Vec<usize> = natural.iter().map(|w| (*w).max(1)).collect();
    while widths.iter().sum::<usize>() > available {
        let (at, widest) = widths
            .iter()
            .enumerate()
            .max_by_key(|(at, w)| (**w, usize::MAX - at))
            .map(|(at, w)| (at, *w))?;
        if widest <= NARROWEST {
            return None;
        }
        widths[at] -= 1;
    }
    Some(widths)
}

fn table(header: &[String], rows: &[Vec<String>], width: usize) -> Vec<Line<'static>> {
    let columns = header
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if columns == 0 {
        return Vec::new();
    }
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let cell = |row: &[String], at: usize, style: Style| {
        inline(row.get(at).map_or("", String::as_str), style)
    };
    let mut natural = vec![0; columns];
    for (row, style) in
        std::iter::once((header, bold)).chain(rows.iter().map(|r| (r.as_slice(), Style::default())))
    {
        for (at, width) in natural.iter_mut().enumerate() {
            *width = (*width).max(spans_width(&cell(row, at, style)));
        }
    }
    let Some(widths) = column_widths(&natural, width.saturating_sub(3 * columns + 1)) else {
        return stacked(header, rows, width);
    };
    let border = |left: &str, middle: &str, right: &str| {
        let parts: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
        Line::styled(format!("{left}{}{right}", parts.join(middle)), rule())
    };
    let draw_row = |row: &[String], style: Style| {
        let cells: Vec<Vec<Line<'static>>> = (0..columns)
            .map(|at| wrap(&cell(row, at, style), widths[at], Vec::new(), Vec::new()))
            .collect();
        let height = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
        (0..height)
            .map(|index| {
                let mut spans = vec![Span::styled("│", rule())];
                for (at, lines) in cells.iter().enumerate() {
                    spans.push(Span::raw(" "));
                    let used = match lines.get(index) {
                        Some(line) => {
                            spans.extend(line.spans.iter().cloned());
                            line.width()
                        }
                        None => 0,
                    };
                    spans.push(Span::raw(" ".repeat(widths[at].saturating_sub(used) + 1)));
                    spans.push(Span::styled("│", rule()));
                }
                Line::from(spans)
            })
            .collect::<Vec<_>>()
    };
    let mut out = vec![border("┌", "┬", "┐")];
    out.extend(draw_row(header, bold));
    out.push(border("├", "┼", "┤"));
    for row in rows {
        out.extend(draw_row(row, Style::default()));
    }
    out.push(border("└", "┴", "┘"));
    out
}

/// A table too wide for its columns: each row as its header's names and
/// values, one per line, rows apart.
fn stacked(header: &[String], rows: &[Vec<String>], width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push(Line::styled("─".repeat(width.min(8)), dim()));
        }
        for (at, value) in row.iter().enumerate() {
            let name = header.get(at).map_or("", String::as_str);
            let mut spans = inline(name, Style::default().add_modifier(Modifier::BOLD));
            spans.push(Span::raw(": "));
            spans.extend(inline(value, Style::default()));
            out.extend(wrap(&spans, width, Vec::new(), vec![Span::raw("  ")]));
        }
    }
    out
}

// MARK: Inline

#[derive(Clone, Copy, Default)]
struct Marks {
    bold: bool,
    italic: bool,
    strike: bool,
}

impl Marks {
    fn style(self, base: Style) -> Style {
        let mut style = base;
        if self.bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        if self.italic {
            style = emphasis(style);
        }
        if self.strike {
            style = style.add_modifier(Modifier::CROSSED_OUT);
        }
        style
    }
}

struct Inline {
    spans: Vec<Span<'static>>,
    text: String,
    marks: Marks,
    base: Style,
}

impl Inline {
    fn flush(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.spans
                .push(Span::styled(text, self.marks.style(self.base)));
        }
    }

    fn push(&mut self, text: impl Into<String>, style: Style) {
        self.flush();
        self.spans.push(Span::styled(text.into(), style));
    }
}

/// A link's target after `[label]` at `rest`, `(target)`, with how many bytes it took.
fn link_target(rest: &str) -> Option<(&str, usize)> {
    let body = rest.strip_prefix('(')?;
    let end = body.find(')')?;
    let target = &body[..end];
    (!target.is_empty() && !target.contains(char::is_whitespace)).then_some((target, end + 2))
}

/// The closing `]` of a label starting after `[`, nesting allowed.
fn label_end(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (at, c) in text.char_indices() {
        match c {
            '[' => depth += 1,
            ']' if depth == 0 => return Some(at),
            ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn is_web(target: &str) -> bool {
    target.starts_with("http://") || target.starts_with("https://")
}

/// One line of Markdown as styled spans over `base`.
pub(crate) fn inline(text: &str, base: Style) -> Vec<Span<'static>> {
    let mut out = Inline {
        spans: Vec::new(),
        text: String::new(),
        marks: Marks::default(),
        base,
    };
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let c = rest.chars().next().unwrap_or(' ');
        let before = text[..at].chars().next_back();
        // An escaped mark is itself.
        if c == '\\'
            && let Some(next) = rest[1..].chars().next()
            && next.is_ascii_punctuation()
        {
            out.text.push(next);
            at += 1 + next.len_utf8();
            continue;
        }
        if c == '`' {
            let ticks = rest.chars().take_while(|&t| t == '`').count();
            let fence = &rest[..ticks];
            if let Some(end) = rest[ticks..].find(fence) {
                let body = rest[ticks..ticks + end].trim_matches(' ');
                out.push(body.to_owned(), code_style());
                at += ticks * 2 + end;
                continue;
            }
        }
        if rest.starts_with("![")
            && let Some(end) = label_end(&rest[2..])
            && let Some((_, taken)) = link_target(&rest[2 + end + 1..])
        {
            let alt = &rest[2..2 + end];
            out.push(
                format!("🖼 {}", if alt.is_empty() { "image" } else { alt }),
                dim(),
            );
            at += 2 + end + 1 + taken;
            continue;
        }
        if c == '['
            && let Some(end) = label_end(&rest[1..])
            && let Some((target, taken)) = link_target(&rest[1 + end + 1..])
        {
            out.flush();
            let label = &rest[1..1 + end];
            let style = out
                .marks
                .style(base)
                .fg(BLUE)
                .add_modifier(Modifier::UNDERLINED);
            if is_web(target) {
                let style = link_style(style, target);
                out.spans.extend(inline(label, style));
                if label != target && strip_scheme(target) != label {
                    out.push(format!(" ({target})"), link_style(dim(), target));
                }
            } else {
                out.spans.extend(inline(label, style));
            }
            at += 1 + end + 1 + taken;
            continue;
        }
        if c == '<'
            && let Some(end) = rest.find('>')
            && is_web(&rest[1..end])
        {
            let target = &rest[1..end];
            out.push(
                target.to_owned(),
                link_style(
                    Style::default().fg(BLUE).add_modifier(Modifier::UNDERLINED),
                    target,
                ),
            );
            at += end + 1;
            continue;
        }
        if (c == 'h')
            && !before.is_some_and(char::is_alphanumeric)
            && let Some(end) = bare_url(rest)
        {
            let target = &rest[..end];
            let style = out
                .marks
                .style(base)
                .fg(BLUE)
                .add_modifier(Modifier::UNDERLINED);
            out.push(target.to_owned(), link_style(style, target));
            at += end;
            continue;
        }
        if rest.starts_with("**") || rest.starts_with("__") {
            let mark = &rest[..2];
            if out.marks.bold || rest[2..].contains(mark) {
                out.flush();
                out.marks.bold = !out.marks.bold;
                at += 2;
                continue;
            }
        }
        if rest.starts_with("~~") && (out.marks.strike || rest[2..].contains("~~")) {
            out.flush();
            out.marks.strike = !out.marks.strike;
            at += 2;
            continue;
        }
        if c == '*' || c == '_' {
            let next = rest[1..].chars().next();
            let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            let opens = !out.marks.italic
                && next.is_some_and(|n| !n.is_whitespace())
                && (c == '*' || !word(before))
                && rest[1..].contains(c);
            let closes = out.marks.italic
                && before.is_some_and(|b| !b.is_whitespace())
                && (c == '*' || !word(next));
            if opens || closes {
                out.flush();
                out.marks.italic = !out.marks.italic;
                at += 1;
                continue;
            }
        }
        out.text.push(c);
        at += c.len_utf8();
    }
    out.flush();
    out.spans
}

fn strip_scheme(target: &str) -> &str {
    target
        .strip_prefix("https://")
        .or_else(|| target.strip_prefix("http://"))
        .unwrap_or(target)
        .trim_end_matches('/')
}

// MARK: Wrapping

pub(crate) fn spans_width(spans: &[Span<'_>]) -> usize {
    spans.iter().map(|span| span.content.width()).sum()
}

/// The start of `text` that fits in `width` columns.
pub(crate) fn clip(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width {
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

/// `text` cut into pieces of at most `width` columns.
fn hard_wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width && used > 0 {
            out.push(String::new());
            used = 0;
        }
        used += w;
        out.last_mut().unwrap().push(c);
    }
    out
}

/// Styled text wrapped at spaces to `width` columns, the first line after
/// `first` and the rest after `rest`; a word too long for a line is cut.
pub(crate) fn wrap(
    spans: &[Span<'static>],
    width: usize,
    first: Vec<Span<'static>>,
    rest: Vec<Span<'static>>,
) -> Vec<Line<'static>> {
    let mut words: Vec<(String, Style, bool)> = Vec::new();
    for span in spans {
        let mut word = String::new();
        let mut space = false;
        for c in span.content.chars() {
            let is_space = c == ' ';
            if is_space != space && !word.is_empty() {
                words.push((std::mem::take(&mut word), span.style, space));
            }
            space = is_space;
            word.push(c);
        }
        if !word.is_empty() {
            words.push((word, span.style, space));
        }
    }
    let rest_width = spans_width(&rest);
    let mut lines: Vec<Vec<Span<'static>>> = vec![first.clone()];
    let mut used = spans_width(&first);
    let mut pending: Option<(String, Style)> = None;
    let mut empty = true;
    for (word, style, space) in words {
        if space {
            if !empty {
                pending = Some((word, style));
            } else if lines.len() == 1 {
                // Leading spaces are the text's own indent; a wrapped line drops them.
                used += word.width();
                lines[0].push(Span::styled(word, style));
            }
            continue;
        }
        let w = word.width();
        let gap = pending.as_ref().map_or(0, |(s, _)| s.width());
        if !empty && used + gap + w > width {
            lines.push(rest.clone());
            used = rest_width;
            pending = None;
        } else if let Some((space, style)) = pending.take() {
            used += space.width();
            lines.last_mut().unwrap().push(Span::styled(space, style));
        }
        let room = width.saturating_sub(used).max(1);
        if w <= room {
            used += w;
            lines.last_mut().unwrap().push(Span::styled(word, style));
        } else {
            // A word wider than a line: cut it across lines.
            let mut left = word.as_str().to_owned();
            loop {
                let room = width.saturating_sub(used).max(1);
                let piece = clip(&left, room);
                let piece = if piece.is_empty() {
                    left.chars().next().map(String::from).unwrap_or_default()
                } else {
                    piece
                };
                left = left[piece.len()..].to_owned();
                used += piece.width();
                lines.last_mut().unwrap().push(Span::styled(piece, style));
                if left.is_empty() {
                    break;
                }
                lines.push(rest.clone());
                used = rest_width;
            }
        }
        empty = false;
    }
    lines.into_iter().map(Line::from).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn text(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect()
    }

    fn styled<'a>(lines: &'a [Line<'a>], content: &str) -> &'a Span<'a> {
        lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content == content)
            .unwrap_or_else(|| panic!("no span {content:?} in {:?}", text(lines)))
    }

    #[test]
    fn headings_are_bold_and_the_first_underlined() {
        let lines = markdown_lines("# Title\n\n## Part\n\nBody", 40);
        assert_eq!(text(&lines), ["Title", "", "Part", "", "Body"]);
        let title = styled(&lines, "Title").style;
        assert!(
            title
                .add_modifier
                .contains(Modifier::BOLD | Modifier::UNDERLINED)
        );
        let part = styled(&lines, "Part").style;
        assert!(part.add_modifier.contains(Modifier::BOLD));
        assert!(!part.add_modifier.contains(Modifier::UNDERLINED));
    }

    #[test]
    fn paragraphs_wrap_with_inline_styles() {
        let lines = markdown_lines(
            "Run **cargo test** and *then* `fmt`, ~~not~~ this long tail of words",
            20,
        );
        assert_eq!(
            text(&lines),
            [
                "Run cargo test and",
                "then fmt, not this",
                "long tail of words"
            ]
        );
        assert!(
            styled(&lines, "cargo")
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert_eq!(styled(&lines, "then").style, emphasis(Style::default()));
        assert_eq!(styled(&lines, "fmt").style.fg, Some(PEACH));
        assert!(
            styled(&lines, "not")
                .style
                .add_modifier
                .contains(Modifier::CROSSED_OUT)
        );
        // Snake case is no italic.
        assert_eq!(text(&markdown_lines("a_b_c", 20)), ["a_b_c"]);
    }

    #[test]
    fn links_show_their_text_and_a_web_url_dimmed() {
        let lines = markdown_lines(
            "See [the docs](https://example.com/docs), <https://a.io> and [https://b.io](https://b.io) or [chat](vendetta://conversation/ab)",
            200,
        );
        assert_eq!(
            text(&lines),
            ["See the docs (https://example.com/docs), https://a.io and https://b.io or chat"]
        );
        let docs = styled(&lines, "docs").style;
        assert!(docs.add_modifier.contains(Modifier::UNDERLINED));
        assert_eq!(
            styled(&lines, "(https://example.com/docs)").style.fg,
            Some(MUTED)
        );
    }

    #[test]
    fn web_links_and_bare_addresses_carry_their_target() {
        take_links();
        let lines = markdown_lines(
            "Read [the log](https://example.com/runs/42), https://example.com/raw.txt. Or (https://a.io/x_(y)) and [chat](vendetta://conversation/ab)",
            200,
        );
        let links = take_links();
        assert_eq!(
            links,
            [
                "https://example.com/runs/42",
                "https://example.com/raw.txt",
                "https://a.io/x_(y)"
            ]
        );
        let target =
            |content: &str| link_of(styled(&lines, content).style).map(|(id, _)| links[id].clone());
        assert_eq!(
            target("log").as_deref(),
            Some("https://example.com/runs/42")
        );
        assert_eq!(
            target("(https://example.com/runs/42)").as_deref(),
            Some("https://example.com/runs/42")
        );
        assert_eq!(
            target("https://example.com/raw.txt").as_deref(),
            Some("https://example.com/raw.txt")
        );
        assert_eq!(
            target("https://a.io/x_(y)").as_deref(),
            Some("https://a.io/x_(y)")
        );
        assert_eq!(target("chat"), None);
        let (_, plain) = link_of(styled(&lines, "log").style).unwrap();
        assert_eq!(plain.underline_color, None);
    }

    #[test]
    fn lists_nest_and_hang() {
        let lines = markdown_lines(
            "- first item that wraps around\n  - nested\n- [x] done\n- [ ] todo\n\n1. one\n2. two",
            20,
        );
        assert_eq!(
            text(&lines),
            [
                "• first item that",
                "  wraps around",
                "  • nested",
                "☑ done",
                "☐ todo",
                "",
                "1. one",
                "2. two",
            ]
        );
    }

    #[test]
    fn italic_only_where_the_terminal_draws_it() {
        assert!(italics(Some("xterm-kitty")));
        assert!(italics(Some("tmux-256color")));
        assert!(italics(None));
        assert!(!italics(Some("screen-256color")));
        assert!(!italics(Some("screen")));
    }

    #[test]
    fn quotes_and_rules() {
        let lines = markdown_lines("> quoted *words* `code`\n\n---", 12);
        assert_eq!(
            text(&lines),
            ["▎ quoted", "▎ words code", "", "────────────"]
        );
        // A quote is a dim bar and muted text: no background, no italic of
        // its own (tmux draws italic reversed in a `screen` terminal).
        let quoted = styled(&lines, "quoted").style;
        assert_eq!(quoted, Style::default().fg(MUTED));
        assert_eq!(styled(&lines, "▎ ").style, dim());
        assert_eq!(
            styled(&lines, "words").style,
            emphasis(Style::default()).fg(MUTED)
        );
        let code = styled(&lines, "code").style;
        assert_eq!((code.fg, code.bg), (Some(PEACH), None));
        assert!(!code.add_modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn code_is_boxed_with_its_language() {
        let lines = markdown_lines("```rust\nfn main() {}\n\tlong_line_here()\n```", 20);
        assert_eq!(
            text(&lines),
            [
                "╭─ rust ───────────╮",
                "│ fn main() {}     │",
                "│     long_line_he │",
                "│↪re()             │",
                "╰──────────────────╯",
            ]
        );
        for line in &lines {
            assert_eq!(line.width(), 20);
        }
    }

    #[test]
    fn tables_fit_their_width() {
        let source =
            "| Name | Notes |\n|---|---|\n| kit | shared logic for apps |\n| tui | terminal |";
        let wide = markdown_lines(source, 60);
        assert_eq!(
            text(&wide),
            [
                "┌──────┬───────────────────────┐",
                "│ Name │ Notes                 │",
                "├──────┼───────────────────────┤",
                "│ kit  │ shared logic for apps │",
                "│ tui  │ terminal              │",
                "└──────┴───────────────────────┘",
            ]
        );
        let narrow = markdown_lines(source, 20);
        assert!(
            narrow.iter().all(|line| line.width() <= 20),
            "{:?}",
            text(&narrow)
        );
        assert_eq!(
            text(&narrow),
            [
                "┌──────┬───────────┐",
                "│ Name │ Notes     │",
                "├──────┼───────────┤",
                "│ kit  │ shared    │",
                "│      │ logic for │",
                "│      │ apps      │",
                "│ tui  │ terminal  │",
                "└──────┴───────────┘",
            ]
        );
        // Too narrow for its columns: each row's fields one per line.
        let stacked = markdown_lines(source, 8);
        assert_eq!(text(&stacked)[..2], ["Name:", "  kit"]);
    }

    #[test]
    fn tool_calls_are_dim_lines_kept_together() {
        let lines = markdown_lines(
            "Looking.\n\n⏺ Bash(cargo test)\n⏺ Read(src/main.rs)\n\nDone.",
            40,
        );
        assert_eq!(
            text(&lines),
            [
                "Looking.",
                "",
                "⏺ Bash(cargo test)",
                "⏺ Read(src/main.rs)",
                "",
                "Done."
            ]
        );
        assert_eq!(styled(&lines, "⏺").style.fg, Some(MUTED));
    }
}
