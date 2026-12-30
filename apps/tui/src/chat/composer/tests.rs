//! Unit tests for composer editing, recall, menus, mentions, and attachments.

use super::*;
use crate::chat::attach::Attachment;
use crate::chat::images::Images;
use crate::chat::keymap::ChatKeys;
use crossterm::event::KeyModifiers;
use ratatui::layout::Rect;

fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn typed(composer: &mut Composer, keys: &ChatKeys, text: &str) {
    for c in text.chars() {
        composer.key(press(KeyCode::Char(c), KeyModifiers::empty()), keys);
    }
}

fn screen(
    composer: &Composer,
    commands: &[(String, String)],
    width: u16,
    height: u16,
) -> Vec<String> {
    drawn(composer, commands, false, width, height)
}

fn drawn(
    composer: &Composer,
    commands: &[(String, String)],
    loading: bool,
    width: u16,
    height: u16,
) -> Vec<String> {
    crate::test_support::trimmed(width, height, |frame| {
        let box_height = composer.height(width, height * 3, &Images::new(None));
        let area = Rect::new(0, height - box_height, width, box_height);
        let _ = composer.draw(
            frame,
            area,
            commands,
            loading,
            &named(&[]),
            &Images::new(None),
        );
    })
}

#[test]
fn editing_keys() {
    let keys = ChatKeys::default();
    let mut composer = Composer::new();
    typed(&mut composer, &keys, "hello big world");
    assert_eq!(
        composer.key(press(KeyCode::Char('w'), KeyModifiers::CONTROL), &keys),
        ComposerAction::Changed
    );
    assert_eq!(composer.text(), "hello big ");
    composer.key(press(KeyCode::Left, KeyModifiers::ALT), &keys);
    composer.key(press(KeyCode::Char('k'), KeyModifiers::CONTROL), &keys);
    assert_eq!(composer.text(), "hello ");
    composer.key(press(KeyCode::Home, KeyModifiers::empty()), &keys);
    typed(&mut composer, &keys, ">");
    assert_eq!(composer.text(), ">hello ");
    composer.key(press(KeyCode::End, KeyModifiers::empty()), &keys);
    // Shift+Enter, Alt+Enter, and Ctrl+J start a new line.
    for newline in [
        press(KeyCode::Enter, KeyModifiers::SHIFT),
        press(KeyCode::Enter, KeyModifiers::ALT),
        press(KeyCode::Char('j'), KeyModifiers::CONTROL),
    ] {
        assert_eq!(composer.key(newline, &keys), ComposerAction::Changed);
    }
    assert_eq!(composer.text(), ">hello \n\n\n");
    typed(&mut composer, &keys, "end");
    // Up and Down keep the column where the line has it.
    composer.set_text("abcdef\nxyz");
    composer.key(press(KeyCode::Up, KeyModifiers::empty()), &keys);
    typed(&mut composer, &keys, "!");
    assert_eq!(composer.text(), "abc!def\nxyz");
    composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
    typed(&mut composer, &keys, "?");
    assert_eq!(composer.text(), "abc!def\nxyz?");
    composer.key(press(KeyCode::Char('u'), KeyModifiers::CONTROL), &keys);
    assert_eq!(composer.text(), "abc!def\n");
    composer.key(press(KeyCode::Backspace, KeyModifiers::empty()), &keys);
    composer.key(press(KeyCode::Char('a'), KeyModifiers::CONTROL), &keys);
    composer.paste("a\r\nb");
    assert_eq!(composer.text(), "a\nbabc!def");
}

