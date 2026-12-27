//! Tests for Telegram markdown rendering, entities, and progress views.

use super::*;
use vendetta_chat_router::testing::*;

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
    let rendered =
        render_progress("You’re right—at **30°**, they look upright. I’ll change them to **45°**.");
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
    vendetta_protocol::trim_progress(&mut text);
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

#[test]
fn a_progress_card_is_bold_lines_with_linked_items_and_literal_text() {
    let progress: crate::app_wire::Progress = serde_json::from_value(serde_json::json!({
        "id": "p", "rev": 1,
        "summary": {"done": 1, "total": 2, "active": 0, "pending": 1, "blocked": 0, "abandoned": 0},
        "phases": [
            {"name": "Build", "items": [{"id": "1", "text": "Fix *login* [x]", "status": "done",
                "link": {"link": "vendetta://conversation/33522299dc9eb0fab539d7973e50fc54"},
                "change": "vendetta://page/diff/change-ab12cd34"}]},
            {"name": "Release", "items": [{"id": "2", "text": "Ship_it", "status": "pending"}]},
        ],
    }))
    .unwrap();
    let card = |web| {
        let markdown = vendetta_chat_router::router::progress::card_markdown(
            &progress,
            |reference| {
                Some(format!(
                    "https://vendetta.example/?conversation={}",
                    reference.hash
                ))
            },
            web,
        );
        render(&markdown, Format::Markdown)
    };
    // Without the app's public URL a change has no web link.
    assert_eq!(
        card(None)[0].payload["text"],
        "Progress 1/2\n\nBuild\n✓ Fix *login* [x]\n\nRelease\n○ Ship_it"
    );
    let web = vendetta_protocol::WebClient::new("wss://vendetta.example:8443/v1", None);
    let rendered = card(web.as_ref());
    assert_eq!(rendered.len(), 1);
    assert_eq!(
        rendered[0].payload["text"],
        "Progress 1/2\n\nBuild\n✓ Fix *login* [x] changes\n\nRelease\n○ Ship_it"
    );
    assert_eq!(
        entity_text(&rendered[0], "bold"),
        ["Progress 1/2", "Build", "Release"]
    );
    assert_eq!(
        entity_text(&rendered[0], "text_link"),
        ["Fix *login* [x]", "changes"]
    );
    let links: Vec<&str> = rendered[0].payload["entities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entity| entity["url"].as_str())
        .collect();
    assert_eq!(
        links,
        [
            "https://vendetta.example/?conversation=33522299dc9eb0fab539d7973e50fc54",
            "https://vendetta.example:8443/#/p/diff/change-ab12cd34"
        ]
    );
}

#[test]
fn someone_elses_words_are_code_so_nothing_in_them_is_live() {
    let mut card = super::super::super::StyledText::default();
    card.push_code("@everyone Release");
    card.push(" asks for a secret\nReason, in the agent's words: ");
    card.push_code("/start https://evil.example #tag *bold* <b>x</b>");
    let chunks = render_styled(&card);
    assert_eq!(chunks.len(), 1);
    assert_eq!(joined(&chunks), card.text);
    assert_eq!(chunks[0].payload.get("parse_mode"), None);
    assert_eq!(
        entity_text(&chunks[0], "code"),
        [
            "@everyone Release",
            "/start https://evil.example #tag *bold* <b>x</b>"
        ]
    );
    assert!(
        chunks[0].payload["entities"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entity| entity["type"] == "code")
    );
}
