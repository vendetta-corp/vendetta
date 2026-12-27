//! What `fixtures/kit/markdown.json` cannot say: no scheme gets past the list, HTML stays text in
//! every block, a reply being typed never flickers, and no text takes more than its share of time.
use super::*;
use rustix::time::{ClockId, clock_gettime};
use std::time::Duration;

#[path = "../../examples/markdown_bench/hostile.rs"]
mod hostile;

fn paragraph(text: &str) -> Vec<TextRun> {
    match blocks(text).as_slice() {
        [Block::Paragraph { runs }] => runs.clone(),
        other => panic!("{text:?} is {other:?}"),
    }
}

/// Every run in the blocks, whatever holds it.
fn runs(blocks: &[Block], out: &mut Vec<TextRun>) {
    for block in blocks {
        match block {
            Block::Heading { runs, .. } | Block::Paragraph { runs } => out.extend(runs.clone()),
            Block::Quote { blocks, .. } => runs_of(blocks, out),
            Block::List { items, .. } => items.iter().for_each(|item| runs_of(&item.blocks, out)),
            Block::Table { header, rows } => {
                out.extend(
                    header
                        .iter()
                        .chain(rows.iter().flatten())
                        .flatten()
                        .cloned(),
                );
            }
            Block::Code { text, .. } => out.push(TextRun::plain(text)),
            Block::Tool { name, .. } => out.push(TextRun::plain(name)),
            Block::Rule => {}
        }
    }
}
use runs as runs_of;

fn said(text: &str) -> String {
    let mut out = Vec::new();
    runs(&blocks(text), &mut out);
    out.iter().map(|run| run.text.as_str()).collect()
}

fn links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    runs(&blocks(text), &mut out);
    out.into_iter().filter_map(|run| run.link).collect()
}

// MARK: Security

#[test]
fn only_listed_schemes_are_links() {
    for link in [
        "https://a.io",
        "HTTP://a.io",
        "mailto:a@b.io",
        "file:///tmp/a",
        "vendetta://settings",
    ] {
        assert_eq!(link_target(link), Some(link));
        assert_eq!(links(&format!("[x]({link})")), [link]);
        assert_eq!(links(&format!("![x]({link})")), [link]);
    }
    for link in [
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        "data:text/html,<b>",
        "vbscript:x",
        "blob:https://a.io/x",
        "view-source:https://a.io",
        "vendetta:x",
        "vendetta",
        "https",
        "https:",
        ":https://a.io",
        "/etc/passwd",
        "//a.io",
        "../a",
        "#a",
        "",
        "x-https://a.io",
        "java\0script:alert(1)",
        "\u{1}javascript:alert(1)",
        "java\nscript:alert(1)",
        "java\tscript:alert(1)",
        "https\n://a.io",
        "https://a.io\r\nx",
        "https://a.io/\u{7f}",
        "\u{a0}javascript:alert(1)",
        "ｊavascript:alert(1)",
    ] {
        assert_eq!(link_target(link), None, "{link:?}");
        for text in [
            format!("[x]({link})"),
            format!("[x](<{link}>)"),
            format!("![x]({link})"),
            format!("[x][r]\n\n[r]: {link}"),
            format!("[x][r]\n\n[r]: <{link}>"),
        ] {
            for found in links(&text) {
                let safe = ["https://", "http://", "mailto:", "file:"];
                assert!(
                    safe.iter().any(|s| found.starts_with(s)),
                    "{text:?}: {found:?}"
                );
            }
        }
    }
}

#[test]
fn a_scheme_spelled_out_of_sight_is_refused() {
    for text in [
        "[x](javascript&#58;alert(1))",
        "[x](javascript&colon;alert(1))",
        "[x](&#106;avascript:alert(1))",
        "[x](&#x6A;&#x61;vascript:alert(1))",
        "[x](java&#10;script:alert(1))",
        "[x](java&Tab;script:alert(1))",
        "[x](&#1;javascript:alert(1))",
        "[x](javascript\\:alert(1))",
        "[x](<  javascript:alert(1)>)",
        "<javascript:alert(1)>",
        "<data:text/html,x>",
        "[![x](javascript:a)](javascript:b)",
        "[x]: javascript:alert(1)\n\n[x]",
        "| [x](javascript:a) |\n|---|\n| <javascript:b> |",
        "`javascript:alert(1)`",
        "javascript:alert(1)",
        "javascript://a.io/%0aalert(1)",
    ] {
        assert_eq!(links(text), Vec::<String>::new(), "{text:?}");
        assert_eq!(inline(text).iter().find(|run| run.link.is_some()), None);
        assert_eq!(linked(text).iter().find(|run| run.link.is_some()), None);
    }
}

#[test]
fn html_is_text_in_every_block() {
    for html in [
        "<script>alert(1)</script>",
        "<img src=x onerror=\"alert(1)\">",
        "<a href='javascript:x'>",
        "<!-- a -->",
        "<?php x ?>",
        "<![CDATA[x]]>",
        "<!DOCTYPE html>",
        "</div>",
        "<svg/onload=x>",
        "<pre>",
        "<style>",
        "<key:value>",
        "<javascript:alert(1)>",
    ] {
        for text in [
            html.to_owned(),
            format!("a {html} b"),
            format!("# {html}"),
            format!("{html}\n==="),
            format!("- {html}"),
            format!("1. a\n\n   {html}"),
            format!("- [ ] {html}"),
            format!("> {html}"),
            format!("> [!NOTE]\n> {html}"),
            format!("| {html} |\n|---|\n| {html} |"),
            format!("**{html}**"),
            format!("`{html}`"),
            format!("```html\n{html}\n```"),
            format!("    {html}"),
            format!("[{html}](https://a.io)"),
        ] {
            assert!(said(&text).contains(html), "{text:?}: {:?}", blocks(&text));
        }
        // It holds nothing after it, and what it stands beside is Markdown.
        let after = blocks(&format!("{html}\n**b**\n\n# h"));
        assert!(matches!(&after[1..], [Block::Heading { .. }]), "{after:?}");
        let Block::Paragraph { runs } = &after[0] else {
            panic!("{after:?}")
        };
        assert!(runs.iter().any(|run| run.bold && run.text == "b"), "{html}");
    }
}

