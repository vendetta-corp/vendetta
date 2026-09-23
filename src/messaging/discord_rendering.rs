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

fn escaped_units(character: char) -> usize {
    character.len_utf16() + usize::from(character.is_ascii_punctuation())
}

fn escape_character(out: &mut String, character: char) {
    if character.is_ascii_punctuation() {
        out.push('\\');
    }
    out.push(character);
}

fn escaped(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for character in text.chars() {
        escape_character(&mut result, character);
    }
    result
}

fn message(content: String) -> Rendered {
    Rendered {
        payload: json!({
            "content": content,
            "allowed_mentions": {"parse": []},
            "flags": 4,
        }),
    }
}

fn literal(text: &str, prefix: &str) -> Vec<Rendered> {
    let prefix = escaped(prefix);
    let prefix_units = units(&prefix);
    let mut content = prefix.clone();
    let mut count = prefix_units;
    let mut result = Vec::new();
    for character in text.chars() {
        let size = escaped_units(character);
        if count + size > MAX_UNITS {
            result.push(message(content));
            content = prefix.clone();
            count = prefix_units;
        }
        escape_character(&mut content, character);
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
                self.character('\n', false);
            }
        }
    }

    fn character(&mut self, character: char, raw: bool) {
        let size = if raw {
            character.len_utf16()
        } else {
            escaped_units(character)
        };
        if self.count + self.closing + size > MAX_UNITS {
            self.flush();
        }
        if raw {
            self.content.push(character);
        } else {
            escape_character(&mut self.content, character);
        }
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
        if !text.is_empty() {
            self.breaks();
            for character in text.chars() {
                self.character(character, raw);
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
    for event in Parser::new_ext(text, options) {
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
                    out.text(&text, false);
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
    match format {
        Format::Markdown => markdown(text),
        Format::Plain => literal(text, ""),
        Format::Question => literal(text, super::super::QUESTION_PREFIX),
    }
}

pub(super) fn render_progress(text: &str) -> Rendered {
    const HEADER: &str = "Agent is running.\n\n";
    let mut content = escaped(HEADER);
    let mut count = units(&content);
    let mut start = text.len();
    for (index, character) in text.char_indices().rev() {
        let size = escaped_units(character);
        if count + size > MAX_UNITS {
            break;
        }
        count += size;
        start = index;
    }
    for character in text[start..].chars() {
        escape_character(&mut content, character);
    }
    message(content)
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
        rendered.payload["content"].as_str().unwrap()
    }

    fn unescape(text: &str) -> String {
        let mut result = String::new();
        let mut characters = text.chars();
        while let Some(character) = characters.next() {
            result.push(if character == '\\' {
                characters.next().unwrap()
            } else {
                character
            });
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
                assert_eq!(part.payload["flags"], 4);
                assert!(!text.contains("<@"));
                for (index, _) in text.match_indices('@') {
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
    fn progress_keeps_latest_literal_tail_without_controls() {
        let source = format!("{}latest **@everyone** 🦀", "old ".repeat(2000));
        let rendered = render_progress(&source);
        let decoded = unescape(content(&rendered));
        let tail = decoded.strip_prefix("Agent is running.\n\n").unwrap();
        assert!(source.ends_with(tail));
        assert!(tail.ends_with("latest **@everyone** 🦀"));
        assert!(units(content(&rendered)) <= MAX_UNITS);
        assert!(rendered.payload.get("components").is_none());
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
