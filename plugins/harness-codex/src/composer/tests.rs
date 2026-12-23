//! Codex 0.179's composer in each form it is drawn in, and what looks like one.

use super::*;
use vendetta_harness::native::Run;

/// Whether `drawn` shows a composer that has the keys, by what is in it.
fn typed(drawn: &Drawn, text: &str) -> Option<Holds> {
    holds(drawn, text).filter(|holds| !matches!(holds, Holds::View(_) | Holds::Approval))
}

/// How Codex draws its composer, by what it knows of the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// Its background is not known: a detached tmux.
    Ruled,
    /// It is: Kitty, or tmux with such a terminal attached.
    Shaded,
    /// It has 16 colours.
    Bare,
}

pub(crate) const FORMS: [Form; 3] = [Form::Ruled, Form::Shaded, Form::Bare];

/// `screen` as cells. `\0` is where the cursor shows, and what stands between
/// two `~` is dim. A row of the composer is what follows `≡`, to the next one or
/// to the end; one with nothing in it, not even a blank, is what `form` puts
/// around it.
pub(crate) fn drawn(form: Form, screen: &str) -> Drawn {
    const WIDTH: usize = 100;
    let mut cursor = None;
    let mut rows = Vec::new();
    for (row, line) in screen.lines().enumerate() {
        let mut runs: Vec<Run> = Vec::new();
        let (mut column, mut dim) = (0, false);
        for (nth, part) in line.split('≡').enumerate() {
            let composer = nth == 1;
            let mut part = part.to_owned();
            let closed = line.matches('≡').count() > 1;
            let edge = part.is_empty() || (closed && part.trim().is_empty());
            if composer && !closed {
                part.push_str(&" ".repeat(WIDTH - column - part.chars().count()));
            }
            if composer && edge && form == Form::Ruled {
                part = part.replace(' ', RULE);
            }
            for c in part.chars() {
                match c {
                    '\0' => cursor = Some((u16::try_from(column).unwrap(), row as u16)),
                    '~' => dim = !dim,
                    _ => {
                        column += c.width().unwrap();
                        runs.push(Run {
                            text: c.into(),
                            background: (composer && form == Form::Shaded)
                                .then(|| "#2d2d33".into()),
                            dim,
                        });
                    }
                }
            }
        }
        runs.dedup_by(|next, run| {
            let same = (&next.background, next.dim) == (&run.background, run.dim);
            if same {
                run.text.push_str(&next.text);
            }
            same
        });
        rows.push(runs);
    }
    Drawn { rows, cursor }
}

/// The composer with `rows` in it.
fn holding(rows: &[&str]) -> String {
    let rows: String = rows.iter().map(|row| format!("≡{row}\n")).collect();
    format!("› hi\n\n• It says\n\n≡\n{rows}≡\n  gpt-6 · ~/app · BETA\n  ← for agents")
}