// MARK: Text

#[test]
fn an_address_keeps_its_marks_and_leaves_the_sentence_its_own() {
    for (text, link) in [
        ("see https://a.io/x_y_z.", "https://a.io/x_y_z"),
        ("(https://a.io/x_(y))", "https://a.io/x_(y)"),
        ("https://a.io/_a_/*b*/c", "https://a.io/_a_/*b*/c"),
        ("https://a.io/_a and b_", "https://a.io/_a"),
        ("**https://a.io/a**", "https://a.io/a"),
        ("https://a.io/?q=1&copy=2", "https://a.io/?q=1&copy=2"),
        ("https://a.io/a\\_b", "https://a.io/a_b"),
        ("\"https://a.io\"", "https://a.io"),
        ("| https://a.io/x |\n|---|", "https://a.io/x"),
        ("vendetta://page/gym/log, then", "vendetta://page/gym/log"),
        ("www.a.io/b", "http://www.a.io/b"),
        ("write a.b+c@d-e.io.", "mailto:a.b+c@d-e.io"),
        ("`https://a.io/x`", "https://a.io/x"),
    ] {
        assert_eq!(links(text), [link], "{text:?}");
    }
    for text in [
        "xhttps://a.io",
        "https://",
        "https://...",
        "vendetta://1",
        "www.",
        "www.a",
        "a@b",
        "@a.io",
        "a@b.c1",
        "`see https://a.io`",
        "```\nhttps://a.io\n```",
    ] {
        assert_eq!(links(text), Vec::<String>::new(), "{text:?}");
    }
    // The mark that closes nothing once its address is taken shows as typed.
    assert_eq!(said("https://a.io/_a and b_"), "https://a.io/_a and b_");
}

#[test]
fn plain_text_has_links_and_no_markdown() {
    let found = linked("**a** https://a.io/b_c_ (x@y.io)");
    let shown: Vec<_> = found
        .iter()
        .map(|run| (run.text.as_str(), run.link.as_deref()))
        .collect();
    assert_eq!(
        shown,
        [
            ("**a** ", None),
            ("https://a.io/b_c", Some("https://a.io/b_c")),
            ("_ (", None),
            ("x@y.io", Some("mailto:x@y.io")),
            (")", None),
        ]
    );
}

#[test]
fn inline_text_starts_no_block() {
    for text in [
        "# a",
        "- a",
        "1. a",
        "> a",
        "    a",
        "---",
        "```",
        "| a |\n|---|",
        "a\n===",
        "<b>",
    ] {
        assert_eq!(inline(text), [TextRun::plain(text)], "{text:?}");
    }
    let found = inline("**a** `b`\n*c*");
    let shown: Vec<_> = found
        .iter()
        .map(|run| (run.text.as_str(), run.bold, run.code, run.italic))
        .collect();
    assert_eq!(
        shown,
        [
            ("a", true, false, false),
            (" ", false, false, false),
            ("b", false, true, false),
            ("\n", false, false, false),
            ("c", false, false, true),
        ]
    );
}

#[test]
fn a_dollar_is_a_dollar() {
    for text in [
        "costs $5, or $6 with $x_1$",
        "echo $HOME $$ $(ls) ${A}",
        "$$\nx\n$$",
    ] {
        assert_eq!(paragraph(text), [TextRun::plain(text)]);
    }
}

#[test]
fn a_tool_line_in_code_stays_code_wherever_the_code_is() {
    for text in [
        "```\n⏺ Bash(ls)\n```",
        "````\n```\n⏺ Bash(ls)\n```\n````",
        "- ```\n  ⏺ Bash(ls)\n  ```",
        "> ```\n> ⏺ Bash(ls)\n> ```",
        "~~~\n⏺ Bash(ls)",
    ] {
        assert!(!format!("{:?}", blocks(text)).contains("Tool"), "{text:?}");
        assert_eq!(without_tool_calls(text), text);
        assert_eq!(split_tool_lines(text), [Err(text.to_owned())]);
    }
    let after = "> ```\n> a\n\n⏺ Bash(ls)";
    assert!(matches!(blocks(after).as_slice(), [_, Block::Tool { .. }]));
}

// MARK: Half typed

#[test]
fn a_reply_being_typed_shows_nothing_it_takes_back() {
    let raw = |text: &str| assert_eq!(paragraph(text), [TextRun::plain(text)], "{text:?}");
    raw("a **bold");
    raw("a **bold*");
    raw("a __bold_");
    raw("a ~~gone~");
    raw("a `code");
    raw("a [link](");
    raw("Steps:\n-");
    raw("Steps:\n--");
    raw("Steps:\n=");
    // Whole, they are what they say.
    assert!(paragraph("a **bold**")[1].bold);
    assert!(paragraph("a *it*")[1].italic);
    assert!(paragraph("**a *b***").iter().all(|run| run.bold));

    let table = |text: &str| matches!(blocks(text).as_slice(), [Block::Table { header, .. }] if header.len() == 2);
    let whole = "| a | b |\n|---|:-:|\n| 1 | 2";
    for at in whole.find("|-").unwrap() + 2..=whole.len() {
        assert!(table(&whole[..at]), "{:?}", &whole[..at]);
    }
    let bare = "a | b\n--- | ---\n1 | 2";
    for at in bare.find("---").unwrap() + 3..=bare.len() {
        assert!(table(&bare[..at]), "{:?}", &bare[..at]);
    }
    // Only the last line may be unfinished.
    assert!(!table("a | b\n---\nc"));

    let code = "```rs\nlet a = 1;\n\nlet b";
    for at in 3..=code.len() {
        assert!(matches!(
            blocks(&code[..at]).as_slice(),
            [Block::Code { .. }]
        ));
    }
}

