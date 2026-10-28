//! An agent's Markdown as spans, so what it said reads as it would in its
//! chat: emphasis, code, headings, lists, quotes, and tables keep their look,
//! with a blank line between blocks.
//! It never becomes markup: HTML stays literal text.
use crate::section::{Color, Span, Text};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

const QUOTE: &str = "│ ";
const CELL: &str = " │ ";
const RULE: &str = "───";

/// The spans `markdown` shows as, keeping its line breaks.
pub fn text(markdown: &str) -> Text {
    let mut spans = Spans {
        start: true,
        ..Spans::default()
    };
    for event in Parser::new_ext(markdown, Options::ENABLE_TABLES) {
        spans.event(event);
    }
    Text::Spans(spans.finish())
}

#[derive(Default)]
struct Spans {
    spans: Vec<Span>,
    /// Nothing is on the current line yet, not even a quote's bar.
    start: bool,
    /// Only a list marker is on the current line, which a block continues.
    marked: bool,
    bold: usize,
    italic: usize,
    links: usize,
    quotes: usize,
    code: bool,
    /// Each open list's next number, or none when it has bullets.
    lists: Vec<Option<u64>>,
    cells: usize,
}

impl Spans {
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.open(tag),
            Event::End(tag) => self.close(tag),
            Event::Text(text) => self.write(&text, self.style()),
            Event::Code(text) => self.write(&text, self.style().code()),
            Event::Html(text) | Event::InlineHtml(text) => self.write(&text, self.style()),
            Event::FootnoteReference(label) => self.write(&format!("[^{label}]"), self.style()),
            Event::SoftBreak | Event::HardBreak => self.line(),
            Event::Rule => {
                self.block();
                self.write(RULE, Span::new("", Color::Muted));
            }
            Event::TaskListMarker(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {}
        }
    }

    fn open(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph | Tag::HtmlBlock | Tag::Table(_) => self.block(),
            Tag::TableRow => {
                self.row();
                self.cells = 0;
            }
            Tag::TableHead => {
                self.row();
                self.cells = 0;
                self.bold += 1;
            }
            Tag::Heading { .. } => {
                self.block();
                self.bold += 1;
            }
            Tag::BlockQuote(_) => {
                self.block();
                self.quotes += 1;
            }
            Tag::CodeBlock(_) => {
                self.block();
                self.code = true;
            }
            Tag::List(first) => {
                self.block();
                self.lists.push(first);
            }
            Tag::Item => {
                self.row();
                let depth = self.lists.len().saturating_sub(1);
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}. ", *number - 1)
                    }
                    _ => "• ".into(),
                };
                self.write(
                    &format!("{}{marker}", "  ".repeat(depth)),
                    Span::new("", Color::Muted),
                );
                self.marked = true;
            }
            Tag::TableCell => {
                if self.cells > 0 {
                    self.write(CELL, Span::new("", Color::Muted));
                }
                self.cells += 1;
            }
            Tag::Strong => self.bold += 1,
            Tag::Emphasis => self.italic += 1,
            Tag::Link { .. } => self.links += 1,
            _ => {}
        }
    }

    fn close(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Heading(_) | TagEnd::TableHead | TagEnd::Strong => {
                self.bold = self.bold.saturating_sub(1)
            }
            TagEnd::BlockQuote(_) => self.quotes = self.quotes.saturating_sub(1),
            TagEnd::CodeBlock => self.code = false,
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Link => self.links = self.links.saturating_sub(1),
            _ => {}
        }
    }

    /// How text shows here.
    fn style(&self) -> Span {
        let color = if self.links > 0 {
            Some(Color::Primary)
        } else if self.quotes > 0 {
            Some(Color::Muted)
        } else {
            None
        };
        Span {
            color,
            bold: self.bold > 0,
            italic: self.italic > 0,
            code: self.code,
            ..Span::plain("")
        }
    }

    /// A block starts on a line of its own, after a blank line unless it is
    /// inside a list or a quote.
    fn block(&mut self) {
        self.starts(self.lists.is_empty() && self.quotes == 0);
    }

    /// A list item or a table row: on a line of its own, kept close.
    fn row(&mut self) {
        self.starts(false);
    }

    /// A new line, a blank one before it when `apart`, unless they are there
    /// already, or only a list marker is.
    fn starts(&mut self, apart: bool) {
        let Some(last) = self.spans.last() else {
            return;
        };
        if self.marked {
            return;
        }
        let ended = last.text.len() - last.text.trim_end_matches('\n').len();
        for _ in ended..1 + usize::from(apart) {
            self.line();
        }
    }

    fn line(&mut self) {
        self.push("\n", Span::plain(""));
        self.start = true;
        self.marked = false;
    }

    /// `text` in `style`, line by line, each line in a quote behind its bar.
    fn write(&mut self, text: &str, style: Span) {
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                self.line();
            }
            if part.is_empty() {
                continue;
            }
            if self.start && self.quotes > 0 {
                self.push(QUOTE, Span::new("", Color::Muted));
            }
            self.start = false;
            self.marked = false;
            self.push(part, style.clone());
        }
    }

    /// Joined to the span before when it looks the same.
    fn push(&mut self, text: &str, style: Span) {
        match self.spans.last_mut() {
            Some(last)
                if (last.color, last.bold, last.italic, last.code)
                    == (style.color, style.bold, style.italic, style.code) =>
            {
                last.text.push_str(text)
            }
            _ => self.spans.push(Span {
                text: text.into(),
                ..style
            }),
        }
    }

    /// Without the breaks a block left at the end.
    fn finish(mut self) -> Vec<Span> {
        while let Some(last) = self.spans.last_mut() {
            let kept = last.text.trim_end_matches('\n').len();
            if kept > 0 {
                last.text.truncate(kept);
                break;
            }
            self.spans.pop();
        }
        self.spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(markdown: &str) -> Vec<Span> {
        match text(markdown) {
            Text::Spans(spans) => spans,
            Text::Plain(_) => unreachable!(),
        }
    }

    #[test]
    fn prose_keeps_its_lines_in_one_span() {
        assert_eq!(
            spans("The tests pass.\nAll of them.\n\nDone.\n"),
            [Span::plain("The tests pass.\nAll of them.\n\nDone.")]
        );
        assert!(text("").is_empty());
    }

    #[test]
    fn emphasis_code_and_headings_keep_their_look() {
        assert_eq!(
            spans("## Done\n\n**Fixed** the `alert` path, *carefully*."),
            [
                Span::plain("Done").bold(),
                Span::plain("\n\n"),
                Span::plain("Fixed").bold(),
                Span::plain(" the "),
                Span::plain("alert").code(),
                Span::plain(" path, "),
                Span::plain("carefully").italic(),
                Span::plain("."),
            ]
        );
    }

    #[test]
    fn lists_quotes_and_code_blocks_read_as_they_would_in_a_chat() {
        // A list's items stay close, and a paragraph before it stays apart.
        assert_eq!(
            spans("Found:\n- one\n- two"),
            [
                Span::plain("Found:\n\n"),
                Span::new("• ", Color::Muted),
                Span::plain("one\n"),
                Span::new("• ", Color::Muted),
                Span::plain("two"),
            ]
        );
        let muted = |text: &str| Span::new(text, Color::Muted);
        assert_eq!(
            spans(
                "- one\n- two\n  1. nested\n  2. again\n\n> quoted\n> more\n\n```\nlet x = 1;\n```\n"
            ),
            [
                muted("• "),
                Span::plain("one\n"),
                muted("• "),
                Span::plain("two\n"),
                muted("  1. "),
                Span::plain("nested\n"),
                muted("  2. "),
                Span::plain("again\n\n"),
                muted("│ quoted"),
                Span::plain("\n"),
                muted("│ more"),
                Span::plain("\n\n"),
                Span::plain("let x = 1;").code(),
            ]
        );
    }

    #[test]
    fn tables_rules_links_and_html_stay_readable_and_literal() {
        let muted = |text: &str| Span::new(text, Color::Muted);
        assert_eq!(
            spans("| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n\n<b>raw</b> [docs](https://x.y)"),
            [
                Span::plain("a").bold(),
                muted(" │ "),
                Span::plain("b").bold(),
                Span::plain("\n1"),
                muted(" │ "),
                Span::plain("2\n\n"),
                muted("───"),
                Span::plain("\n\n<b>raw</b> "),
                Span::new("docs", Color::Primary),
            ]
        );
    }
}
