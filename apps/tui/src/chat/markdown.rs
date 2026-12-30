//! Agent Markdown for a terminal: the kit's blocks and their styled runs
//! (`markdown::blocks`) drawn as lines of a given width. Links show their
//! text underlined and a web URL dimmed after it; their spans carry which link they are (`links`) for
//! the transcript to make them OSC 8 hyperlinks where they land.
use crate::dialog::{BLUE, GREEN, MAUVE, MUTED, PEACH, RED, YELLOW};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::cell::RefCell;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use vendetta_kit::markdown::{self, Block, BlockItem, Callout, TextRun};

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

const RULE: ratatui::style::Color = crate::dialog::FAINT;

// MARK: Links

thread_local! {
    /// The web links styled since `take_links`, by id.
    static LINKS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `style` marked as the link to `url`: its id in the underline colour, which
/// nothing else in the chat sets, for `link_of` to read off once the line is
/// placed.
pub(crate) fn link_style(style: Style, url: &str) -> Style {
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

fn code_style() -> Style {
    Style::default().fg(PEACH)
}

/// `text` as lines at most `width` columns wide.
pub(crate) fn markdown_lines(text: &str, width: u16) -> Vec<Line<'static>> {
    blocks_lines(&markdown::blocks(text), usize::from(width).max(8))
}

fn blocks_lines(blocks: &[Block], width: usize) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut previous: Option<&Block> = None;
    for block in blocks {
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
        Block::Heading { level, runs } => {
            let style = match level {
                1 => Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                2 => Style::default().add_modifier(Modifier::BOLD),
                _ => emphasis(Style::default().add_modifier(Modifier::BOLD)),
            };
            runs_lines(runs, style, width, &[], &[])
        }
        Block::Paragraph { runs } => runs_lines(runs, Style::default(), width, &[], &[]),
        Block::Code { language, text } => code(language.as_deref(), text, width),
        Block::Quote { callout, blocks } => quote(*callout, blocks, width),
        Block::List { items, .. } => items
            .iter()
            .flat_map(|item| list_item(item, width))
            .collect(),
        Block::Table { header, rows } => table(header, rows, width),
        Block::Rule => vec![Line::styled("─".repeat(width), dim())],
        Block::Tool {
            name,
            detail,
            described,
        } => {
            let call = markdown::tool_text(name, detail.as_deref(), *described);
            let text = format!("⏺ {call}");
            wrap(
                &[Span::styled(text, dim())],
                width,
                Vec::new(),
                vec![Span::raw("  ")],
            )
        }
    }
}

/// Muted blocks behind a bar; a callout's own under its name, both in its colour.
fn quote(callout: Option<Callout>, blocks: &[Block], width: usize) -> Vec<Line<'static>> {
    let (name, bar) = match callout {
        None => (None, dim()),
        Some(callout) => {
            let (name, color) = match callout {
                Callout::Note => ("Note", BLUE),
                Callout::Tip => ("Tip", GREEN),
                Callout::Important => ("Important", MAUVE),
                Callout::Warning => ("Warning", YELLOW),
                Callout::Caution => ("Caution", RED),
            };
            (Some(name), Style::default().fg(color))
        }
    };
    let title = name.map(|name| Line::styled(name, bar.add_modifier(Modifier::BOLD)));
    title
        .into_iter()
        .chain(blocks_lines(blocks, width.saturating_sub(2).max(8)))
        .map(|line| {
            let mut spans = vec![Span::styled("▎ ", bar)];
            let style = line.style;
            spans.extend(line.spans.into_iter().map(|span| {
                let own = style.patch(span.style);
                span.style(if callout.is_some() { own } else { quoted(own) })
            }));
            Line::from(spans)
        })
        .collect()
}