/// A label's definition is markup only where a link uses it; any other line like one is text.
#[test]
fn a_line_that_defines_no_link_is_text() {
    for text in [
        "[INFO]: started",
        "[deploy]: done",
        "[^a]: x",
        "[api]: green\n[web]: red",
        "[a]:\ngreen",
        "[a\nb]: green",
        "[a]: https://a.io",
        "[a]: https://a.io\n\"b\"",
        "[a]: green\n\nthe [a] is",
        "[a]: /b\n\nthe [a] is",
        "[a]: https://a.io\n\n`[a]`",
    ] {
        let letters = |text: &str| text.replace(['\n', '`'], "");
        assert_eq!(letters(&said(text)), letters(text), "{:?}", blocks(text));
    }
    assert_eq!(said("- [link]: x\n> [b]: y"), "[link]: x[b]: y");
    for text in [
        "[a][r] b\n\n[r]: https://a.io",
        "[r]: https://a.io\n\n[a][R] b",
    ] {
        assert_eq!(
            (said(text).as_str(), links(text)),
            ("a b", vec!["https://a.io".to_owned()])
        );
    }
    // The first of two is the one used, by the other too; what follows is no title of it.
    let twice = "[r]\n\n[r]: https://a.io\n[r]: https://b.io\n'c'";
    assert_eq!(said(twice), "rr: https://b.io\n'c'");
    // Tool calls end the text a definition holds for.
    let apart = "[r]: https://a.io\n⏺ Bash(ls)\n[r]";
    assert_eq!(said(apart), "[r]: https://a.ioBash[r]");
}

fn markers(text: &str) -> Vec<String> {
    let blocks = blocks(text);
    let items = blocks.iter().filter_map(|block| match block {
        Block::List { items, .. } => Some(items),
        _ => None,
    });
    items.flatten().map(|item| item.marker.clone()).collect()
}

#[test]
fn list_numbers_are_as_written() {
    for (text, shown) in [
        ("1. yes\n3. no\n4. later", vec!["1.", "3.", "4."]),
        ("1. a\n1. b\n1. c", vec!["1.", "2.", "3."]),
        ("1. a\n1. b\n2. c", vec!["1.", "2.", "3."]),
        ("3. a\n2. b\n1. c", vec!["3.", "2.", "1."]),
        ("0. a\n1. b", vec!["0.", "1."]),
        ("1. a\n2. b\n2. c\n3. d", vec!["1.", "2.", "2.", "3."]),
        ("1. a\n\n4. b", vec!["1.", "4."]),
        ("08. a\n09. b", vec!["08.", "09."]),
    ] {
        assert_eq!(markers(text), shown, "{text:?}");
    }
}

#[test]
fn items_part_only_where_a_blank_line_is() {
    let sizes = |text: &str| -> Vec<usize> {
        let count = |block: &Block| match block {
            Block::List { items, .. } => items.len(),
            _ => 0,
        };
        blocks(text).iter().map(count).collect()
    };
    assert_eq!(sizes("- a\n- b\n- c"), [3]);
    assert_eq!(sizes("- a\n- b\n- c\n\n-"), [3, 1]);
    assert_eq!(sizes("- a\n- b\n\n- c\n- d"), [2, 2]);
    assert_eq!(sizes("1. a\n\n   b\n2. c"), [2]);
}

#[test]
fn a_list_under_text_may_start_at_any_number() {
    assert_eq!(markers("Then:\n3. three\n4. four"), ["3.", "4."]);
    assert_eq!(said("Then:\n3. three"), "Then:three");
    for text in [
        "> Then:\n> 3. three\n> 4. four",
        "- Then:\n  3. three\n  4. four",
    ] {
        let found = format!("{:?}", blocks(text));
        assert!(
            found.contains("\"3.\"") && found.contains("\"4.\""),
            "{found}"
        );
    }
}

#[test]
fn lines_keep_their_indent() {
    for text in [
        "key:\n  sub: 1\n    list: 2",
        "def f():\n    return 1",
        "a\n\n b\n   c",
    ] {
        let shown = text.replace("\n\n b\n   c", "b\n  c");
        assert_eq!(said(text), shown);
    }
    // From its item's or quote's own edge.
    for text in [
        "- key:\n    sub: 1",
        "- [ ] key:\n    sub: 1",
        "1. key:\n     sub: 1",
        "> key:\n>   sub: 1",
        "> - key:\n>     sub: 1",
        "- > key:\n  >   sub: 1",
        "- a\n\n  key:\n    sub: 1",
    ] {
        assert!(
            said(text).ends_with("key:\n  sub: 1"),
            "{text:?}: {:?}",
            said(text)
        );
    }
    assert_eq!(said("- a\n  b\nc"), "a\nbc");
}

#[test]
fn a_line_keeps_the_backslash_it_ends_with() {
    assert_eq!(said("docker run \\\n  -it foo"), "docker run \\\n  -it foo");
    assert_eq!(said("a  \nb"), "a\nb");
}

#[test]
fn only_an_address_loses_its_brackets() {
    assert_eq!(said("<user@host> ssh"), "<user@host> ssh");
    assert_eq!(links("<user@host>"), Vec::<String>::new());
    assert_eq!(
        (said("<a@b.io>"), links("<a@b.io>")),
        ("a@b.io".into(), vec!["mailto:a@b.io".into()])
    );
}

