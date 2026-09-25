use super::super::discord_components as native;
use super::super::{Format, Rendered};
use anyhow::{Result, ensure};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};
use std::collections::HashSet;

const MAX_UNITS: usize = 2000;
pub(super) const SELECT_ID: &str = "muxscope:select";

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

// Discord's inline delimiters, not CommonMark's entire punctuation alphabet.
// Block markers are special only at a line boundary (including indentation).
// See Discord's "Markdown Text 101" headers, subtext, lists and block quotes.
fn needs_escape(out: &str, character: char, next: Option<char>) -> bool {
    if matches!(
        character,
        '\\' | '*' | '_' | '~' | '`' | '|' | '[' | ']' | '<'
    ) {
        return true;
    }
    if !matches!(character, '#' | '-' | '>' | '.') {
        return false;
    }
    let line = out
        .rsplit('\n')
        .next()
        .unwrap_or("")
        .trim_start_matches([' ', '\t']);
    if character == '.' {
        return !line.is_empty()
            && line.bytes().all(|byte| byte.is_ascii_digit())
            && next.is_some_and(char::is_whitespace);
    }
    line.is_empty()
        && next.is_some_and(|next| {
            next.is_whitespace()
                || (character == '#' && next == '#')
                || (character == '-' && next == '#')
                || (character == '>' && next == '>')
        })
}

fn escaped_units(character: char, escape: bool) -> usize {
    character.len_utf16() + usize::from(escape)
}

fn escape_character(out: &mut String, character: char, escape: bool) {
    if escape {
        out.push('\\');
    }
    out.push(character);
}

fn escaped(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        let escape = needs_escape(&result, character, characters.peek().copied());
        escape_character(&mut result, character, escape);
    }
    result
}

fn message(content: String) -> Rendered {
    native::message(vec![native::text(content)])
}

fn literal(text: &str, prefix: &str) -> Vec<Rendered> {
    let prefix = escaped(prefix);
    let prefix_units = units(&prefix);
    let mut content = prefix.clone();
    let mut count = prefix_units;
    let mut result = Vec::new();
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        let next = characters.peek().copied();
        let mut escape = needs_escape(&content, character, next);
        let mut size = escaped_units(character, escape);
        if count + size > MAX_UNITS {
            result.push(message(content));
            content = prefix.clone();
            count = prefix_units;
            // A chunk boundary can turn an ordinary hyphen/hash into a block marker.
            escape = needs_escape(&content, character, next);
            size = escaped_units(character, escape);
        }
        escape_character(&mut content, character, escape);
        count += size;
    }
    if count > prefix_units {
        result.push(message(content));
    }
    result
}

struct Frame {
    end: TagEnd,
    open: String,
    close: String,
    overhead: usize,
}

/// Parse once, then close and reopen active formatting at message boundaries.
/// Reserve all closing delimiters before admitting a Unicode scalar or escape.
#[derive(Default)]
struct Markdown {
    content: String,
    count: usize,
    closing: usize,
    frames: Vec<Frame>,
    messages: Vec<Rendered>,
    has_text: bool,
    seen_text: bool,
    pending_breaks: usize,
    trailing_breaks: usize,
}

impl Markdown {
    fn flush(&mut self) {
        if !self.has_text {
            return;
        }
        for frame in self.frames.iter().rev() {
            self.content.push_str(&frame.close);
        }
        self.messages
            .push(message(std::mem::take(&mut self.content)));
        self.count = 0;
        for frame in &self.frames {
            self.content.push_str(&frame.open);
            self.count += units(&frame.open);
        }
        self.has_text = false;
    }

    fn begin(&mut self, end: TagEnd, open: String, close: String) {
        self.breaks();
        let overhead = units(&open) + units(&close);
        // Pathological nesting must not consume the entire message budget.
        // Keep its text literal rather than creating an unrenderable envelope.
        if self
            .frames
            .iter()
            .map(|frame| frame.overhead)
            .sum::<usize>()
            + overhead
            > MAX_UNITS / 2
        {
            self.frames.push(Frame {
                end,
                open: String::new(),
                close: String::new(),
                overhead: 0,
            });
            return;
        }
        if self.count + self.closing + overhead + 4 > MAX_UNITS {
            self.flush();
        }
        self.count += units(&open);
        self.closing += units(&close);
        self.content.push_str(&open);
        self.frames.push(Frame {
            end,
            open,
            close,
            overhead,
        });
    }