#[test]
fn up_and_down_move_by_the_rows_drawn() {
    let keys = ChatKeys::default();
    let mut composer = Composer::new();
    typed(
        &mut composer,
        &keys,
        "one two three four five six seven\nend",
    );
    // Drawn 20 wide: "› one two three" / "  four five six" / "  seven" / "  end".
    screen(&composer, &[], 20, 8);
    let up = |composer: &mut Composer| {
        composer.key(press(KeyCode::Up, KeyModifiers::empty()), &keys);
    };
    let down = |composer: &mut Composer| {
        composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
    };
    // From "end|" up to "seven", then the wrapped row above it.
    up(&mut composer);
    typed(&mut composer, &keys, "!");
    assert_eq!(composer.text(), "one two three four five six sev!en\nend");
    up(&mut composer);
    typed(&mut composer, &keys, "^");
    assert_eq!(composer.text(), "one two three four^ five six sev!en\nend");
    down(&mut composer);
    typed(&mut composer, &keys, "_");
    assert_eq!(composer.text(), "one two three four^ five six sev!e_n\nend");
    // Past the top row, the text's start; past the last, its end.
    up(&mut composer);
    up(&mut composer);
    up(&mut composer);
    typed(&mut composer, &keys, "<");
    assert!(composer.text().starts_with("<one"));
    for _ in 0..5 {
        down(&mut composer);
    }
    typed(&mut composer, &keys, ">");
    assert!(composer.text().ends_with("end>"));
}

#[test]
fn up_in_an_empty_box_recalls_what_was_sent() {
    let keys = ChatKeys::default();
    let sent = [
        "newest".to_owned(),
        "two\nlines".to_owned(),
        "oldest".to_owned(),
    ];
    let mut composer = Composer::new();
    let key =
        |composer: &mut Composer, code| composer.key(press(code, KeyModifiers::empty()), &keys);
    let step = |composer: &mut Composer, code| {
        let action = key(composer, code);
        match action {
            ComposerAction::RecallOlder => composer.recall(&sent, true),
            ComposerAction::RecallNewer => composer.recall(&sent, false),
            _ => {}
        }
        action
    };
    assert_eq!(
        step(&mut composer, KeyCode::Up),
        ComposerAction::RecallOlder
    );
    assert_eq!(composer.text(), "newest");
    step(&mut composer, KeyCode::Up);
    assert_eq!(composer.text(), "two\nlines");
    // Inside a recalled message of two lines, Up first goes to its first line.
    assert_eq!(step(&mut composer, KeyCode::Up), ComposerAction::None);
    step(&mut composer, KeyCode::Up);
    assert_eq!(composer.text(), "oldest");
    // Past the oldest, it stays.
    step(&mut composer, KeyCode::Up);
    assert_eq!(composer.text(), "oldest");
    step(&mut composer, KeyCode::Down);
    assert_eq!(composer.text(), "two\nlines");
    step(&mut composer, KeyCode::Down);
    assert_eq!(composer.text(), "newest");
    step(&mut composer, KeyCode::Down);
    assert_eq!(composer.text(), "");
    // An edited recall is a draft: Up and Down move in it again.
    step(&mut composer, KeyCode::Up);
    typed(&mut composer, &keys, "!");
    assert_eq!(step(&mut composer, KeyCode::Up), ComposerAction::None);
    assert_eq!(step(&mut composer, KeyCode::Down), ComposerAction::None);
    assert_eq!(composer.text(), "newest!");
    // A draft is never replaced.
    composer.set_text("draft");
    assert_eq!(step(&mut composer, KeyCode::Up), ComposerAction::None);
    assert_eq!(composer.text(), "draft");
}