#[test]
fn an_underline_has_three_marks() {
    for text in [
        "Thanks,\n--\nGeorgi",
        "a\n-\nb",
        "a\n==\nb",
        "a\n=",
        "> a\n> --\n> b",
    ] {
        assert!(
            !format!("{:?}", blocks(text)).contains("Heading"),
            "{text:?}"
        );
        assert_eq!(said(text), text.replace("> ", ""));
    }
    assert!(matches!(
        blocks("a\n---").as_slice(),
        [Block::Heading { .. }]
    ));
}

#[test]
fn a_star_between_letters_or_digits_is_a_star() {
    for text in ["2*3*4", "a*b*c", "2**3**4", "x = 2*3*4 + 1"] {
        assert_eq!(paragraph(text), [TextRun::plain(text)]);
    }
    assert!(paragraph("(*a*)")[1].italic && paragraph("a**b**")[1].bold);
}

#[test]
fn bold_ends_and_starts_between_a_mark_and_a_letter() {
    for (text, bold) in [
        ("**Важно:**текст", "Важно:"),
        ("- **Важно:**текст и **ещё.**да", "Важно:"),
        ("текст**«да»**", "«да»"),
    ] {
        let mut found = Vec::new();
        runs(&blocks(text), &mut found);
        assert_eq!(
            found
                .iter()
                .find(|run| run.bold)
                .map(|run| run.text.as_str()),
            Some(bold),
            "{text:?}"
        );
        assert!(!said(text).contains('*'), "{text:?}");
    }
    assert_eq!(said("`a:**b` **c**"), "a:**b c");
    // Nothing put in to say so is left, in code either.
    assert_eq!(said("a\n\n    **b:**c\n    <b>"), "a**b:**c\n<b>");
}

#[test]
fn a_backslash_goes_only_before_what_would_be_a_mark() {
    for text in [
        "\\d+\\.\\d+",
        "C:\\.config",
        "C:\\_work",
        "\\\\server\\share",
        "a \\- b \\+ c \\# d",
        "(\\(a\\)) \\[a-z\\]",
        "2 \\* 3",
        "it\\'s \\\"b\\\" 5\\% \\$x",
        "a \\| b",
    ] {
        assert_eq!(said(text), text);
        assert_eq!(
            inline(text)
                .iter()
                .map(|run| run.text.as_str())
                .collect::<String>(),
            text
        );
    }
    for (text, shown) in [
        ("\\*a\\*", "*a*"),
        ("\\_a_", "_a_"),
        ("\\`a`", "`a`"),
        ("\\~~a~~", "~~a~~"),
        ("\\[a](https://a.io)", "[a](https://a.io)"),
        ("\\![a](https://a.io)", "!a"),
        ("\\# a", "# a"),
        ("\\- a", "- a"),
        ("1\\. a", "1. a"),
        ("> \\> a", "> a"),
        ("\\&amp;", "&amp;"),
        ("| a \\| b |\n|---|", "a | b"),
        ("\\\\*a*", "\\a"),
    ] {
        assert_eq!(said(text), shown, "{text:?}");
    }
}

/// Of this app's own links, a message has those that open a chat or a screen.
#[test]
fn a_link_does_nothing_but_open_something() {
    for place in [
        "conversation/a",
        "page/gym/log",
        "photo/1",
        "task/1",
        "tasks",
        "settings",
        "topic/t4?a",
    ] {
        let link = format!("vendetta://{place}");
        assert_eq!(link_target(&link), Some(link.as_str()));
        assert_eq!(links(&link), [link.as_str()]);
    }
    for place in [
        "voice",
        "voice/t4",
        "VOICE",
        "command",
        "search/a",
        "pair?url=a",
        "share/a",
        "view/a",
        "preview/a",
        "mock-say/a",
        "%76oice",
        "a@voice",
        "voice:1",
        "tasks:1",
        "tasks@voice",
        "tasks%2f",
        "",
    ] {
        let link = format!("vendetta://{place}");
        assert_eq!(link_target(&link), None, "{link}");
        for text in [
            link.clone(),
            format!("[a]({link})"),
            format!("`{link}`"),
            format!("<{link}>"),
        ] {
            assert_eq!(links(&text), Vec::<String>::new(), "{text}");
            assert_eq!(
                linked(&text).iter().find(|run| run.link.is_some()),
                None,
                "{text}"
            );
        }
    }
}

/// All that a client draws of blocks, in order, each run's end and each block's marked: `serde`
/// writes what the web reads.
fn drawn(value: &serde_json::Value, out: &mut String) {
    use serde_json::Value;
    match value {
        Value::Array(all) => all.iter().for_each(|value| drawn(value, out)),
        Value::Object(fields) => {
            for (name, value) in fields {
                match (name.as_str(), value) {
                    ("text" | "language" | "name" | "detail", Value::String(text)) => {
                        out.push_str(text);
                        out.push('\u{1}');
                    }
                    _ => drawn(value, out),
                }
            }
            if fields.contains_key("type") {
                out.push('\0');
            }
        }
        _ => {}
    }
}

/// As many random texts as a test reads, or as VENDETTA_TEST_MARKDOWN_TEXTS says, of up to 14
/// `parts` each.
fn random_texts(parts: &'static [&str]) -> impl Iterator<Item = String> {
    let count =
        std::env::var("VENDETTA_TEST_MARKDOWN_TEXTS").map_or(20_000, |n| n.parse().unwrap());
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as usize % below
    };
    (0..count).map(move |_| {
        let length = 1 + next(14);
        (0..length).map(|_| parts[next(parts.len())]).collect()
    })
}