    fn end(&mut self, end: TagEnd) {
        if let Some(frame) = self.frames.pop_if(|frame| frame.end == end) {
            self.content.push_str(&frame.close);
            self.count += units(&frame.close);
            self.closing -= units(&frame.close);
        }
    }

    fn separate(&mut self, count: usize) {
        self.pending_breaks = self.pending_breaks.max(count);
    }

    fn breaks(&mut self) {
        let count = self.pending_breaks;
        self.pending_breaks = 0;
        if self.seen_text {
            for _ in self.trailing_breaks..count {
                self.character('\n', false, None);
            }
        }
    }

    fn character(&mut self, character: char, raw: bool, next: Option<char>) {
        let mut escape = !raw && needs_escape(&self.content, character, next);
        let mut size = escaped_units(character, escape);
        if self.count + self.closing + size > MAX_UNITS {
            self.flush();
            escape = !raw && needs_escape(&self.content, character, next);
            size = escaped_units(character, escape);
        }
        escape_character(&mut self.content, character, escape);
        self.count += size;
        self.has_text = true;
        self.seen_text = true;
        self.trailing_breaks = if character == '\n' {
            self.trailing_breaks + 1
        } else {
            0
        };
    }

    fn text(&mut self, text: &str, raw: bool) {
        self.text_followed_by(text, raw, None);
    }

    fn text_followed_by(&mut self, text: &str, raw: bool, following: Option<char>) {
        if !text.is_empty() {
            self.breaks();
            let mut characters = text.chars().peekable();
            while let Some(character) = characters.next() {
                self.character(character, raw, characters.peek().copied().or(following));
            }
        }
    }

    fn code(&mut self, text: &str, language: Option<&str>) {
        let block = language.is_some();
        // Discord has no general-purpose escaping within code. A source fence
        // containing a triple backtick is safely represented as literal text.
        // Inline backticks likewise must never break out into executable markup.
        if (block && text.contains("```")) || (!block && text.contains('`')) {
            self.text(text, false);
            return;
        }
        let open = if let Some(language) = language {
            let language: String = language
                .chars()
                .take(64)
                .take_while(|character| {
                    character.is_ascii_alphanumeric()
                        || matches!(character, '_' | '-' | '+' | '.' | '#')
                })
                .collect();
            format!("```{language}\n")
        } else {
            "`".into()
        };
        self.begin(
            TagEnd::CodeBlock,
            open,
            if block { "\n```" } else { "`" }.into(),
        );
        self.text(text, true);
        self.end(TagEnd::CodeBlock);
    }
}

fn link_target(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once(':')?;
    if !["https", "http", "mailto"]
        .iter()
        .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
        || url.chars().any(char::is_control)
    {
        return None;
    }
    // Percent-encode syntax delimiters instead of letting a destination close
    // the link or introduce a mention. The resulting target retains URL meaning.
    let mut target = String::with_capacity(url.len().min(512));
    let mut count = 0;
    for character in url.chars() {
        let encoded = match character {
            ' ' => Some("%20"),
            '(' => Some("%28"),
            ')' => Some("%29"),
            '<' => Some("%3C"),
            '>' => Some("%3E"),
            '\\' => Some("%5C"),
            _ => None,
        };
        count += encoded.map_or_else(|| character.len_utf16(), str::len);
        if count > 512 {
            return None;
        }
        if let Some(encoded) = encoded {
            target.push_str(encoded);
        } else {
            target.push(character);
        }
    }
    Some(target)
}