#[test]
fn an_empty_composer_takes_what_is_typed() {
    for form in FORMS {
        for (row, takes) in [
            ("› \0~Ask Codex to do anything~", true),
            ("› \0~Ask a follow-up question~", true),
            // At the highest effort, and with the stars one of its models has.
            ("» \0~Ask Codex to do anything~", true),
            ("› \0~Ask Codex to do anything~    ✦", true),
            // As much of it as a narrow pane has room for.
            ("› \0~Ask Codex~", true),
            ("› \0~Ask a foll~", true),
            // Something floats over it.
            ("› ~Ask Codex to do anything~", false),
            // Typed by the owner, or beside what has the keys, or a command
            // for the shell.
            ("› Ask Codex to do anything\0", false),
            ("› half a message\0", false),
            ("› Ask Codex to do anything", false),
            ("›", false),
            ("! \0", false),
        ] {
            let screen = holding(&[row]);
            let holds = typed(&drawn(form, &screen), "/status");
            assert_eq!(holds == Some(Holds::Empty), takes, "{form:?} {row}");
            assert_ne!(holds, Some(Holds::Text), "{form:?} {row}");
        }
        // One that takes no text is none to type into, nor a draft.
        let owned = holding(&["› \0~Viewing sub-agent — direct input is disabled~"]);
        assert_eq!(holds(&drawn(form, &owned), "x"), None, "{form:?}");
        // In a low terminal nothing is over it.
        for (row, held) in [
            ("› \0~Ask Codex to do anything~", Holds::Empty),
            ("› x\0", Holds::Text),
        ] {
            let low = format!("≡{row}\n≡\n  gpt-6 · ~/app");
            assert_eq!(holds(&drawn(form, &low), "x"), Some(held), "{form:?}");
        }
        let hidden = holding(&["› ~Ask Codex to do anything~"]);
        // A search has the cursor in the line under it.
        let search = hidden.replace("  gpt-6 · ~/app · BETA", "  Find: \0");
        assert_eq!(typed(&drawn(form, &search), "x"), None, "{form:?}");
        // While the transcript is browsed the cursor is hidden, and a paste
        // goes back to the composer.
        for hints in [" transcript · ↑↓/jk scroll · esc back", " · esc", ""] {
            let browsed = hidden.replace("← for agents", &format!("Browsing{hints}"));
            let holds = typed(&drawn(form, &browsed), "x");
            assert_eq!(holds, Some(Holds::Empty), "{form:?} {hints}");
        }
        // Nor does it take one while a dialog floats over the conversation.
        let dialog = "          Enable memories?\n\n        › 1. Yes, enable\n          2. Not now\n\n          enter select · esc back";
        let floating = hidden.replace("• It says", dialog);
        assert_eq!(typed(&drawn(form, &floating), "x"), None, "{form:?}");
    }
}

#[test]
fn a_composer_holds_a_text_when_it_is_all_there_is() {
    let long = "please look at the parsers in this folder and say which one is slow";
    let many: String = (1..40).map(|line| format!("line {line}\n")).collect();
    let paste = format!("› [Pasted Content {} chars]\0", many.chars().count());
    let wrapped = [
        "› please look at the parsers in",
        "  this folder and say which one is",
        "  slow\0",
    ];
    for form in FORMS {
        let holds = |rows: &[&str], text: &str| typed(&drawn(form, &holding(rows)), text);
        let there = Some(Holds::Text);
        for (rows, text) in [
            (&["› /status\0"][..], "/status"),
            (&["› /status \0"], "/status "),
            (&["» /status\0"], "/status"),
            (&["› a │ b │› c\0"], "a │ b │› c"),
            (&["› 界面 ok 👩‍👩‍👧\0"], "界面 ok 👩‍👩‍👧"),
            (&["› one", " ", "  › two\0"], "one\n\n› two"),
            (
                &["› Ask Codex to do anything\0"],
                "Ask Codex to do anything",
            ),
            (&wrapped, long),
            // Scrolled, and one too long to show.
            (&["› line 37", "  line 38", "  line 39\0  ↑"], &many),
            (&[&paste], &many),
        ] {
            assert_eq!(holds(rows, text), there, "{form:?} {rows:?}");
        }
        for (rows, text, starts) in [
            (&["› /status it\0"][..], "/status", 0),
            (&["› /stat\0"], "/status", 5),
            (&["› half a /status\0"], "/status", 0),
            (&["› line 39\0"], &many, 0),
            // Scrolled, with its end gone.
            (&["› line 20", "  line 21", "  line 22\0  ↑"], &many, 18),
            (&["› [Pasted Content 7 chars]\0"], &many, 0),
        ] {
            let command = rows[0].starts_with("› /");
            let draft = Some(Holds::Draft { command, starts });
            assert_eq!(holds(rows, text), draft, "{form:?} {rows:?}");
        }
        // The keys went elsewhere since.
        assert_eq!(holds(&["› /status"], "/status"), None, "{form:?}");
        // What starts so runs in the shell, as it does when typed there.
        assert_eq!(holds(&["! ls -l\0"], "!ls -l "), there, "{form:?}");
        let other = holds(&["! ls -l\0"], "ls -l ");
        let draft = Holds::Draft {
            command: false,
            starts: 0,
        };
        assert_eq!(other, Some(draft), "{form:?}");
    }
}

