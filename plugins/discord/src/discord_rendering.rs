use super::super::discord_components as native;
use super::super::{Format, Rendered};
use anyhow::{Result, ensure};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};
use std::collections::HashSet;

const MAX_UNITS: usize = 2000;
pub(super) const SELECT_ID: &str = "vendetta:select";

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
    literal_quoting(text, prefix, &[])
}

/// [`literal`], with `quoted` UTF-16 ranges of someone else's words whose
/// mentions and links are escaped too, so none is live.
fn literal_quoting(text: &str, prefix: &str, quoted: &[(usize, usize)]) -> Vec<Rendered> {
    let prefix = escaped(prefix);
    let prefix_units = units(&prefix);
    let mut content = prefix.clone();
    let mut count = prefix_units;
    let mut result = Vec::new();
    let mut characters = text.chars().peekable();
    let mut offset = 0;
    while let Some(character) = characters.next() {
        let next = characters.peek().copied();
        // `@everyone`, and a link's `://`, are live unless escaped.
        let quoting = matches!(character, '@' | ':')
            && quoted
                .iter()
                .any(|&(start, end)| start <= offset && offset < end);
        offset += character.len_utf16();
        let mut escape = quoting || needs_escape(&content, character, next);
        let mut size = escaped_units(character, escape);
        if count + size > MAX_UNITS {
            result.push(message(content));
            content = prefix.clone();
            count = prefix_units;
            // A chunk boundary can turn an ordinary hyphen/hash into a block marker.
            escape = quoting || needs_escape(&content, character, next);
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

/// Literal text whose `code` ranges are someone else's words, in plain
/// messages' containers.
pub(super) fn render_styled(text: &super::super::StyledText) -> Vec<Rendered> {
    contained(literal_quoting(&text.text, "", &text.code), false)
}

fn contained(messages: Vec<Rendered>, question: bool) -> Vec<Rendered> {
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

pub(super) fn render(text: &str, format: Format) -> Vec<Rendered> {
    let (messages, question) = match format {
        Format::Markdown => return markdown(text),
        Format::Plain => (
            literal(text, ""),
            text.starts_with(super::super::QUESTION_REPLY_PREFIX),
        ),
        Format::Question => (literal(text, super::super::QUESTION_PREFIX), true),
    };
    contained(messages, question)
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
#[path = "discord_rendering/tests.rs"]
mod tests;