fn markdown(text: &str) -> Vec<Rendered> {
    let mut out = Markdown::default();
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut links: Vec<Option<String>> = Vec::new();
    let mut code: Option<(String, String)> = None;
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    let mut events = Parser::new_ext(text, options).peekable();
    while let Some(event) = events.next() {
        match event {
            Event::Start(tag) => {
                let end = tag.to_end();
                match tag {
                    Tag::Strong | Tag::Heading { .. } => out.begin(end, "**".into(), "**".into()),
                    Tag::Emphasis => out.begin(end, "_".into(), "_".into()),
                    Tag::Strikethrough => out.begin(end, "~~".into(), "~~".into()),
                    Tag::CodeBlock(kind) => {
                        out.separate(if lists.is_empty() { 2 } else { 1 });
                        let language = match kind {
                            CodeBlockKind::Fenced(info) => {
                                info.split_whitespace().next().unwrap_or("").to_owned()
                            }
                            CodeBlockKind::Indented => String::new(),
                        };
                        code = Some((language, String::new()));
                    }
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                        if let Some(url) = link_target(&dest_url) {
                            out.begin(end, "[".into(), format!("]({url})"));
                            links.push(None);
                        } else {
                            links.push(Some(dest_url.into_string()));
                        }
                    }
                    Tag::BlockQuote(_) => {
                        out.separate(2);
                        out.text("> ", false);
                    }
                    Tag::List(first) => {
                        out.separate(if lists.is_empty() { 2 } else { 1 });
                        lists.push(first);
                    }
                    Tag::Item => {
                        out.separate(1);
                        for _ in 1..lists.len() {
                            out.text("  ", false);
                        }
                        if let Some(Some(next)) = lists.last_mut() {
                            out.text(&format!("{next}. "), false);
                            *next = next.saturating_add(1);
                        } else {
                            out.text("- ", false);
                        }
                    }
                    Tag::Table(_) => out.separate(2),
                    Tag::TableHead | Tag::TableRow => out.separate(1),
                    _ => {}
                }
            }
            Event::End(end) => {
                if end == TagEnd::CodeBlock
                    && let Some((language, body)) = code.take()
                {
                    out.code(&body, Some(&language));
                }
                out.end(end);
                match end {
                    TagEnd::Paragraph | TagEnd::CodeBlock | TagEnd::HtmlBlock => {
                        out.separate(if lists.is_empty() { 2 } else { 1 });
                    }
                    TagEnd::Heading(_) | TagEnd::BlockQuote(_) | TagEnd::Table => out.separate(2),
                    TagEnd::Item | TagEnd::TableRow | TagEnd::TableHead => out.separate(1),
                    TagEnd::TableCell => out.text(" | ", false),
                    TagEnd::List(_) => {
                        lists.pop();
                        out.separate(if lists.is_empty() { 2 } else { 1 });
                    }
                    TagEnd::Link | TagEnd::Image => {
                        if let Some(Some(url)) = links.pop() {
                            out.text(&format!(" ({url})"), false);
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                if let Some((_, body)) = &mut code {
                    body.push_str(&text);
                } else {
                    // CommonMark may split an escaped list delimiter from the
                    // whitespace following it into a separate text event.
                    let following = match events.peek() {
                        Some(Event::Text(text) | Event::Html(text) | Event::InlineHtml(text)) => {
                            text.chars().next()
                        }
                        Some(Event::SoftBreak | Event::HardBreak) => Some('\n'),
                        _ => None,
                    };
                    out.text_followed_by(&text, false, following);
                }
            }
            Event::Code(text) => out.code(&text, None),
            Event::SoftBreak | Event::HardBreak => out.text("\n", false),
            Event::Rule => {
                out.separate(2);
                out.text("---", false);
                out.separate(2);
            }
            Event::TaskListMarker(done) => out.text(if done { "[x] " } else { "[ ] " }, false),
            Event::FootnoteReference(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
                out.text(&text, false)
            }
        }
    }
    out.flush();
    out.messages
}

pub(super) fn render(text: &str, format: Format) -> Vec<Rendered> {
    let (messages, question) = match format {
        Format::Markdown => return markdown(text),
        Format::Plain => (
            literal(text, ""),
            text.starts_with(super::super::QUESTION_REPLY_PREFIX),
        ),
        Format::Question => (literal(text, super::super::QUESTION_PREFIX), true),
    };
    messages
        .into_iter()
        .map(|mut message| {
            let Value::Array(mut children) = message.payload["components"].take() else {
                unreachable!("renderer always constructs a component array");
            };
            if question {
                children.push(native::text(native::QUESTION_MARKER));
            }
            message.payload["components"] = json!([native::container(
                children,
                if question { Some(0xF59E0B) } else { None },
            )]);
            message
        })
        .collect()
}

pub(super) fn render_progress(text: &str) -> Rendered {
    let mut content = String::new();
    let mut count = 0;
    let mut start = text.len();
    for (index, character) in text.char_indices().rev() {
        // Bound the tail before its new line-start context is known. Each scalar
        // needs at most one escape; ordinary punctuation needs none.
        let escape = matches!(
            character,
            '\\' | '*' | '_' | '~' | '`' | '|' | '[' | ']' | '<' | '#' | '-' | '>' | '.'
        );
        let size = escaped_units(character, escape);
        if count + size > MAX_UNITS {
            break;
        }
        count += size;
        start = index;
    }
    let mut characters = text[start..].chars().peekable();
    while let Some(character) = characters.next() {
        let escape = needs_escape(&content, character, characters.peek().copied());
        escape_character(&mut content, character, escape);
    }
    native::message(vec![native::container(
        vec![native::text(content)],
        Some(0x3B82F6),
    )])
}

fn label(text: &str, index: usize) -> String {
    if units(text) <= 80 {
        return text.to_owned();
    }
    // A stable ordinal prevents equally truncated labels from becoming
    // indistinguishable; callback tokens themselves are never truncated.
    let suffix = format!("… [{}]", index + 1);
    let budget = 80 - units(&suffix);
    let mut count = 0;
    let mut label = String::new();
    for character in text.chars() {
        if count + character.len_utf16() > budget {
            break;
        }
        count += character.len_utf16();
        label.push(character);
    }
    label.push_str(&suffix);
    label
}

/// Convert only the router's normalized keyboard, never arbitrary Discord JSON.
pub(super) fn components(markup: &Value) -> Result<Value> {
    let object = markup
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("Invalid question keyboard"))?;
    ensure!(object.len() == 1, "Invalid question keyboard fields");
    let rows = object
        .get("inline_keyboard")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("Invalid question keyboard rows"))?;
    ensure!(rows.len() <= 32, "Too many question keyboard rows");
    let mut buttons = Vec::new();
    let mut tokens = HashSet::new();
    for row in rows {
        let row = row
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Invalid question keyboard row"))?;
        ensure!(!row.is_empty(), "Empty question keyboard row");
        for button in row {
            ensure!(buttons.len() < 32, "Too many question controls");
            let button = button
                .as_object()
                .ok_or_else(|| anyhow::anyhow!("Invalid question control"))?;
            ensure!(button.len() == 2, "Invalid question control fields");
            let text = button
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("Invalid question control label"))?;
            let token = button
                .get("callback_data")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("Invalid question callback"))?;
            ensure!(
                !text.trim().is_empty() && !text.chars().any(char::is_control),
                "Invalid question control label"
            );
            ensure!(
                !token.is_empty()
                    && units(token) <= 100
                    && !token.chars().any(char::is_control)
                    && token != SELECT_ID,
                "Invalid question callback"
            );
            ensure!(tokens.insert(token), "Duplicate question callback");
            buttons.push((label(text, buttons.len()), token));
        }
    }
    let mut result = Vec::new();
    let mut remaining = buttons.as_slice();
    if buttons.len() > 25 {
        let options: Vec<_> = buttons[..25]
            .iter()
            .map(|(label, token)| json!({"label": label, "value": token}))
            .collect();
        result.push(json!({"type": 1, "components": [{
            "type": 3, "custom_id": SELECT_ID,
            "placeholder": "Choose an option or action", "min_values": 1, "max_values": 1,
            "options": options,
        }]}));
        remaining = &buttons[25..];
    }
    for row in remaining.chunks(5) {
        let controls: Vec<_> = row
            .iter()
            .map(
                |(label, token)| json!({"type": 2, "style": 2, "label": label, "custom_id": token}),
            )
            .collect();
        result.push(json!({"type": 1, "components": controls}));
    }
    Ok(Value::Array(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(rendered: &Rendered) -> &str {
        fn first_text(value: &Value) -> Option<&str> {
            if value["type"] == 10 {
                return value["content"].as_str();
            }
            value["components"].as_array()?.iter().find_map(first_text)
        }
        first_text(&rendered.payload).unwrap()
    }

    fn unescape(text: &str) -> String {
        let mut result = String::new();
        let mut characters = text.chars().peekable();
        while let Some(character) = characters.next() {
            if character == '\\'
                && characters.peek().is_some_and(|next| {
                    matches!(
                        next,
                        '\\' | '*'
                            | '_'
                            | '~'
                            | '`'
                            | '|'
                            | '['
                            | ']'
                            | '<'
                            | '#'
                            | '-'
                            | '>'
                            | '.'
                    )
                })
            {
                result.push(characters.next().unwrap());
            } else {
                result.push(character);
            }
        }
        result
    }

    #[test]
    fn long_unicode_fences_reopen_with_language_and_preserve_body() {
        let body = format!("{}\n", "🦀 x = 1;\n".repeat(800));
        let source = format!("```rust\n{body}```");
        let rendered = render(&source, Format::Markdown);
        assert!(rendered.len() > 2);
        let recovered: String = rendered
            .iter()
            .map(|part| {
                let text = content(part);
                assert!(units(text) <= MAX_UNITS);
                text.strip_prefix("```rust\n")
                    .unwrap()
                    .strip_suffix("\n```")
                    .unwrap()
            })
            .collect();
        assert_eq!(recovered, body);
    }

    #[test]
    fn bold_links_keep_whole_document_context_across_chunks() {
        let body = "🦀safe".repeat(800);
        let source = format!("[**{body}**](https://example.com/path)");
        let rendered = render(&source, Format::Markdown);
        let recovered: String = rendered
            .iter()
            .map(|part| {
                let text = content(part);
                assert!(units(text) <= MAX_UNITS);
                text.strip_prefix("[**")
                    .unwrap()
                    .strip_suffix("**](https://example.com/path)")
                    .unwrap()
            })
            .collect();
        assert_eq!(recovered, body);
    }

    #[test]
    fn literal_snapshots_and_questions_preserve_markup_and_mentions() {
        let source = "@everyone <@123> <@&456> <#789> **bold** _italic_ ||secret|| ```rust\n\\ [link](https://example.com)\n# heading\n🦀".repeat(100);
        for format in [Format::Plain, Format::Question] {
            let rendered = render(&source, format);
            let mut recovered = String::new();
            for part in &rendered {
                let text = content(part);
                assert!(units(text) <= MAX_UNITS);
                assert_eq!(part.payload["allowed_mentions"], json!({"parse": []}));
                assert_eq!(part.payload["flags"], native::FLAG | 4);
                assert!(part.payload.get("content").is_none());
                assert!(part.payload.get("embeds").is_none());
                for (index, _) in text.match_indices('<') {
                    assert!(text[..index].ends_with('\\'));
                }
                assert!(!text.contains("```"));
                let decoded = unescape(text);
                recovered.push_str(if matches!(format, Format::Question) {
                    decoded
                        .strip_prefix(super::super::super::QUESTION_PREFIX)
                        .unwrap()
                } else {
                    &decoded
                });
            }
            assert_eq!(recovered, source);
        }
    }

    #[test]
    fn ordinary_notices_do_not_display_punctuation_backslashes() {
        for source in [
            "This update could not be completed and will not be replayed. If input, interrupt, shutdown, topic deletion, or delivery was attempted, its outcome may be uncertain. Inspect the agent terminal before retrying; unresolved topics remain blocked.",
            "This agent topic is blocked by an uncertain operation or superseded identity. Nothing was sent. Inspect its terminal and messaging state before recovery.",
            "Image attachments could not be safely loaded. This reply's text is preserved; no images from it were sent. Use /photo with an exact local image path to request a file explicitly.",
            "Discord HTTP failure (500); not retried; outcome may be uncertain",
            "Version 1.2, src/main.rs: failed; re-check it! a + b = c @here",
        ] {
            for format in [Format::Plain, Format::Markdown] {
                let rendered = render(source, format);
                assert_eq!(rendered.iter().map(content).collect::<String>(), source);
            }
            let question = render(source, Format::Question);
            assert_eq!(
                content(&question[0]),
                format!("{}{source}", super::super::super::QUESTION_PREFIX)
            );
            assert_eq!(content(&render_progress(source)), source);
        }
    }

    #[test]
    fn literal_block_markers_stay_text_on_every_line() {
        let source = "# heading\n## heading\n-# subtext\n  - item\n* item\n1. item\n  23. item\n> quote\n>>> quote\n[link](https://example.com)\n**bold** __underline__ ~~strike~~ ||spoiler|| `code`\nC:\\temp\\file";
        let rendered = render(source, Format::Plain);
        let text = content(&rendered[0]);
        assert_eq!(unescape(text), source);
        for marker in [
            "\\# heading",
            "\\## heading",
            "\\-# subtext",
            "  \\- item",
            "\\* item",
            "1\\. item",
            "  23\\. item",
            "\\> quote",
            "\\>>> quote",
            "\\[link\\](https://example.com)",
            "\\*\\*bold\\*\\*",
            "\\_\\_underline\\_\\_",
            "\\~\\~strike\\~\\~",
            "\\|\\|spoiler\\|\\|",
            "\\`code\\`",
        ] {
            assert!(text.contains(marker), "{marker}");
        }
        assert_eq!(unescape(r"ordinary\q\;"), r"ordinary\q\;");
    }

    #[test]
    fn chunk_boundaries_cannot_activate_block_syntax_or_split_escapes() {
        for suffix in [
            "- item",
            "# heading",
            "> quote",
            "1. item",
            "**bold**",
            "\\🦀",
        ] {
            for padding in [MAX_UNITS - 2, MAX_UNITS - 1, MAX_UNITS] {
                let source = format!("{}{suffix}", "x".repeat(padding));
                for format in [Format::Plain, Format::Question] {
                    let rendered = render(&source, format);
                    let mut recovered = String::new();
                    for part in &rendered {
                        let text = content(part);
                        assert!(units(text) <= MAX_UNITS);
                        let body = if matches!(format, Format::Question) {
                            text.strip_prefix(super::super::super::QUESTION_PREFIX)
                                .unwrap()
                        } else {
                            text
                        };
                        assert!(!body.starts_with("- "));
                        assert!(!body.starts_with("# "));
                        assert!(!body.starts_with("> "));
                        assert!(!body.starts_with("1. "));
                        recovered.push_str(&unescape(body));
                    }
                    assert_eq!(recovered, source);
                }
            }
        }
    }

    #[test]
    fn question_prefixes_remain_exact_across_chunks() {
        let prefix = super::super::super::QUESTION_REPLY_PREFIX;
        let source = format!("{prefix}Write a note, or /cancel.");
        assert_eq!(content(&render(&source, Format::Plain)[0]), source);
        let question = render(&"*literal* 🦀".repeat(400), Format::Question);
        for part in question {
            assert!(content(&part).starts_with(super::super::super::QUESTION_PREFIX));
            assert!(units(content(&part)) <= MAX_UNITS);
        }
    }

    #[test]
    fn rich_questions_remain_recognizable_after_controls_are_removed() {
        for (source, format) in [
            (
                "Which **literal** option? /cancel".to_owned(),
                Format::Question,
            ),
            (
                format!(
                    "{}Write a note.",
                    super::super::super::QUESTION_REPLY_PREFIX
                ),
                Format::Plain,
            ),
        ] {
            let mut rendered = render(&source, format).remove(0);
            let body = content(&rendered).to_owned();
            let rows = components(&keyboard(32)).unwrap();
            rendered.payload["components"][0]["components"]
                .as_array_mut()
                .unwrap()
                .extend(rows.as_array().unwrap().iter().cloned());
            let clean = native::message(native::without_controls(&rendered.payload).unwrap());
            let visible = native::text_content(&clean.payload).unwrap();
            assert!(visible.starts_with(&body));
            assert!(visible.ends_with(native::QUESTION_MARKER));
            assert!(units(&visible) <= native::MAX_TEXT_UNITS);
            assert_eq!(clean.payload["allowed_mentions"], json!({"parse": []}));
            assert_eq!(clean.payload["flags"], native::FLAG | 4);
            assert!(clean.payload.get("content").is_none());
            assert!(clean.payload.get("embeds").is_none());
        }
    }

    #[test]
    fn markdown_literal_text_does_not_reactivate_escaped_block_markers() {
        for (source, visible, protected) in [
            (r"\# heading", "# heading", r"\# heading"),
            (r"\- item", "- item", r"\- item"),
            (r"1\. item", "1. item", r"1\. item"),
            (r"\> quote", "> quote", r"\> quote"),
            (
                r"\[link](https://example.com)",
                "[link](https://example.com)",
                r"\[link\]",
            ),
        ] {
            let rendered = render(source, Format::Markdown);
            let text = rendered.iter().map(content).collect::<String>();
            assert_eq!(unescape(&text), visible);
            assert!(text.contains(protected));
        }
    }

    #[test]
    fn progress_keeps_latest_literal_tail_without_controls() {
        let source = format!("{}latest **@everyone** 🦀", "old ".repeat(2000));
        let rendered = render_progress(&source);
        let decoded = unescape(content(&rendered));
        assert!(source.ends_with(&decoded));
        assert!(decoded.ends_with("latest **@everyone** 🦀"));
        assert_eq!(units(content(&rendered)), MAX_UNITS);
        assert_eq!(
            native::text_content(
                &native::message(native::without_controls(&rendered.payload).unwrap()).payload
            ),
            native::text_content(&rendered.payload),
        );
    }

    #[test]
    fn progress_preserves_literal_text_and_full_unicode_budget() {
        for (source, expected) in [
            (
                "# heading\n1. item\n**literal** <tag> 🦀".to_owned(),
                "\\# heading\n1\\. item\n\\*\\*literal\\*\\* \\<tag> 🦀".to_owned(),
            ),
            (
                format!("{}🦀", "x".repeat(MAX_UNITS - 2)),
                format!("{}🦀", "x".repeat(MAX_UNITS - 2)),
            ),
            (
                format!("old🦀{}", "x".repeat(MAX_UNITS - 1)),
                "x".repeat(MAX_UNITS - 1),
            ),
        ] {
            let rendered = render_progress(&source);
            assert_eq!(content(&rendered), expected);
            assert!(source.ends_with(&unescape(content(&rendered))));
            assert!(units(content(&rendered)) <= MAX_UNITS);
        }
    }

    #[test]
    fn code_cannot_break_out_and_unsafe_links_stay_literal() {
        let rendered = render(
            "````text\n``` @everyone **unsafe**\n````\n\n[x](javascript:alert)",
            Format::Markdown,
        );
        let text = rendered.iter().map(content).collect::<String>();
        assert!(!text.contains("```"));
        assert!(!text.contains("](javascript:"));
        assert!(unescape(&text).contains("``` @everyone **unsafe**"));
        assert!(unescape(&text).contains("javascript:alert"));
    }

    fn keyboard(count: usize) -> Value {
        json!({"inline_keyboard": (0..count).map(|index| vec![json!({
            "text": format!("Choice {}", index + 1), "callback_data": format!("q:nonce:0:pick-0:{index}")
        })]).collect::<Vec<_>>()})
    }

    #[test]
    fn maximum_menu_preserves_all_tokens_and_valid_component_limits() {
        for count in [1, 25, 26, 32] {
            let markup = keyboard(count);
            let rendered = components(&markup).unwrap();
            let rows = rendered.as_array().unwrap();
            assert!(rows.len() <= 5);
            let mut actual = Vec::new();
            let mut ids = HashSet::new();
            for row in rows {
                let controls = row["components"].as_array().unwrap();
                assert!(controls.len() <= 5);
                for control in controls {
                    assert!(ids.insert(control["custom_id"].as_str().unwrap()));
                    if control["type"] == 3 {
                        assert_eq!(controls.len(), 1);
                        assert_eq!(control["custom_id"], SELECT_ID);
                        assert_eq!(control["max_values"], 1);
                        let options = control["options"].as_array().unwrap();
                        assert!(options.len() <= 25);
                        actual.extend(
                            options
                                .iter()
                                .map(|option| option["value"].as_str().unwrap()),
                        );
                    } else {
                        assert!(units(control["label"].as_str().unwrap()) <= 80);
                        actual.push(control["custom_id"].as_str().unwrap());
                    }
                }
            }
            let expected: Vec<_> = markup["inline_keyboard"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row[0]["callback_data"].as_str().unwrap())
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn maximum_native_question_keeps_choices_and_every_action() {
        use crate::interactive::{Question, QuestionItem, QuestionOption};
        use crate::messaging::questions::Draft;

        let question = Question {
            id: "0123456789abcdef0123456789abcdef".into(),
            questions: (0..16)
                .map(|page| QuestionItem {
                    id: format!("page-{page}"),
                    question: "Choose **literally** @everyone".into(),
                    header: None,
                    options: (0..16)
                        .map(|option| QuestionOption {
                            label: format!("Choice {}", option + 1),
                            description: None,
                            preview: None,
                        })
                        .collect(),
                    multi: true,
                    recommended: None,
                    custom: true,
                })
                .collect(),
        };
        let mut draft = Draft::new(question, "omp").unwrap();
        let (_, first) = draft.render().unwrap();
        let done = first["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row.as_array().unwrap())
            .find(|button| button["text"] == "Done")
            .unwrap()["callback_data"]
            .as_str()
            .unwrap();
        draft.callback(done).unwrap();
        let (text, markup) = draft.render().unwrap();
        let rendered = components(&markup).unwrap();
        let controls: Vec<_> = rendered
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row["components"].as_array().unwrap())
            .collect();
        assert_eq!(controls.len(), 21);
        for action in [
            "Other / custom",
            "Add / edit note",
            "Done",
            "Back",
            "Cancel",
        ] {
            assert!(controls.iter().any(|button| button["label"] == action));
        }
        let expected: Vec<_> = markup["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row.as_array().unwrap())
            .map(|button| button["callback_data"].as_str().unwrap())
            .collect();
        let actual: Vec<_> = controls
            .iter()
            .map(|button| button["custom_id"].as_str().unwrap())
            .collect();
        assert_eq!(actual, expected);
        let literal_text: String = render(&text, Format::Question)
            .iter()
            .map(|part| unescape(content(part)))
            .collect();
        assert!(literal_text.contains("Choose **literally** @everyone"));
    }

    #[test]
    fn long_unicode_labels_remain_distinguishable_without_changing_tokens() {
        let mut markup = keyboard(2);
        for index in 0..2 {
            markup["inline_keyboard"][index][0]["text"] = json!("🦀".repeat(100));
        }
        let rendered = components(&markup).unwrap();
        let controls = rendered[0]["components"].as_array().unwrap();
        assert_ne!(controls[0]["label"], controls[1]["label"]);
        for (index, control) in controls.iter().enumerate() {
            assert!(units(control["label"].as_str().unwrap()) <= 80);
            assert_eq!(
                control["custom_id"],
                markup["inline_keyboard"][index][0]["callback_data"]
            );
        }
    }

    #[test]
    fn malformed_or_ambiguous_controls_fail_closed() {
        for malformed in [
            json!(null),
            json!({}),
            json!({"inline_keyboard": [null]}),
            json!({"inline_keyboard": [[]]}),
            json!({"inline_keyboard": [[{"text": "x", "url": "https://example.com"}]]}),
            keyboard(33),
        ] {
            assert!(components(&malformed).is_err());
        }
        for token in [
            String::new(),
            "x".repeat(101),
            "bad\ncallback".into(),
            SELECT_ID.into(),
        ] {
            let mut markup = keyboard(1);
            markup["inline_keyboard"][0][0]["callback_data"] = json!(token);
            assert!(components(&markup).is_err());
        }
        let mut duplicate = keyboard(2);
        duplicate["inline_keyboard"][1][0]["callback_data"] =
            duplicate["inline_keyboard"][0][0]["callback_data"].clone();
        assert!(components(&duplicate).is_err());
        assert_eq!(
            components(&json!({"inline_keyboard": []})).unwrap(),
            json!([])
        );
    }
}
