use super::super::{Format, Rendered};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};

pub(super) const MAX_UNITS: usize = 4000;

#[derive(Clone, PartialEq, Eq)]
enum Style {
    Bold,
    Italic,
    Strike,
    Quote,
    Link(String),
    Code,
    Pre(String),
}

impl Style {
    fn is_code(&self) -> bool {
        matches!(self, Self::Code | Self::Pre(_))
    }

    fn entity(&self, offset: usize, length: usize) -> Value {
        let kind = match self {
            Self::Bold => "bold",
            Self::Italic => "italic",
            Self::Strike => "strikethrough",
            Self::Quote => "blockquote",
            Self::Link(_) => "text_link",
            Self::Code => "code",
            Self::Pre(_) => "pre",
        };
        let mut entity = json!({"type": kind, "offset": offset, "length": length});
        match self {
            Self::Link(url) => entity["url"] = json!(url),
            Self::Pre(language) if !language.is_empty() => entity["language"] = json!(language),
            _ => {}
        }
        entity
    }
}

struct Span {
    start: usize,
    end: usize,
    style: Style,
}

struct Active {
    end: TagEnd,
    style: Style,
    span: Option<usize>,
}

#[derive(Default)]
struct Document {
    text: String,
    units: usize,
    spans: Vec<Span>,
    active: Vec<Active>,
    pending_breaks: usize,
    merge_quotes: bool,
    quote_tail: Option<usize>,
    // Only parser-inserted paragraph gaps may join quotes; actual commentary
    // and code advance content_end beyond the preceding quote span.
    content_end: usize,
}

impl Document {
    fn entities(&self, unit_start: usize, unit_end: usize) -> Vec<Value> {
        let mut entities: Vec<_> = self
            .spans
            .iter()
            .filter_map(|span| {
                let start = span.start.max(unit_start);
                let end = span.end.min(unit_end);
                (end > start).then(|| span.style.entity(start - unit_start, end - start))
            })
            .collect();
        entities.sort_by_key(|entity| {
            (
                entity["offset"].as_u64().unwrap_or(0),
                std::cmp::Reverse(entity["length"].as_u64().unwrap_or(0)),
            )
        });
        entities
    }

    fn separate(&mut self, count: usize) {
        self.pending_breaks = self.pending_breaks.max(count);
    }

    fn flush_breaks(&mut self) {
        if !self.text.is_empty() {
            let existing = self
                .text
                .bytes()
                .rev()
                .take_while(|byte| *byte == b'\n')
                .count();
            for _ in existing..self.pending_breaks {
                self.text.push('\n');
                self.units += 1;
            }
        }
        self.pending_breaks = 0;
    }

    fn begin(&mut self, end: TagEnd, style: Style) {
        self.flush_breaks();
        self.active.push(Active {
            end,
            style,
            span: None,
        });
    }

    fn end(&mut self, end: TagEnd) {
        if self.active.last().is_some_and(|active| active.end == end) {
            self.active.pop();
        }
    }

    fn push(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.flush_breaks();
        let start = self.units;
        self.text.push_str(text);
        self.units += text.encode_utf16().count();
        let code = self
            .active
            .iter()
            .rposition(|active| active.style.is_code());
        let first_link = self
            .active
            .iter()
            .position(|active| matches!(active.style, Style::Link(_)));
        let first_quote = self
            .active
            .iter()
            .position(|active| active.style == Style::Quote);
        for (index, active) in self.active.iter_mut().enumerate() {
            // Telegram forbids code/pre overlapping any other entity, nested links,
            // and nested blockquotes. Resume the surrounding style after code.
            if code.is_some_and(|code| index != code)
                || (matches!(active.style, Style::Link(_)) && first_link != Some(index))
                || (active.style == Style::Quote && first_quote != Some(index))
            {
                continue;
            }
            let quote = self.merge_quotes && active.style == Style::Quote;
            let previous = active.span.or(if quote { self.quote_tail } else { None });
            if let Some(span) = previous.and_then(|index| self.spans.get_mut(index))
                && (span.end == start || (quote && span.end == self.content_end))
            {
                span.end = self.units;
                active.span = previous;
            } else {
                active.span = Some(self.spans.len());
                self.spans.push(Span {
                    start,
                    end: self.units,
                    style: active.style.clone(),
                });
            }
            if quote {
                self.quote_tail = active.span;
            }
        }
        self.content_end = self.units;
    }
}