/// No letter or digit goes but a mark's own, nor a sign that is never one (`%$,{}&`), a space
/// that does not break between letters, or a backslash before a letter. An entity counts as what it stands for.
///
/// Not counted here: other punctuation and backslashes, as most are marks somewhere (the test
/// below has them where they are not); order, blank space and style; the label of a definition a
/// link uses, and its address, which the link has; the title of an inline link that opens; the
/// allowed address of an image in a link; the label of a link to a file where its path repeats it.
/// A fence's language counts as shown, though the web hides it.
#[test]
fn nothing_written_disappears() {
    const PARTS: &[&str] = &[
        "a",
        "b",
        "é",
        "д",
        "c7",
        "8c ",
        " ",
        "  ",
        "    ",
        "\n",
        "\n",
        "\n\n",
        "*",
        "**",
        "_",
        "~~",
        "`",
        "```\n",
        "```rs\n",
        "~~~\n",
        "# ",
        "- ",
        "+ ",
        "* ",
        "1. ",
        "3. ",
        "3) ",
        "> ",
        ">",
        "[",
        "]",
        ")",
        "[k]",
        "[k]: ",
        "[k]:",
        "\n[k]: ",
        "\n[a]: ",
        "](/b/.)",
        "](b.c \"d7\")",
        "[c](d)",
        "[a.rs](r/b/a.rs)",
        "[`a.rs`](r/c/a.rs#L7)",
        "[a.rs:7](r/a.rs)",
        "[a b c](8/d.rs)",
        "![d](7)",
        "[k]: https://k.io \"8\"\n",
        "\n[k]: https://k.io (b c)\n",
        "&amp;",
        "&#8364;",
        "&b;",
        "\u{a0}",
        " ñ\u{a0}ñ",
        "\u{a0}|",
        "\\\\|",
        "\\ж",
        "\\.c",
        "%",
        "$8,",
        "{b}",
        "#",
        "](https://k.io)",
        "https://k.io",
        "<",
        ">",
        "<b>",
        "<k:b>",
        "<k@k>",
        "|",
        "|\n|-|-|\n",
        "\n---\n",
        "\n--\n",
        "\\",
        "\\\n",
        "- [ ] ",
        "[!NOTE]",
        "\t",
        "\"",
        "'",
        "\n⏺ Bash(b)\n",
    ];
    for text in random_texts(PARTS) {
        // The space before a fence's language is no text.
        let text = text.replace("~\u{a0}", "~ ").replace("`\u{a0}", "` ");
        let found = blocks(&text);
        let mut out = Vec::new();
        runs(&found, &mut out);
        let mut shown = String::new();
        drawn(&serde_json::to_value(&found).unwrap(), &mut shown);
        // Words, whatever is linked; labels and addresses too where nothing is.
        let marks = if out.iter().any(|run| run.link.is_some()) {
            ""
        } else {
            "k"
        };
        let bare = |text: &str| {
            let mut out = String::new();
            let mut rest = text.chars().peekable();
            while let Some(c) = rest.next() {
                match c {
                    '\\' if rest.peek() == Some(&'ж') => out.push('¦'),
                    '\\' => {}
                    '\u{a0}' if out.ends_with('ñ') && rest.peek() == Some(&'ñ') => out.push('¬'),
                    _ => out.push(c),
                }
            }
            out.replace("&amp;", "&").replace("&#8364;", "€")
        };
        let shown = bare(&shown).replace('\u{1}', "");
        let mut written = bare(&text);
        // The definitions a link uses show nowhere: their address is on the link.
        let mut addresses: Vec<String> = out.iter().filter_map(|run| run.link.clone()).collect();
        addresses.sort_by_key(|link| std::cmp::Reverse(link.len()));
        addresses.dedup();
        for address in addresses {
            let address = bare(&address);
            let count = |text: &str| text.matches(&address).count();
            let hidden = count(&written).saturating_sub(count(&shown));
            written = written.replacen(&address, "", hidden);
        }
        let words = |text: &str| -> String {
            text.chars()
                .filter(|c| "bcéджñ78d%$,{}&€¦¬".contains(*c) || marks.contains(*c))
                .collect()
        };
        assert_eq!(words(&shown), words(&written), "{text:?}: {found:?}");
    }
}

/// A backslash goes only where it keeps something from being a mark: if a text without its
/// backslashes is drawn to the letter, the text with them is too. An address may be written with
/// escapes, and there is none here.
#[test]
fn a_backslash_that_changes_nothing_stays() {
    for text in [
        "rm foo\\*.o bar\\*.o",
        "D:\\_work\\_temp",
        "sed 's/\\*\\*/x/g'",
        "find . -name \\*.rs -o -name \\*.md",
        "\\~\\~",
        "\\~\\~a",
        "\\~a\\~",
        "\\`\\`",
        "a\\`",
        "\\*.rs `*.md`",
        "\\[name](event)",
        "\\#",
        "a\n\\--",
        "\\&b;",
        "\\<b>",
    ] {
        assert_eq!(
            said(text),
            text.replace('`', if text.contains("`*") { "" } else { "`" })
        );
    }
    for (text, shown) in [
        ("\\*a b\\*", "*a b*"),
        ("\\_a\\_", "_a_"),
        ("\\*\\*a\\*\\* **b**", "**a** b"),
        ("\\~\\~a\\~\\~", "~~a~~"),
        ("\\`a\\`", "`a`"),
        ("\\[a](https://a.io)", "[a](https://a.io)"),
        ("1\\. a", "1. a"),
        ("\\- a", "- a"),
        ("\\# a", "# a"),
        ("\\&amp;", "&amp;"),
        ("\\<https://a.io>", "<https://a.io>"),
        ("|a|\n|-|\n|b\\|c|", "ab|c"),
    ] {
        assert_eq!(said(text), shown, "{text:?}");
    }
    const PARTS: &[&str] = &[
        "\\", "\\", "\\", "\\*", "\\_", "\\`", "\\~", "*", "**", "_", "`", "``", "~", "~~", "a",
        "b ", "7", " ", " ", ".", "/", ":", "[", "]", "(", ")", "](", "!", "<", ">", "&", "&b;",
        ";", "#", "-", "--", "+", "=", "1.", "2)", "|", "\n", "é", "file.rs",
    ];
    for text in random_texts(PARTS) {
        // Without those that may escape a sign.
        let mut plain = String::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\\' || !chars.peek().is_some_and(char::is_ascii_punctuation) {
                plain.push(c);
            }
        }
        // Marks that a backslash parts may be others, which are drawn: `\``a``, `~~a \~ b~~`.
        let found = blocks(&text);
        let unmarked = matches!(&found[..], [Block::Paragraph { runs }]
            if matches!(&runs[..], [run] if *run == TextRun::plain(run.text.as_str())));
        if unmarked && said(&plain) == plain {
            assert_eq!(said(&text), text);
        }
    }
}