/// Inline Markdown whose lines break where it breaks, each wrapped, the first after
/// `first` and the rest after `rest`.
pub(crate) fn paragraph(
    text: &str,
    style: Style,
    width: usize,
    first: &[Span<'static>],
    rest: &[Span<'static>],
) -> Vec<Line<'static>> {
    runs_lines(&markdown::inline(text), style, width, first, rest)
}

/// Runs as [`paragraph`] draws text.
fn runs_lines(
    runs: &[TextRun],
    style: Style,
    width: usize,
    first: &[Span<'static>],
    rest: &[Span<'static>],
) -> Vec<Line<'static>> {
    let mut lines: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    for span in spans(runs, style) {
        for (index, part) in span.content.split('\n').enumerate() {
            if index > 0 {
                lines.push(Vec::new());
            }
            if !part.is_empty()
                && let Some(line) = lines.last_mut()
            {
                line.push(Span::styled(part.to_owned(), span.style));
            }
        }
    }
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let lead = if index == 0 { first } else { rest };
        out.extend(wrap(line, width, lead.to_vec(), rest.to_vec()));
    }
    out
}

/// An item's marker and its blocks beside it, one under another.
fn list_item(item: &BlockItem, width: usize) -> Vec<Line<'static>> {
    let marker = match item.checked {
        Some(true) => "☑",
        Some(false) => "☐",
        None => item.marker.as_str(),
    };
    let marker_style = if item.marker == "•" {
        dim()
    } else {
        Style::default()
    };
    let hang = marker.width() + 1;
    let mut lines = Vec::new();
    for block in &item.blocks {
        match block {
            Block::Paragraph { runs } => {
                // Two paragraphs would read as one.
                if matches!(lines.last(), Some((false, _))) {
                    lines.push((true, Line::default()));
                }
                let style = if item.checked == Some(true) {
                    dim()
                } else {
                    Style::default()
                };
                let drawn = runs_lines(runs, style, width.saturating_sub(hang).max(1), &[], &[]);
                lines.extend(drawn.into_iter().map(|line| (false, line)));
            }
            other => {
                let drawn = block_lines(other, width.saturating_sub(hang).max(8));
                lines.extend(drawn.into_iter().map(|line| (true, line)));
            }
        }
    }
    if lines.is_empty() {
        lines.push((false, Line::default()));
    }
    let mut lead = vec![
        Span::styled(marker.to_owned(), marker_style),
        Span::raw(" "),
    ];
    lines
        .into_iter()
        .map(|(_, line)| {
            let mut spans = std::mem::replace(&mut lead, vec![Span::raw(" ".repeat(hang))]);
            let style = line.style;
            spans.extend(line.spans.into_iter().map(|span| {
                let own = style.patch(span.style);
                span.style(own)
            }));
            Line::from(spans)
        })
        .collect()
}

/// Text as it is in a box, each long line going on beneath itself.
pub(crate) fn code(language: Option<&str>, text: &str, width: usize) -> Vec<Line<'static>> {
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

fn table(header: &[Vec<TextRun>], rows: &[Vec<Vec<TextRun>>], width: usize) -> Vec<Line<'static>> {
    let columns = header
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if columns == 0 {
        return Vec::new();
    }
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let cell = |row: &[Vec<TextRun>], at: usize, style: Style| {
        spans(row.get(at).map_or(&[], Vec::as_slice), style)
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
    let draw_row = |row: &[Vec<TextRun>], style: Style| {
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
fn stacked(
    header: &[Vec<TextRun>],
    rows: &[Vec<Vec<TextRun>>],
    width: usize,
) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push(Line::styled("─".repeat(width.min(8)), dim()));
        }
        for (at, value) in row.iter().enumerate() {
            let name = header.get(at).map_or(&[][..], Vec::as_slice);
            let mut line = spans(name, Style::default().add_modifier(Modifier::BOLD));
            line.push(Span::raw(": "));
            line.extend(spans(value, Style::default()));
            out.extend(wrap(&line, width, Vec::new(), vec![Span::raw("  ")]));
        }
    }
    out
}

// MARK: Inline

/// One line of Markdown as styled spans over `base`.
pub(crate) fn inline(text: &str, base: Style) -> Vec<Span<'static>> {
    spans(&markdown::inline(text), base)
}

/// Runs as styled spans over `base`; a web link's address follows its text, where it says another.
fn spans(runs: &[TextRun], base: Style) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(run) = runs.get(at) {
        // A link's runs, in as many styles as its text has, are one link.
        let mut end = at + 1;
        while run.link.is_some() && runs.get(end).is_some_and(|next| next.link == run.link) {
            end += 1;
        }
        let link = run.link.as_deref();
        let web = link.filter(|link| is_web(link));
        let mut label = String::new();
        for run in &runs[at..end] {
            let mut style = run_style(run, base);
            if run.link.is_some() && !run.image {
                style = style.fg(BLUE).add_modifier(Modifier::UNDERLINED);
                style = web.map_or(style, |link| link_style(style, link));
            }
            let text = if run.image {
                format!("🖼 {}", run.text)
            } else {
                run.text.clone()
            };
            label.push_str(&run.text);
            out.push(Span::styled(text, style));
        }
        // Vendetta's own links open in the apps, and their addresses say nothing to a reader.
        if let Some(link) = link
            && !own(link)
            && runs[at..end].iter().any(|run| !run.image)
            && label != link
            && strip_scheme(link) != label
        {
            let style = web.map_or(dim(), |link| link_style(dim(), link));
            out.push(Span::styled(format!(" ({link})"), style));
        }
        at = end;
    }
    out
}