/// Where a paste would be lost or press an entry: what has the keys hides the
/// cursor, or shows it in a field of its own.
#[test]
fn a_menu_a_question_or_the_transcript_is_no_composer() {
    let approval = "› ~Ask Codex to do anything~\n\n  Would you like to run this?\n\n≡› 1. Yes, proceed (y)\n  2. No (esc)\n\n  Press enter to confirm or esc to cancel";
    let field = "≡\n≡  Which one?\n≡\n≡  › 1. The first\n≡\n≡    › \0~Add notes~\n≡\n≡  enter to submit | esc to clear";
    let own = "≡\n≡  Which one?\n≡\n≡  › \0~Type your answer (optional)~\n≡\n≡  enter to submit";
    let transcript = "≡\n≡› Ask Codex to do anything\n≡\n• It says\n\n  Select Model\n\n› 1. gpt-6\n  2. gpt-5\n\n  Press enter to confirm";
    let shell = "$ codex\n› /status\n$ \0";
    for form in FORMS {
        for screen in [approval, field, own, transcript, shell, "", "\0", "›", "› "] {
            for text in ["/status", "1. Yes, proceed (y)"] {
                assert_eq!(typed(&drawn(form, screen), text), None, "{form:?} {screen}");
            }
        }
    }
    let nowhere = Drawn {
        rows: Vec::new(),
        cursor: Some((3, 90)),
    };
    assert_eq!(typed(&nowhere, "x"), None);
}

/// The agents overview is left of the conversation, a side chat right of it.
#[test]
fn beside_another_pane_the_composer_is_the_one_with_the_cursor() {
    let overview = |search: &str, own: &str| {
        format!(
            "  › ○ ALPHA           │ • It says\n  Ready               │\n  ──────────────      │ ≡\n  › {search:<18}│ ≡{own}\n  ──────────────      │ ≡\n  /tmp/other · ALPHA  │   gpt-6 · BETA\n  ^x a focus          │   ← for agents"
        )
    };
    let side = |left: &str, right: &str| {
        let shade = " ".repeat(22);
        let row = format!("{left:<22}");
        // The side chat's is the one with the shade, or the other.
        if left.contains('\0') {
            let row = format!("{left:<23}");
            format!(
                "• It says             │ hm\n≡{shade}≡│\n≡{row}≡│{right}\n≡{shade}≡│\n  gpt-6 · BETA        │  gpt-6 · side"
            )
        } else {
            format!(
                "• It says             │ hm\n{shade}│≡\n{row}│≡{right}\n{shade}│≡\n  gpt-6 · BETA        │  gpt-6 · side"
            )
        }
    };
    let empty = "› \0~Ask Codex to do anything~";
    for form in FORMS {
        for (screen, under) in [
            (overview("", empty), "gpt-6 · BETA"),
            (side("›", empty), "gpt-6 · side"),
        ] {
            let screen = drawn(form, &screen);
            assert_eq!(typed(&screen, "x"), Some(Holds::Empty), "{form:?}");
            assert!(composer(&screen).unwrap().under[0].contains(under));
        }
        let left = drawn(form, &side("› /status\0", "›"));
        assert_eq!(typed(&left, "/status"), Some(Holds::Text), "{form:?}");
        assert_eq!(composer(&left).unwrap().under, ["  gpt-6 · BETA"]);
        // The overview's own search has the keys.
        let searched = drawn(form, &overview("al\0", "›"));
        assert_eq!(typed(&searched, "al"), None, "{form:?}");
    }
}