/// Text with no Markdown in it is drawn to the letter, though it is full of signs that are marks
/// elsewhere: code, paths, patterns and sums.
#[test]
fn what_is_no_markdown_stays_to_the_letter() {
    const PARTS: &[&str] = &[
        "a",
        "word ",
        " ",
        "é",
        "7",
        "f(x)",
        "x[i](e)",
        "x[f.rs](src/f.rs)",
        "[0]",
        "\\d+",
        "\\.",
        "C:\\.config\\x ",
        "z\\(",
        " \\ ",
        "2*3*4",
        " * ",
        "a_b",
        "x_",
        "$5",
        "%",
        "{",
        "}",
        " && ",
        "&b;",
        "; ",
        ": ",
        "k:v",
        "=",
        "==",
        "#",
        " # ",
        " - ",
        "--",
        " + ",
        "!",
        "?",
        "'",
        "\"",
        ", ",
        "...",
        "~/",
        " > ",
        " < ",
        "|",
        "\u{a0}",
        "@",
        "/",
        "^",
    ];
    for text in random_texts(PARTS) {
        let mut text = format!("a{}", text.trim_end());
        // At the very end it may be a picture still being typed.
        if text.contains("![") {
            text.push('.');
        }
        assert_eq!(said(&text), text);
        assert_eq!(inline(&text), [TextRun::plain(text.as_str())]);
    }
}

// MARK: Text that is kept

/// All the text drawn, blocks apart by a line.
fn shown(text: &str) -> String {
    let mut out = String::new();
    drawn(&serde_json::to_value(blocks(text)).unwrap(), &mut out);
    out.replace('\u{1}', "")
}

/// The parser and the kit agree on how many columns a header has, or a row's last cells go.
#[test]
fn a_row_keeps_every_cell_whatever_its_header_holds() {
    for header in [
        "\u{a0} | A | B",
        "a\\\\|b|A|B",
        "\u{a0}|A|B",
        "A|B|C|\u{a0}",
    ] {
        for divider in ["-|-|-", "|-|-|-|", "-|-|-|-"] {
            for row in ["x | 1 | 2 | 3 | 4", "|x|1|2|3|4|"] {
                let text = format!("{header}\n{divider}\n{row}");
                let shown = shown(&text);
                for cell in ["x", "1", "2", "3", "4"] {
                    assert!(shown.contains(cell), "{cell} of {text:?}: {shown:?}");
                }
            }
        }
    }
}

#[test]
fn a_definition_with_a_title_is_text() {
    let text = "[api]: https://a.io (down since noon)\n\nThe [api] is broken";
    assert_eq!(
        said(text),
        "[api]: https://a.io (down since noon)The [api] is broken"
    );
}

/// Agents indent a fence under the text it goes with: it is a fence, in whatever it stands.
#[test]
fn an_indented_fence_under_text_is_code() {
    let code = |text: &str| Block::Code {
        language: Some("sh".into()),
        text: text.into(),
    };
    let text = |text: &str| Block::Paragraph {
        runs: vec![TextRun::plain(text)],
    };
    let run = [text("Run this:"), code("cd a\n  make"), text("Then wait.")];
    for indent in ["    ", "\t", "        "] {
        let fence = |lead: &str, gap: &str| {
            format!(
                "{lead}Run this:\nQ{indent}```sh\nQ{indent}cd a\nQ{indent}  make\nQ{indent}```\nQ{gap}Then wait."
            )
        };
        for after in ["", indent] {
            assert_eq!(blocks(&fence("", after).replace('Q', "")), run);
            let quoted = fence("> ", after).replace('Q', "> ");
            assert!(
                matches!(&blocks(&quoted)[..], [Block::Quote { blocks, .. }] if *blocks == run),
                "{quoted:?}"
            );
            for (first, lead) in [("- a", "  "), ("1. a", "   "), ("- a\n  - b", "    ")] {
                let item = format!("{first}\n\n{lead}{}", fence("", after).replace('Q', lead));
                let mut found = blocks(&item);
                while let [Block::List { items, .. }] = &found[..] {
                    found = items[0].blocks[1..].to_vec();
                }
                assert_eq!(found, run, "{item:?}");
                let item = format!("> {}", item.replace('\n', "\n> "));
                let Block::Quote {
                    blocks: mut found, ..
                } = blocks(&item).remove(0)
                else {
                    panic!("{item:?}");
                };
                while let [Block::List { items, .. }] = &found[..] {
                    found = items[0].blocks[1..].to_vec();
                }
                assert_eq!(found, run, "{item:?}");
            }
        }
    }
}

#[test]
fn definitions_after_an_indented_fence_are_kept() {
    let text = "a [k]\n    ```\n    b\n    ```\n\n[k]: https://a.io\n\n[k]: https://b.io";
    assert_eq!(said(text), "a kbk: https://b.io");
    let open = "a [k]\n    ```\n\n[k]: https://a.io";
    assert_eq!(said(open), "a [k]\n[k]: https://a.io");
}

#[test]
fn a_heading_of_nothing_is_its_marks() {
    for text in ["#", "###", "## #", "> #"] {
        assert_eq!(
            shown(text).trim_matches('\0'),
            text.trim_start_matches("> ")
        );
    }
}