fn markdown(text: &str, merge_quotes: bool) -> Document {
    let mut document = Document {
        merge_quotes,
        ..Document::default()
    };
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut links: Vec<Option<String>> = Vec::new();
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(tag) => {
                let end = tag.to_end();
                match tag {
                    Tag::Strong | Tag::Heading { .. } => document.begin(end, Style::Bold),
                    Tag::Emphasis => document.begin(end, Style::Italic),
                    Tag::Strikethrough => document.begin(end, Style::Strike),
                    Tag::BlockQuote(_) => {
                        document.separate(2);
                        document.begin(end, Style::Quote);
                    }
                    Tag::CodeBlock(kind) => {
                        document.separate(if lists.is_empty() { 2 } else { 1 });
                        let language = match kind {
                            CodeBlockKind::Fenced(info) => {
                                info.split_whitespace().next().unwrap_or("").to_owned()
                            }
                            CodeBlockKind::Indented => String::new(),
                        };
                        document.begin(end, Style::Pre(language));
                    }
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                        if safe_link(&dest_url) {
                            document.begin(end, Style::Link(dest_url.into_string()));
                            links.push(None);
                        } else {
                            links.push(Some(dest_url.into_string()));
                        }
                    }
                    Tag::List(first) => {
                        document.separate(if lists.is_empty() { 2 } else { 1 });
                        lists.push(first);
                    }
                    Tag::Item => {
                        document.separate(1);
                        for _ in 1..lists.len() {
                            document.push("  ");
                        }
                        if let Some(Some(next)) = lists.last_mut() {
                            document.push(&format!("{next}. "));
                            *next = next.saturating_add(1);
                        } else {
                            document.push("- ");
                        }
                    }
                    Tag::Table(_) => document.separate(2),
                    Tag::TableHead | Tag::TableRow => document.separate(1),
                    _ => {}
                }
            }
            Event::End(end) => {
                document.end(end);
                match end {
                    TagEnd::Paragraph | TagEnd::CodeBlock | TagEnd::HtmlBlock => {
                        document.separate(if lists.is_empty() { 2 } else { 1 });
                    }
                    TagEnd::Heading(_) | TagEnd::BlockQuote(_) | TagEnd::Table => {
                        document.separate(2)
                    }
                    TagEnd::Item | TagEnd::TableRow | TagEnd::TableHead => document.separate(1),
                    TagEnd::TableCell => document.push(" | "),
                    TagEnd::List(_) => {
                        lists.pop();
                        document.separate(if lists.is_empty() { 2 } else { 1 });
                    }
                    TagEnd::Link | TagEnd::Image => {
                        if let Some(Some(url)) = links.pop() {
                            document.push(" (");
                            document.push(&url);
                            document.push(")");
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => document.push(&text),
            Event::Code(text) => {
                // This synthetic frame is local to the inline-code event.
                document.begin(TagEnd::CodeBlock, Style::Code);
                document.push(&text);
                document.end(TagEnd::CodeBlock);
            }
            Event::SoftBreak | Event::HardBreak => document.push("\n"),
            Event::Rule => {
                document.separate(2);
                document.push("---");
                document.separate(2);
            }
            Event::TaskListMarker(done) => document.push(if done { "[x] " } else { "[ ] " }),
            Event::FootnoteReference(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
                document.push(&text)
            }
        }
    }
    document
}

fn safe_link(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    ["https", "http", "mailto", "tg"]
        .iter()
        .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
        && !url.chars().any(char::is_control)
}

pub(super) fn render(text: &str, format: Format) -> Vec<Rendered> {
    let prefix = if matches!(format, Format::Question) {
        super::super::QUESTION_PREFIX
    } else {
        ""
    };
    let limit = MAX_UNITS - prefix.len();
    let document = match format {
        Format::Plain | Format::Question => Document {
            text: text.to_owned(),
            ..Document::default()
        },
        Format::Markdown => markdown(text, false),
    };
    render_document(document, prefix, limit)
}

fn render_document(document: Document, prefix: &str, limit: usize) -> Vec<Rendered> {
    let mut chunks = Vec::new();
    let mut byte_start = 0;
    let mut unit_start = 0;
    while byte_start < document.text.len() {
        let remaining = &document.text[byte_start..];
        let mut byte_end = 0;
        let mut units = 0;
        let mut separator = None;
        for (index, character) in remaining.char_indices() {
            if units + character.len_utf16() > limit {
                break;
            }
            units += character.len_utf16();
            byte_end = index + character.len_utf8();
            if character.is_whitespace() && units >= limit / 2 {
                separator = Some((byte_end, units));
            }
        }
        if byte_end < remaining.len()
            && let Some((end, count)) = separator
        {
            byte_end = end;
            units = count;
        }
        let unit_end = unit_start + units;
        let entities = document.entities(unit_start, unit_end);
        let mut payload = json!({
            "entities": entities,
            "link_preview_options": {"is_disabled": true},
        });
        payload["text"] = Value::String(if prefix.is_empty() {
            remaining[..byte_end].to_owned()
        } else {
            format!("{prefix}{}", &remaining[..byte_end])
        });
        chunks.push(Rendered { payload });
        byte_start += byte_end;
        unit_start = unit_end;
    }
    chunks
}

fn literal_document(text: &super::super::StyledText) -> Document {
    Document {
        text: text.text.clone(),
        units: text.units,
        spans: text
            .bold
            .iter()
            .map(|&(start, end)| Span {
                start,
                end,
                style: Style::Bold,
            })
            .collect(),
        ..Document::default()
    }
}

pub(super) fn render_styled(text: &super::super::StyledText) -> Vec<Rendered> {
    render_document(literal_document(text), "", MAX_UNITS)
}

pub(super) fn render_progress_footer(
    text: &str,
    footer: &super::super::StyledText,
) -> Vec<Rendered> {
    let limit = if footer.units <= MAX_UNITS {
        MAX_UNITS.saturating_sub(footer.units + 2)
    } else {
        MAX_UNITS
    };
    let mut document = progress_document(text, limit);
    // Parse commentary separately: unfinished Markdown must never style the
    // literal footer, including when either part spans multiple messages.
    if !document.text.is_empty() && !footer.text.is_empty() {
        document.push("\n\n");
    }
    let offset = document.units;
    document.push(&footer.text);
    document
        .spans
        .extend(footer.bold.iter().map(|&(start, end)| Span {
            start: offset + start,
            end: offset + end,
            style: Style::Bold,
        }));
    render_document(document, "", MAX_UNITS)
}

pub(super) fn render_progress(text: &str) -> Rendered {
    let document = progress_document(text, MAX_UNITS);
    Rendered {
        payload: json!({
            "text": document.text,
            "entities": document.entities(0, document.units),
            "link_preview_options": {"is_disabled": true},
        }),
    }
}

fn progress_document(text: &str, limit: usize) -> Document {
    let mut document = markdown(text, true);
    // An opening fence or another incomplete construct can render no text yet.
    // Keep it literal until the next edit supplies content, rather than sending
    // an empty Telegram message and marking its delivery uncertain.
    if document.text.is_empty() {
        document.push(text);
    }
    let mut start = document.text.len();
    let mut units = 0;
    for (index, character) in document.text.char_indices().rev() {
        if units + character.len_utf16() > limit {
            break;
        }
        units += character.len_utf16();
        start = index;
    }
    let removed_units = document.units - units;
    document.text.drain(..start);
    document.units = units;
    document.spans.retain_mut(|span| {
        span.start = span.start.saturating_sub(removed_units);
        span.end = span.end.saturating_sub(removed_units);
        span.end > span.start
    });
    document.active.clear();
    document.pending_breaks = 0;
    document
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(chunks: &[Rendered]) -> String {
        chunks
            .iter()
            .map(|chunk| chunk.payload["text"].as_str().unwrap())
            .collect()
    }

    fn entity_text(chunk: &Rendered, kind: &str) -> Vec<String> {
        let text: Vec<_> = chunk.payload["text"]
            .as_str()
            .unwrap()
            .encode_utf16()
            .collect();
        chunk.payload["entities"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entity| entity["type"] == kind)
            .map(|entity| {
                let start = entity["offset"].as_u64().unwrap() as usize;
                let end = start + entity["length"].as_u64().unwrap() as usize;
                String::from_utf16(&text[start..end]).unwrap()
            })
            .collect()
    }

    #[test]
    fn personal_task_footer_keeps_every_literal_character_beyond_256_pages() {
        let mut footer = super::super::super::StyledText::default();
        footer.push_bold("Personal tasks — snapshot generation-a");
        for index in 0..600 {
            footer.push(&format!(
                "\n{index}: **literal** [not a link](https://example.com) {}",
                "🚀".repeat(1000)
            ));
        }
        let pages = render_progress_footer("**Commentary**", &footer);
        assert!(pages.len() > 256);
        assert_eq!(joined(&pages), format!("Commentary\n\n{}", footer.text));
        for page in &pages {
            assert!(
                page.payload["text"]
                    .as_str()
                    .unwrap()
                    .encode_utf16()
                    .count()
                    <= MAX_UNITS
            );
            assert!(entity_text(page, "text_link").is_empty());
            for bold in entity_text(page, "bold") {
                assert!(!bold.contains("literal"));
            }
        }
    }

    #[test]
    fn plain_chunks_preserve_every_character_at_utf16_boundaries() {
        let source = format!(
            "{}\u{1f680}{}\n  <tag>&**literal**\n",
            "a".repeat(3999),
            "\u{1f680}".repeat(2500)
        );
        let chunks = render(&source, Format::Plain);
        assert_eq!(joined(&chunks), source);
        for chunk in chunks {
            assert!(
                chunk.payload["text"]
                    .as_str()
                    .unwrap()
                    .encode_utf16()
                    .count()
                    <= MAX_UNITS
            );
            assert!(chunk.payload["entities"].as_array().unwrap().is_empty());
            assert!(chunk.payload.get("parse_mode").is_none());
        }
    }

    #[test]
    fn markdown_keeps_rich_entities_and_literal_html() {
        let chunks = render(
            "\u{1f680} **bold _nested_** and [link](https://example.org/?a=1&b=2)\n\n`<b>&*code*</b>` <i>literal</i>\n\n- one\n- two",
            Format::Markdown,
        );
        assert_eq!(entity_text(&chunks[0], "bold"), ["bold nested"]);
        assert_eq!(entity_text(&chunks[0], "italic"), ["nested"]);
        assert_eq!(entity_text(&chunks[0], "code"), ["<b>&*code*</b>"]);
        assert_eq!(entity_text(&chunks[0], "text_link"), ["link"]);
        assert!(joined(&chunks).contains("<i>literal</i>\n\n- one\n- two"));
        assert!(chunks[0].payload.get("parse_mode").is_none());
    }

    #[test]
    fn long_code_and_styles_survive_chunking_without_text_loss() {
        let prose = "formatted ".repeat(1000);
        let code = "<tag> & **literal** \u{1f680}\n".repeat(700);
        let chunks = render(
            &format!("**{prose}end**\n\n```rust\n{code}```"),
            Format::Markdown,
        );
        assert_eq!(joined(&chunks), format!("{prose}end\n\n{code}"));
        let bold: String = chunks
            .iter()
            .flat_map(|chunk| entity_text(chunk, "bold"))
            .collect();
        let pre: String = chunks
            .iter()
            .flat_map(|chunk| entity_text(chunk, "pre"))
            .collect();
        assert_eq!(bold, format!("{prose}end"));
        assert_eq!(pre, code);
        for chunk in chunks {
            assert!(
                chunk.payload["text"]
                    .as_str()
                    .unwrap()
                    .encode_utf16()
                    .count()
                    <= MAX_UNITS
            );
            for entity in chunk.payload["entities"].as_array().unwrap() {
                if entity["type"] == "pre" {
                    assert_eq!(entity["language"], "rust");
                }
            }
        }
    }

    #[test]
    fn inline_code_excludes_surrounding_telegram_entities() {
        let chunks = render("**before `x < y` after**", Format::Markdown);
        assert_eq!(joined(&chunks), "before x < y after");
        assert_eq!(entity_text(&chunks[0], "bold"), ["before ", " after"]);
        assert_eq!(entity_text(&chunks[0], "code"), ["x < y"]);
    }

    #[test]
    fn progress_retains_complete_unicode_at_utf16_boundary() {
        let source = format!("{}tail", "\u{1f680}é".repeat(100_000));
        let rendered = render_progress(&source);
        let text = rendered.payload["text"].as_str().unwrap();
        assert!(source.ends_with(text));
        assert!(text.ends_with("tail"));
        let units = text.encode_utf16().count();
        assert!(units <= MAX_UNITS);
        let preceding = source[..source.len() - text.len()]
            .chars()
            .next_back()
            .unwrap();
        assert!(units + preceding.len_utf16() > MAX_UNITS);
    }

    #[test]
    fn progress_renders_commentary_emphasis_instead_of_markdown_delimiters() {
        let rendered = render_progress(
            "You’re right—at **30°**, they look upright. I’ll change them to **45°**.",
        );
        assert_eq!(
            rendered.payload["text"],
            "You’re right—at 30°, they look upright. I’ll change them to 45°."
        );
        assert_eq!(entity_text(&rendered, "bold"), ["30°", "45°"]);
    }

    #[test]
    fn progress_merges_consecutive_reasoning_quotes_but_not_commentary_or_code() {
        let rendered = render_progress(
            "> First **step**.\n\n> Second step.\n> \n> Third step.\n\nCommentary.\n\n> Fourth step.\n> `code`\n> Fifth step.",
        );
        assert_eq!(
            entity_text(&rendered, "blockquote"),
            [
                "First step.\n\nSecond step.\n\nThird step.",
                "Fourth step.\n",
                "\nFifth step.",
            ]
        );
        assert_eq!(entity_text(&rendered, "bold"), ["step"]);
        assert_eq!(entity_text(&rendered, "code"), ["code"]);
    }

    #[test]
    fn progress_quotes_reasoning_but_not_following_commentary() {
        let rendered = render_progress(
            "> Check **shape**\n> and clearance.\n> \n> Then compare.\n\nI’ll **change** it.",
        );
        assert_eq!(
            entity_text(&rendered, "blockquote").join("\n\n"),
            "Check shape\nand clearance.\n\nThen compare."
        );
        assert_eq!(entity_text(&rendered, "bold"), ["shape", "change"]);
        assert_eq!(
            rendered.payload["text"],
            "Check shape\nand clearance.\n\nThen compare.\n\nI’ll change it."
        );
    }

    #[test]
    fn progress_quote_survives_memory_and_telegram_tail_limits() {
        let mut text = format!("> {}\n\n> Last\n\nVisible", "界".repeat(10000));
        crate::mcp_messages::trim_progress(&mut text);
        let rendered = render_progress(&text);
        assert_eq!(
            rendered.payload["text"],
            format!("{}\n\nLast\n\nVisible", "界".repeat(MAX_UNITS - 15))
        );
        assert_eq!(
            rendered.payload["entities"],
            json!([{"type":"blockquote","offset":0,"length":MAX_UNITS - 9}])
        );
    }

    #[test]
    fn progress_clips_styles_without_splitting_a_utf16_character() {
        let rendered = render_progress(&format!("**{}é**", "\u{1f680}".repeat(3000)));
        let expected = format!("{}é", "\u{1f680}".repeat(1999));
        assert_eq!(rendered.payload["text"], expected);
        assert_eq!(
            rendered.payload["entities"],
            json!([{"type":"bold","offset":0,"length":3999}])
        );
    }

    #[test]
    fn progress_retains_open_code_fence_context_when_clipping() {
        let literal = "**literal** <tag>";
        let rendered = render_progress(&format!("```rust\n{}{literal}", "x".repeat(5000)));
        let expected = format!("{}{literal}", "x".repeat(MAX_UNITS - literal.len()));
        assert_eq!(rendered.payload["text"], expected);
        assert_eq!(
            rendered.payload["entities"],
            json!([{"type":"pre","offset":0,"length":MAX_UNITS,"language":"rust"}])
        );
    }

    #[test]
    fn progress_keeps_empty_markdown_literal_until_content_arrives() {
        let pending = render_progress("```rust");
        assert_eq!(pending.payload["text"], "```rust");
        assert_eq!(pending.payload["entities"], json!([]));
        let content = render_progress("```rust\nlet x = 1;");
        assert_eq!(content.payload["text"], "let x = 1;");
        assert_eq!(entity_text(&content, "pre"), ["let x = 1;"]);
    }

    #[test]
    fn literal_todo_labels_never_create_markdown_or_html_entities() {
        let phase = "<b>**😀 phase**</b>";
        let task = "[click](https://evil.invalid) `code` <i>text</i> **bold**";
        let mut footer = super::super::super::StyledText::default();
        footer.push("────────\n");
        footer.push_bold("Todo — 0/1 done");
        footer.push("\n▶ ");
        footer.push_bold(phase);
        footer.push(": ");
        footer.push(task);
        let pages = render_progress_footer("body 😀", &footer);
        assert_eq!(pages.len(), 1);
        let rendered = &pages[0];
        assert_eq!(
            rendered.payload["text"],
            format!("body 😀\n\n{}", footer.text)
        );
        assert_eq!(entity_text(rendered, "bold"), ["Todo — 0/1 done", phase]);
        assert!(
            rendered.payload["entities"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entity| entity["type"] == "bold")
        );
        assert!(rendered.payload.get("parse_mode").is_none());
    }

    #[test]
    fn footer_is_isolated_from_open_fences_and_quotes_with_utf16_offsets() {
        let mut footer = super::super::super::StyledText::default();
        footer.push("────────\n");
        footer.push_bold("Todo — 0/1 done");
        footer.push("\n⚠ ");
        footer.push_bold("Phase 😀");
        footer.push(": task 😀");
        for source in [
            format!("```rust\n{}", "😀 body ".repeat(1000)),
            format!("> {}", "😀 reasoning ".repeat(1000)),
            format!("**{}**", "😀 commentary ".repeat(1000)),
        ] {
            let pages = render_progress_footer(&source, &footer);
            assert_eq!(pages.len(), 1);
            let rendered = &pages[0];
            let text = rendered.payload["text"].as_str().unwrap();
            let units = text.encode_utf16().count();
            assert!(units <= MAX_UNITS);
            assert!(text.ends_with(&footer.text));
            let footer_start = units - footer.units;
            for entity in rendered.payload["entities"].as_array().unwrap() {
                let start = entity["offset"].as_u64().unwrap() as usize;
                let end = start + entity["length"].as_u64().unwrap() as usize;
                assert!(end <= units);
                assert!(end <= footer_start || (start >= footer_start && entity["type"] == "bold"));
            }
            let bold = entity_text(rendered, "bold");
            assert!(bold.iter().any(|text| text == "Todo — 0/1 done"));
            assert!(bold.iter().any(|text| text == "Phase 😀"));
            // Decoding every span detects offsets splitting an astral character.
            for kind in ["bold", "pre", "blockquote"] {
                entity_text(rendered, kind);
            }
        }
    }

    #[test]
    fn oversized_footer_preserves_whitespace_and_styles_without_commentary_leaks() {
        let mut footer = super::super::super::StyledText::default();
        footer.push_bold("Todo");
        footer.push("\n\n");
        let phase = format!(" \t😀{}\n ", "<b>**phase**</b> ".repeat(500));
        footer.push_bold(&phase);
        footer.push("\n⊘ ");
        footer.push(&format!(
            " \t[task](https://evil.invalid) `code`\n{}\n  ",
            "😀".repeat(5000)
        ));
        for source in [
            String::new(),
            "```rust".to_owned(),
            format!("```rust\n{}latest", "😀 body ".repeat(1000)),
            format!("> {}latest", "😀 reasoning ".repeat(1000)),
            format!("**{}latest", "😀 commentary ".repeat(1000)),
        ] {
            let pages = render_progress_footer(&source, &footer);
            let text = joined(&pages);
            let prefix = text.strip_suffix(&footer.text).unwrap();
            if source.is_empty() {
                assert!(prefix.is_empty());
            } else {
                let commentary = prefix.strip_suffix("\n\n").unwrap();
                assert!(commentary.encode_utf16().count() <= MAX_UNITS);
                assert!(commentary.ends_with(if source == "```rust" {
                    "```rust"
                } else {
                    "latest"
                }));
            }
            let footer_start = prefix.encode_utf16().count();
            let mut page_start = 0;
            let mut footer_bold = String::new();
            for page in &pages {
                let units: Vec<_> = page.payload["text"]
                    .as_str()
                    .unwrap()
                    .encode_utf16()
                    .collect();
                assert!(units.len() <= MAX_UNITS);
                assert!(page.payload.get("parse_mode").is_none());
                for entity in page.payload["entities"].as_array().unwrap() {
                    let start = entity["offset"].as_u64().unwrap() as usize;
                    let end = start + entity["length"].as_u64().unwrap() as usize;
                    assert!(start < end && end <= units.len());
                    let literal = String::from_utf16(&units[start..end]).unwrap();
                    if page_start + end > footer_start {
                        assert!(page_start + start >= footer_start);
                        assert_eq!(entity["type"], "bold");
                        footer_bold.push_str(&literal);
                    }
                }
                page_start += units.len();
            }
            assert_eq!(footer_bold, format!("Todo{phase}"));
        }
    }

    #[test]
    fn footer_chunk_boundaries_preserve_every_utf16_character() {
        for units in [MAX_UNITS - 1, MAX_UNITS, MAX_UNITS + 1] {
            let mut footer = super::super::super::StyledText::default();
            footer.push_bold(&format!("{}😀", "x".repeat(units - 2)));
            let pages = render_progress_footer("", &footer);
            assert_eq!(joined(&pages), footer.text);
            let mut bold = String::new();
            for page in pages {
                assert!(
                    page.payload["text"]
                        .as_str()
                        .unwrap()
                        .encode_utf16()
                        .count()
                        <= MAX_UNITS
                );
                bold.extend(entity_text(&page, "bold"));
            }
            assert_eq!(bold, footer.text);
        }
    }

    #[test]
    fn full_literal_plan_preserves_all_text_and_phase_spans_across_chunks() {
        let mut plan = super::super::super::StyledText::default();
        plan.push_bold("Todo");
        plan.push("\n\n");
        let phase = format!("😀 {}", "<b>**phase**</b> ".repeat(500));
        plan.push_bold(&phase);
        plan.push("\n⊘ ");
        plan.push(&format!(
            " \t[task](https://evil.invalid)\n{}\n  ",
            "😀".repeat(5000)
        ));
        let chunks = render_styled(&plan);
        assert_eq!(joined(&chunks), plan.text);
        let mut bold = String::new();
        for chunk in chunks {
            assert!(
                chunk.payload["text"]
                    .as_str()
                    .unwrap()
                    .encode_utf16()
                    .count()
                    <= MAX_UNITS
            );
            assert!(
                chunk.payload["entities"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|entity| entity["type"] == "bold")
            );
            bold.extend(entity_text(&chunk, "bold"));
        }
        assert_eq!(bold, format!("Todo{phase}"));
    }
}