#[test]
fn ctrl_z_undoes_by_word_and_ctrl_u_joins_lines() {
    let keys = ChatKeys::default();
    let mut composer = Composer::new();
    let ctrl = |composer: &mut Composer, c| {
        composer.key(press(KeyCode::Char(c), KeyModifiers::CONTROL), &keys)
    };
    typed(&mut composer, &keys, "hello big world");
    ctrl(&mut composer, 'z');
    assert_eq!(composer.text(), "hello big ");
    ctrl(&mut composer, 'z');
    assert_eq!(composer.text(), "hello ");
    typed(&mut composer, &keys, "there");
    composer.key(press(KeyCode::Backspace, KeyModifiers::empty()), &keys);
    composer.key(press(KeyCode::Backspace, KeyModifiers::empty()), &keys);
    assert_eq!(composer.text(), "hello the");
    // The two backspaces are one step.
    ctrl(&mut composer, 'z');
    assert_eq!(composer.text(), "hello there");
    composer.paste("\nsecond line");
    ctrl(&mut composer, 'u');
    assert_eq!(composer.text(), "hello there\n");
    // At a line's start, Ctrl+U takes the line break, then the line above.
    ctrl(&mut composer, 'u');
    assert_eq!(composer.text(), "hello there");
    ctrl(&mut composer, 'u');
    assert_eq!(composer.text(), "");
    ctrl(&mut composer, 'z');
    ctrl(&mut composer, 'z');
    ctrl(&mut composer, 'z');
    assert_eq!(composer.text(), "hello there\nsecond line");
    ctrl(&mut composer, 'z');
    assert_eq!(composer.text(), "hello there");
    // A new text starts over.
    composer.set_text("");
    assert_eq!(ctrl(&mut composer, 'z'), ComposerAction::None);
}