/// A link to a file shows the file: agents write one in most replies.
#[test]
fn a_link_to_a_file_shows_its_path() {
    for (text, shown) in [
        // The label is the path or its end.
        ("[file.rs](src/file.rs)", "src/file.rs"),
        ("[`file.rs`](src/file.rs)", "src/file.rs"),
        ("[src/file.rs](src/file.rs)", "src/file.rs"),
        ("[a/file.rs](/home/a/file.rs)", "/home/a/file.rs"),
        ("[file.rs](file.rs)", "file.rs"),
        ("[__init__.py](src/__init__.py)", "src/__init__.py"),
        ("[my\\_file.rs](src/my_file.rs)", "src/my_file.rs"),
        ("[src](../src)", "../src"),
        ("[page.tsx](app/[id]/(a)/page.tsx)", "app/[id]/(a)/page.tsx"),
        // Its line, wherever it is written.
        ("[file.rs:12](src/file.rs#L12)", "src/file.rs#L12"),
        ("[`file.rs:12`](src/file.rs:12)", "src/file.rs:12"),
        ("[file.rs](src/file.rs:12:3)", "src/file.rs:12:3"),
        ("[file.rs:12](src/file.rs#L12-L20)", "src/file.rs#L12-L20"),
        ("[file.rs:12](src/file.rs)", "src/file.rs:12"),
        ("[file.rs#L12-L20](src/file.rs)", "src/file.rs#L12-L20"),
        // Any other label stands before it.
        ("[the parser](src/parse.rs)", "the parser (src/parse.rs)"),
        (
            "[**the** `parser`](src/parse.rs:7)",
            "the parser (src/parse.rs:7)",
        ),
        ("[ile.rs](src/file.rs)", "ile.rs (src/file.rs)"),
        ("[File.rs](src/file.rs)", "File.rs (src/file.rs)"),
        (
            "[lines 12-20](src/file.rs#L12-L20)",
            "lines 12-20 (src/file.rs#L12-L20)",
        ),
        ("[notes](notes.md)", "notes (notes.md)"),
        ("[a](/b)", "a (/b)"),
        // Where it stands.
        (
            "See [file.rs](src/file.rs), then.",
            "See src/file.rs, then.",
        ),
        ("([file.rs](src/file.rs))", "(src/file.rs)"),
        ("**[file.rs](src/file.rs)**", "src/file.rs"),
        ("- [file.rs](src/file.rs)", "src/file.rs"),
        ("|[file.rs](src/file.rs)|\n|-|", "src/file.rs"),
    ] {
        assert_eq!(said(text), shown, "{text:?}");
        assert_eq!(links(text), Vec::<String>::new(), "{text:?}");
        if !text.starts_with(['-', '|']) {
            let line: String = inline(text).into_iter().map(|run| run.text).collect();
            assert_eq!(line, shown, "{text:?}");
        }
    }
    let plain = Block::Paragraph {
        runs: vec![TextRun::plain("At src/file.rs#L12.")],
    };
    assert_eq!(blocks("At [`file.rs:12`](src/file.rs#L12)."), [plain]);
}

/// Any other refused link stays as written: often it is code.
#[test]
fn a_refused_link_shows_as_written() {
    for text in [
        "handlers[name](event)",
        // The bracket goes on from what is before it.
        "handlers[name](src/file.rs)",
        "a_[file.rs](src/file.rs)",
        "f()[file.rs](src/file.rs)",
        "a[0][file.rs](src/file.rs)",
        "7[file.rs](src/file.rs)",
        // So does what is after it.
        "[file.rs](src/file.rs)s",
        "[f](a/b)(c)",
        // No path, or not plainly one.
        "[name](event)",
        "[a](1/2)",
        "[a](1.5)",
        "[a](Makefile)",
        "[a](.env)",
        "[a](//host/b)",
        "[a](b/c#top)",
        "[a](b/c?d=e)",
        "[a](b/c:d)",
        "[a](b/c:1:2:3)",
        "[a](b/c#L1-2)",
        "[a](src/*.rs)",
        "[a](C:/b.rs)",
        "[a](x/y,z)",
        "[a](#top)",
        "[a](javascript:b/c.js)",
        "[a](vendetta://voice)",
        "[a](ssh://a.io/b.rs)",
        // The two name other lines.
        "[file.rs:12](src/file.rs#L30)",
        "[file.rs:12:3](src/file.rs#L12)",
        // More than a label and an address, or less.
        "[](/b)",
        "![alt](x.png)",
        "![alt](a/x.png)",
        "[a b](/c \"title\")",
        "[a\nb](<c d>)",
        "[a](<b/c.rs>)",
        "[a]( /b )",
        "x[ a ](b)[c](d)",
    ] {
        let written = Block::Paragraph {
            runs: vec![TextRun::plain(text)],
        };
        assert_eq!(blocks(text), [written], "{text:?}");
    }
}

/// A picture an agent's reply is sent with comes as its own message: the reply has its words.
#[test]
fn a_local_picture_shows_as_its_description() {
    for (text, shown) in [
        ("![The new page](/tmp/x/live.png)", "The new page"),
        ("![The new page](file:///tmp/x/live.webp)", "The new page"),
        ("See ![a_b *c*](/tmp/live.JPG \"d\"), ok", "See a_b c, ok"),
        ("![](/tmp/x/live.png)", "live.png"),
        ("![ ](file:///tmp/the%20page.jpeg)", "the page.jpeg"),
        ("![a](</tmp/the page.png>)", "a"),
        ("![https://a.io](/tmp/a.png)", "https://a.io"),
    ] {
        assert_eq!(said(text).trim(), shown, "{text:?}");
        assert!(
            paragraph(text)
                .iter()
                .all(|run| run.link.is_none() && !run.image),
            "{text:?}"
        );
    }
    let linked = TextRun {
        link: Some("https://a.io".into()),
        ..TextRun::plain("a")
    };
    assert_eq!(paragraph("[![a](/b.png)](https://a.io)"), [linked]);
    // Not sent with the reply, or code.
    for text in [
        "![a](/tmp/a.gif)",
        "![a](/tmp/.png)",
        "![a](//host/a.png)",
        "![a](/tmp/a.png#b)",
        "![a](/tmp/a.png?b)",
        "![a](local://a.png)",
        "![a](javascript:/a.png)",
    ] {
        assert_eq!(said(text), text);
    }
    let code = paragraph("`![a](/tmp/a.png)`");
    assert_eq!(
        (code[0].text.as_str(), code[0].code),
        ("![a](/tmp/a.png)", true)
    );
}