fn run_style(run: &TextRun, base: Style) -> Style {
    if run.image {
        return dim();
    }
    let mut style = if run.code { code_style() } else { base };
    if run.bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    if run.italic {
        style = emphasis(style);
    }
    if run.strike {
        style = style.add_modifier(Modifier::CROSSED_OUT);
    }
    style
}

fn is_web(target: &str) -> bool {
    let is = |scheme: &str| {
        target
            .get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    };
    is("http://") || is("https://")
}

fn own(target: &str) -> bool {
    target
        .get(..9)
        .is_some_and(|start| start.eq_ignore_ascii_case("vendetta:"))
}

fn strip_scheme(target: &str) -> &str {
    target
        .strip_prefix("https://")
        .or_else(|| target.strip_prefix("http://"))
        .or_else(|| target.strip_prefix("mailto:"))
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

    /// What each update of a growing reply costs: `cargo test --release -p vendetta-tui
    /// a_growing_reply_costs -- --ignored --nocapture`.
    #[test]
    #[ignore = "a benchmark"]
    fn a_growing_reply_costs() {
        for (name, reply) in [
            (
                "rich",
                include_str!("../../../../fixtures/markdown/rich.md"),
            ),
            (
                "plain",
                include_str!("../../../../fixtures/markdown/plain.md"),
            ),
        ] {
            let cuts = (24..reply.len()).step_by(24);
            let (count, start) = (cuts.len(), std::time::Instant::now());
            for at in cuts {
                std::hint::black_box(markdown_lines(&reply[..at], 100));
            }
            let each = start.elapsed().as_secs_f64() * 1e3 / count as f64;
            println!("benchmark {name} reply: {each:.3} ms per update");
        }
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
    fn a_step_holds_its_code_and_its_paragraphs() {
        let lines = markdown_lines(
            "1. Build:\n\n   ```sh\n   make\n   ```\n\n2. Run it,\n\n   then wait.\n   - a\n   - [x] b",
            16,
        );
        assert_eq!(
            text(&lines),
            [
                "1. Build:",
                "   ╭─ sh ──────╮",
                "   │ make      │",
                "   ╰───────────╯",
                "",
                "2. Run it,",
                "   ",
                "   then wait.",
                "   • a",
                "   ☑ b",
            ]
        );
    }

    #[test]
    fn a_callout_says_what_it_is_in_its_colour() {
        let lines = markdown_lines("> [!WARNING]\n> Mind *this*.\n>\n> - one", 40);
        assert_eq!(text(&lines), ["▎ Warning", "▎ Mind this.", "▎ ", "▎ • one"]);
        assert_eq!(styled(&lines, "Warning").style.fg, Some(YELLOW));
        assert_eq!(styled(&lines, "▎ ").style.fg, Some(YELLOW));
        // Its text is not muted, as a quote's is.
        assert_eq!(styled(&lines, "Mind").style.fg, None);
    }

    #[test]
    fn a_link_that_may_not_open_shows_as_written() {
        let lines = markdown_lines("[a](javascript:x) [b](/etc/passwd) <script>", 60);
        assert_eq!(text(&lines), ["[a](javascript:x) b (/etc/passwd) <script>"]);
        assert_eq!(styled(&lines, "[a](javascript:x)").style, Style::default());
        assert_eq!(
            web_links("[a](javascript:x) `https://a.io`"),
            ["https://a.io"]
        );
    }

    #[test]
    fn a_link_says_where_it_goes_unless_its_text_does() {
        for (source, shown) in [
            (
                "[`https://bank.io`](https://evil.io)",
                "https://bank.io (https://evil.io)",
            ),
            (
                "[`cfg` docs](https://evil.io)",
                "cfg docs (https://evil.io)",
            ),
            (
                "[![a](https://b.io/c) d](https://evil.io)",
                "🖼 a d (https://evil.io)",
            ),
            ("[write](mailto:a@evil.io)", "write (mailto:a@evil.io)"),
            ("[log](file:///tmp/a)", "log (file:///tmp/a)"),
            ("`https://a.io`", "https://a.io"),
            ("[a.io](https://a.io)", "a.io"),
            ("a@b.io", "a@b.io"),
        ] {
            assert_eq!(text(&markdown_lines(source, 80)), [shown], "{source}");
        }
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
