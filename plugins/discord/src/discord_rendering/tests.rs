use super::*;
use vendetta_chat_router::testing::*;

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
                    '\\' | '*' | '_' | '~' | '`' | '|' | '[' | ']' | '<' | '#' | '-' | '>' | '.'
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
    use crate::questions::Draft;
    use vendetta_protocol::{Question, QuestionItem, QuestionOption};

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

#[test]
fn someone_elses_words_keep_no_live_mention_link_or_markup() {
    let mut card = crate::StyledText::default();
    card.push_code("@everyone Release");
    card.push(" asks for a secret\nReason, in the agent's words: ");
    card.push_code("<@123> see https://evil.example **now** [x](https://evil.example)");
    let parts = render_styled(&card);
    assert_eq!(parts.len(), 1);
    assert_eq!(
        content(&parts[0]),
        "\\@everyone Release asks for a secret\nReason, in the agent's words: \
         \\<\\@123> see https\\://evil.example \\*\\*now\\*\\* \\[x\\](https\\://evil.example)"
    );
    // The owner-facing words keep their colon.
    assert!(content(&parts[0]).contains("words: "));
}

#[test]
fn secret_card_buttons_are_routed_controls() {
    use crate::discord::callback_data;
    let token = "0123456789abcdef0123456789abcdef";
    for action in ["session", "once", "project", "always", "deny"] {
        assert!(callback_data(&format!("k:{token}:{action}")));
    }
    assert!(!callback_data(&format!("k:{token}:yolo")));
    assert!(!callback_data("k:short:once"));
    assert!(!callback_data(&format!("k:{token}:once:0")));
}