#[test]
fn a_picture_being_typed_shows_no_marks() {
    for address in [
        "/tmp/x/live.png",
        "file:///tmp/live.png",
        "https://a.io/b.png",
        "</tmp/a b.png>",
    ] {
        let text = format!("Done:\n\n- See ![The new page]({address})");
        for at in text.find("![").unwrap() + 2..=text.len() {
            let shown = said(&text[..at]);
            let words = shown.strip_prefix("Done:See ").unwrap_or_default();
            assert!(
                "The new page".starts_with(words),
                "{:?}: {shown:?}",
                &text[..at]
            );
            assert!(at < text.len() || words == "The new page");
        }
    }
    let unnamed = "![](/tmp/x/live.png)";
    for at in 2..unnamed.len() {
        assert_eq!(said(&unnamed[..at]), "", "{:?}", &unnamed[..at]);
    }
    for text in [
        "a vec![1, 2",
        "a `![b](/c",
        "```\n![b](/c",
        "a ![b] c",
        "a ![b](c.p",
        "a ![b](javas",
        "a ![b](/c d",
        "a ![b",
    ] {
        let raw = text.trim_start_matches("```\n");
        let shown = format!("{:?}", blocks(text));
        assert_eq!(shown.contains(raw), text != "a ![b", "{text:?}: {shown}");
    }
}

#[test]
fn a_star_that_neither_opens_nor_closes_keeps_its_backslash() {
    let text = "find . -name \\*.rs -o -name \\*.md";
    assert_eq!(said(text), text);
    assert_eq!(said("\\*a b\\*"), "*a b*");
    assert_eq!(said("*a \\* b*"), "a \\* b");
}

// MARK: Hostile text

fn depth(blocks: &[Block]) -> usize {
    let inner = blocks.iter().map(|block| match block {
        Block::Quote { blocks, .. } => 1 + depth(blocks),
        Block::List { items, .. } => 1 + items.iter().map(|i| depth(&i.blocks)).max().unwrap_or(0),
        _ => 0,
    });
    inner.max().unwrap_or(0)
}

#[test]
fn nesting_ends_where_clients_can_draw_it() {
    for text in [
        "> ".repeat(50_000) + "a",
        "- ".repeat(50_000) + "a",
        "1. > ".repeat(20_000) + "a",
        (0..300).map(|k| " ".repeat(2 * k) + "- a\n").collect(),
    ] {
        let blocks = blocks(&text);
        assert!(depth(&blocks) <= 2 * read::DEEPEST, "{}", depth(&blocks));
        assert!(said(&text).contains('a'));
    }
}

/// The processor time this thread takes to do it: waiting for a busy machine is not in it.
fn effort(work: impl FnOnce()) -> Duration {
    let spent = || {
        let time = clock_gettime(ClockId::ThreadCPUTime);
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    };
    let start = spent();
    work();
    spent() - start
}

fn read_all_ways(text: &str) {
    let json = serde_json::to_string(&blocks(text)).unwrap();
    inline(text);
    linked(text);
    without_tool_calls(text);
    // A wide table may be filled up to a fixed number of cells, whatever its length.
    let most = (40 * text.len()).max(1 << 20);
    assert!(json.len() < most, "{:?} grew to {}", head(text), json.len());
}

fn head(text: &str) -> String {
    text.chars().take(20).collect()
}

/// Whether `work` takes some 4 times the effort for `long`, 4 times the length of `short`, and
/// not the 16 that the square of the length would. Load moves a thread to a slower core, so only
/// efforts taken one right after the other are compared, and those past it must lead by 8 turns.
fn keeps_pace(short: &str, long: &str, work: impl Fn(&str)) -> bool {
    let mut lead = 0;
    while lead > -8 {
        let least = effort(|| work(short));
        lead += if effort(|| work(long)) < 8 * least {
            1
        } else {
            -1
        };
        if lead > 0 {
            return true;
        }
    }
    false
}

#[test]
fn time_grows_with_the_text_alone() {
    // In shorter texts the parser gives some marks less work each.
    let texts = hostile::texts(2 * 1024);
    for (short, long) in texts.iter().zip(hostile::texts(8 * 1024)) {
        assert!(keeps_pace(short, &long, read_all_ways), "{:?}", head(&long));
    }
    // It tells a reader that looks through all the text again at each of its bytes; load may
    // hide one now and then, not every time.
    let again = |text: &str| {
        for at in 0..text.len() {
            std::hint::black_box(text[at..].bytes().filter(|b| *b == b'b').count());
        }
    };
    let (short, long) = ("a".repeat(256), "a".repeat(1024));
    assert!((0..8).any(|_| !keeps_pace(&short, &long, again)));
}

/// At full size, nightly.
#[test]
fn long_hostile_texts_take_their_share_of_time() {
    for text in hostile::texts(256 * 1024) {
        let took = effort(|| read_all_ways(&text));
        assert!(
            took < Duration::from_secs(5),
            "{:?} took {took:?}",
            head(&text)
        );
    }
}