#[test]
fn a_long_text_says_its_lines_and_alt_e_gives_it_the_chat() {
    let keys = ChatKeys::default();
    let mut composer = Composer::new();
    composer.paste(
        &(1..=40)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let shown = screen(&composer, &[], 40, 8);
    assert!(
        shown[0].starts_with("─ 40 lines · Alt+E full height ─"),
        "{shown:#?}"
    );
    assert_eq!(composer.height(40, 30, &Images::new(None)), 10);
    composer.key(press(KeyCode::Char('e'), KeyModifiers::ALT), &keys);
    assert_eq!(composer.height(40, 30, &Images::new(None)), 27);
    // Esc first makes it smaller, then leaves the box.
    let esc = press(KeyCode::Esc, KeyModifiers::empty());
    assert_eq!(composer.key(esc, &keys), ComposerAction::None);
    assert_eq!(composer.height(40, 30, &Images::new(None)), 10);
    assert_eq!(composer.key(esc, &keys), ComposerAction::Leave);
    // A short text has a plain rule.
    composer.set_text("short");
    assert_eq!(screen(&composer, &[], 40, 4)[2], "─".repeat(40));
}

/// A menu of these alone, with no bar.
fn named(mentions: &[Mention]) -> MentionMenu {
    let row = |mention: &Mention| MentionRow::Named {
        mention: mention.clone(),
        glyph: None,
        age: String::new(),
    };
    MentionMenu {
        rows: mentions.iter().map(row).collect(),
        ..MentionMenu::default()
    }
}

fn people() -> Vec<Mention> {
    let agent = |id: &str, name: &str, project: &str| Mention {
        kind: "agent",
        id: id.into(),
        name: name.into(),
        details: vec![project.into()],
    };
    vec![
        agent("t1", "Fix it", "vendetta"),
        agent("t2", "Review", "vendetta"),
        Mention {
            kind: "task",
            id: "task-1".into(),
            name: "Renew passport".into(),
            details: vec!["Task".into(), "Personal".into()],
        },
    ]
}

#[test]
fn at_names_an_agent_or_task_and_the_message_references_it() {
    let keys = ChatKeys::default();
    let mut composer = Composer::new();
    let drawn = |composer: &Composer, width, height| {
        crate::test_support::trimmed(width, height, |frame| {
            let area = Rect::new(0, height - 2, width, 2);
            // Narrowed as the shared menu does.
            let term = composer.mention_query().unwrap_or_default().to_lowercase();
            let mut found = people();
            found.retain(|m| m.name.to_lowercase().contains(&term));
            let mut menu = named(&found);
            menu.over = found.is_empty() && term.contains(' ');
            let _ = composer.draw(frame, area, &[], false, &menu, &Images::new(None));
        })
    };
    typed(&mut composer, &keys, "ask @");
    let shown = drawn(&composer, 50, 8);
    assert_eq!(shown[3], "  Fix it          vendetta");
    assert_eq!(shown[5], "  Renew passport  Task · Personal");
    assert!(composer.mention_open());
    typed(&mut composer, &keys, "rev");
    let shown = drawn(&composer, 50, 8);
    assert_eq!(shown[5], "  Review  vendetta");
    // Enter names it, as the apps' picker; then it sends.
    assert_eq!(
        composer.key(press(KeyCode::Enter, KeyModifiers::empty()), &keys),
        ComposerAction::Changed
    );
    assert_eq!(composer.text(), "ask @Review ");
    typed(&mut composer, &keys, "and @pass");
    drawn(&composer, 50, 8);
    composer.key(press(KeyCode::Tab, KeyModifiers::empty()), &keys);
    assert_eq!(composer.text(), "ask @Review and @Renew passport ");
    assert_eq!(
        composer.references(),
        [("agent", "t2".to_owned()), ("task", "task-1".to_owned())]
    );
    // A name taken out of the text is no reference.
    composer.set_text("plain");
    assert!(composer.references().is_empty());
    // Nothing matching says so; Esc closes the menu, not the box.
    typed(&mut composer, &keys, " @zzz");
    let shown = drawn(&composer, 50, 8);
    assert_eq!(shown[5], "No chat matches.");
    assert_eq!(
        composer.key(press(KeyCode::Esc, KeyModifiers::empty()), &keys),
        ComposerAction::None
    );
    assert!(!composer.mention_open());
    // A sentence going on after the @ shows no menu.
    typed(&mut composer, &keys, " and so on");
    let shown = drawn(&composer, 50, 8);
    assert_eq!(shown[5], "", "{shown:?}");
    // Another @ opens it again.
    typed(&mut composer, &keys, " @");
    assert!(composer.mention_open());
    // So does the same one, taken out or cleared and typed anew.
    for cleared in [false, true] {
        composer.set_text("");
        typed(&mut composer, &keys, "@");
        composer.key(press(KeyCode::Esc, KeyModifiers::empty()), &keys);
        assert!(!composer.mention_open());
        if cleared {
            assert!(composer.clear());
        } else {
            composer.key(press(KeyCode::Backspace, KeyModifiers::empty()), &keys);
        }
        typed(&mut composer, &keys, "@d");
        assert!(composer.mention_open(), "{cleared}");
    }
    // An e-mail address is no mention.
    composer.set_text("me@home");
    assert!(!composer.mention_open());
}

#[test]
fn the_at_menus_highlight_stays_on_its_mention_as_the_rows_move() {
    let keys = ChatKeys::default();
    let agents = |ids: &[&str]| -> Vec<Mention> {
        ids.iter()
            .map(|id| Mention {
                kind: "agent",
                id: (*id).into(),
                name: format!("Agent {id}"),
                details: Vec::new(),
            })
            .collect()
    };
    let draw = |composer: &Composer, ids: &[&str]| {
        crate::test_support::trimmed(40, 12, |frame| {
            let area = Rect::new(0, 10, 40, 2);
            let _ = composer.draw(
                frame,
                area,
                &[],
                false,
                &named(&agents(ids)),
                &Images::new(None),
            );
        });
    };
    let hit =
        |composer: &mut Composer, code| composer.key(press(code, KeyModifiers::empty()), &keys);
    let open = || {
        let mut composer = Composer::new();
        typed(&mut composer, &keys, "@");
        draw(&composer, &["a", "b", "c", "d"]);
        composer
    };

    // Not moved: the first row, whichever agent comes to it.
    let mut composer = open();
    draw(&composer, &["d", "a", "b", "c"]);
    hit(&mut composer, KeyCode::Enter);
    assert_eq!(composer.text(), "@Agent d ");

    // Moved: the same agent, up or down the list; ↓ goes on from there.
    let mut composer = open();
    hit(&mut composer, KeyCode::Down);
    hit(&mut composer, KeyCode::Down);
    draw(&composer, &["c", "a", "b", "d"]);
    draw(&composer, &["d", "a", "c", "b"]);
    hit(&mut composer, KeyCode::Down);
    draw(&composer, &["b", "d", "a", "c"]);
    hit(&mut composer, KeyCode::Enter);
    assert_eq!(composer.text(), "@Agent b ");

    // Gone: the nearest row, and that agent from then on.
    let mut composer = open();
    hit(&mut composer, KeyCode::Up);
    draw(&composer, &["a", "b", "c"]);
    draw(&composer, &["c", "a", "b"]);
    hit(&mut composer, KeyCode::Tab);
    assert_eq!(composer.text(), "@Agent c ");

    // Another word starts from its first row, a shorter one too.
    let mut composer = open();
    typed(&mut composer, &keys, "ag");
    draw(&composer, &["a", "b", "c"]);
    hit(&mut composer, KeyCode::Down);
    hit(&mut composer, KeyCode::Backspace);
    draw(&composer, &["a", "b", "c"]);
    hit(&mut composer, KeyCode::Enter);
    assert_eq!(composer.text(), "@Agent a ");
}

#[test]
fn send_queue_leave_and_stop() {
    let keys = ChatKeys::default();
    let mut composer = Composer::new();
    let at = |composer: &mut Composer, code, modifiers| composer.key(press(code, modifiers), &keys);
    assert_eq!(
        at(&mut composer, KeyCode::Enter, KeyModifiers::empty()),
        ComposerAction::Send
    );
    assert_eq!(
        at(&mut composer, KeyCode::Enter, KeyModifiers::CONTROL),
        ComposerAction::Queue
    );
    assert_eq!(
        at(&mut composer, KeyCode::Char('q'), KeyModifiers::ALT),
        ComposerAction::Queue
    );
    assert_eq!(
        at(&mut composer, KeyCode::Esc, KeyModifiers::empty()),
        ComposerAction::Leave
    );
    assert_eq!(
        at(&mut composer, KeyCode::Char('x'), KeyModifiers::CONTROL),
        ComposerAction::Stop
    );
    assert_eq!(
        at(&mut composer, KeyCode::Left, KeyModifiers::empty()),
        ComposerAction::None
    );
}

fn commands() -> Vec<(String, String)> {
    [
        ("compact", "Compact the conversation"),
        ("clear", "Start over"),
        ("model", "Pick a model"),
        ("review", "Review changes"),
    ]
    .iter()
    .map(|(n, d)| ((*n).to_owned(), (*d).to_owned()))
    .collect()
}

#[test]
fn the_slash_menu_picks_a_command() {
    let keys = ChatKeys::default();
    let mut composer = Composer::new();
    typed(&mut composer, &keys, "/c");
    let shown = screen(&composer, &commands(), 40, 8);
    // Descriptions start in one column.
    assert_eq!(shown[2], "/clear    Start over");
    assert_eq!(shown[3], "/compact  Compact the conversation");
    assert_eq!(shown[7], "› /c");
    // Enter sends what is typed until an arrow highlights a command.
    assert_eq!(
        composer.key(press(KeyCode::Enter, KeyModifiers::empty()), &keys),
        ComposerAction::Send
    );
    composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
    composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
    assert_eq!(
        composer.key(press(KeyCode::Enter, KeyModifiers::empty()), &keys),
        ComposerAction::Changed
    );
    assert_eq!(composer.text(), "/compact ");
    let shown = screen(&composer, &commands(), 40, 8);
    assert!(!shown.iter().any(|line| line.starts_with("/clear")));
    // Tab completes the best match; Esc closes the menu, not the box.
    composer.set_text("/rev");
    screen(&composer, &commands(), 40, 8);
    composer.key(press(KeyCode::Tab, KeyModifiers::empty()), &keys);
    assert_eq!(composer.text(), "/review ");
    composer.set_text("/m");
    screen(&composer, &commands(), 40, 8);
    assert_eq!(
        composer.key(press(KeyCode::Esc, KeyModifiers::empty()), &keys),
        ComposerAction::None
    );
    let shown = screen(&composer, &commands(), 40, 8);
    assert!(!shown.iter().any(|line| line.starts_with("/model")));
    assert_eq!(
        composer.key(press(KeyCode::Esc, KeyModifiers::empty()), &keys),
        ComposerAction::Leave
    );
}

#[test]
fn the_menu_says_which_of_how_many_show_and_when_it_loads() {
    let keys = ChatKeys::default();
    let many: Vec<(String, String)> = (1..=9)
        .map(|n| (format!("cmd{n}"), format!("Command {n}")))
        .collect();
    let mut composer = Composer::new();
    typed(&mut composer, &keys, "/c");
    let shown = screen(&composer, &many, 40, 12);
    assert_eq!(shown[3], "/cmd1  Command 1");
    assert_eq!(shown[9], "1–6 of 9 · ↑↓ for more");
    assert!(composer.menu_open());
    // The window follows the highlighted command.
    for _ in 0..8 {
        composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
    }
    let shown = screen(&composer, &many, 40, 12);
    assert_eq!(shown[3], "/cmd3  Command 3");
    assert_eq!(shown[9], "3–8 of 9 · ↑↓ for more");
    // Before the chat's commands arrive.
    let shown = drawn(&composer, &[], true, 40, 6);
    assert_eq!(shown[3], "Loading commands…");
    // A chat with none, or none matching, says so.
    let shown = drawn(&composer, &[], false, 40, 6);
    assert_eq!(shown[3], "No commands in this chat");
    let shown = drawn(&composer, &[("help".into(), "Help".into())], false, 40, 6);
    assert_eq!(shown[3], "No command matches “/c”");
}

#[test]
fn it_wraps_grows_and_quotes_the_reply() {
    let keys = ChatKeys::default();
    let mut composer = Composer::new();
    composer.reply_to = Some(("12".to_owned(), "The plan has three parts".to_owned()));
    typed(&mut composer, &keys, "one two three four five six seven");
    assert_eq!(composer.height(20, 60, &Images::new(None)), 5);
    // A third of a short chat, three rows at least.
    assert_eq!(composer.height(20, 9, &Images::new(None)), 3);
    let shown = screen(&composer, &[], 20, 6);
    assert_eq!(
        shown,
        [
            "",
            "────────────────────",
            "↩ Replying to The p",
            "› one two three",
            "  four five six",
            "  seven",
        ]
    );
}

#[test]
fn photos_are_named_by_place_and_renumbered_when_one_goes() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, bytes: &[u8]| {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        Attachment::from_path(&path).unwrap()
    };
    let png = b"\x89PNG\r\n\x1a\nphoto";
    let keys = ChatKeys::default();
    let mut composer = Composer::default();
    composer
        .attach(vec![
            file("a.png", png),
            file("notes.txt", b"words"),
            file("b.png", png),
        ])
        .unwrap();
    let offered: Vec<String> = composer
        .photo_mentions()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(offered, ["Photo 1", "Photo 3"]);
    typed(
        &mut composer,
        &keys,
        "compare @Photo 3 with @Photo 1, not @Photo 2",
    );
    assert_eq!(
        composer.references(),
        [("photo", "1".to_owned()), ("photo", "3".to_owned())]
    );
    // The first photo goes: its name with it, the third becomes the second.
    composer.remove_chip(0);
    assert_eq!(composer.text(), "compare @Photo 2 with , not @Photo 1");
    assert_eq!(composer.references(), [("photo", "2".to_owned())]);
}
