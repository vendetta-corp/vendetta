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

/// Literal text with its bold ranges; its `code` ranges, someone else's
/// words, are code entities, inside which Telegram finds no mention, command,
/// hashtag, or link.
fn literal_document(text: &super::super::StyledText) -> Document {
    let code: Vec<Span> = text
        .code
        .iter()
        .map(|&(start, end)| Span {
            start,
            end,
            style: Style::Code,
        })
        .collect();
    // Telegram refuses code overlapping any other entity.
    let bold = text
        .bold
        .iter()
        .filter(|&&(start, end)| !code.iter().any(|span| start < span.end && span.start < end))
        .map(|&(start, end)| Span {
            start,
            end,
            style: Style::Bold,
        })
        .collect::<Vec<_>>();
    Document {
        text: text.text.clone(),
        units: text.units,
        spans: bold.into_iter().chain(code).collect(),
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
#[path = "rendering/tests.rs"]
mod tests;
