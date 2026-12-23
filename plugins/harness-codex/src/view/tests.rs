//! What is open on real screens of 0.179 and 0.153.4, as a terminal showed them.

use super::*;
use crate::composer::holds;
use crate::composer::tests::{FORMS, Form, drawn};

/// The cursor is `▮` in them, and what stands between two `~` is dim.
const SCREENS: &str = include_str!("screens.txt");

fn screen(name: &str) -> String {
    let at = SCREENS.find(&format!("=== {name}\n")).expect(name);
    let screen = SCREENS[at..].split_once('\n').unwrap().1;
    screen.split("\n=== ").next().unwrap().replace('▮', "\0")
}

/// What has the keys on `screen`, whatever the terminal's colours.
fn read(screen: &str) -> Option<Holds> {
    let read = |form| holds(&drawn(form, screen), "hello");
    let first = read(Form::Bare);
    assert!(FORMS.iter().all(|form| read(*form) == first), "{screen}");
    first
}

fn picks(screen: &str) -> (String, Vec<DialogOption>) {
    match read(screen) {
        Some(Holds::View(Blocker::Choice {
            question, options, ..
        })) => (question.unwrap_or_default(), options),
        other => panic!("no choice but {other:?} on\n{screen}"),
    }
}

fn shows(screen: &str) -> String {
    match read(screen) {
        Some(Holds::View(Blocker::Unknown { text })) => text,
        other => panic!("no text but {other:?} on\n{screen}"),
    }
}

#[test]
fn a_menu_or_a_question_is_its_question_and_its_numbered_options() {
    for (name, asks, first, last) in [
        (
            "179 model",
            "Select Model and Effort\nMore options are in the terminal.",
            "GPT-6.3-Astra",
            "GPT-6-Luna",
        ),
        (
            "179 hooks review",
            "Hooks need review\n1 hook is new or changed.",
            "Review hooks",
            "Continue without trusting (hooks won't run)",
        ),
        (
            "179 permissions",
            "Update Model Permissions",
            "Ask for approval",
            "Read Only (current)",
        ),
        (
            "179 memories",
            "Enable memories?\nMemories are disabled in this TUI session.",
            "Yes, enable",
            "Not now",
        ),
        ("179 feedback", "How was this?", "bug", "other"),
        (
            "179 question",
            "Question 1/1\nWhich colour should it be?",
            "Red (Recommended)",
            "None of the above",
        ),
        (
            "179 mcp",
            "Field 1/1\nServer: asker\nAllow the asker to go on?\nWay",
            "north",
            "south",
        ),
        (
            "179 trust",
            "Folder access\n/home/me/app\nTrust this folder?",
            "Trust and continue",
            "Back to Agent Command Center",
        ),
        (
            "153 model",
            "Select Model and Effort\nAccess legacy models by running codex -m <model_name> or in your config.toml",
            "gpt-6-astra (default)",
            "gpt-5.2",
        ),
        (
            "153 permissions",
            "Update Model Permissions",
            "Ask for approval",
            "Full Access",
        ),
        (
            "153 memories",
            "Enable memories?\nMemories are currently disabled in your config.",
            "Yes, enable",
            "Not now",
        ),
        ("153 feedback", "How was this?", "bug", "other"),
        (
            "153 question",
            "Question 1/1\nWhich colour should it be?",
            "Red (Recommended)",
            "None of the above",
        ),
        (
            "153 trust",
            "> You are in /workspace/project\nDo you trust the contents of this directory?",
            "Yes, continue",
            "No, quit",
        ),
    ] {
        let (question, options) = picks(&screen(name));
        assert!(question.starts_with(asks), "{name}: {question}");
        assert_eq!(options.first().unwrap().label, first, "{name}");
        assert_eq!(options.last().unwrap().label, last, "{name}");
    }
    let (_, options) = picks(&screen("153 permissions"));
    assert_eq!(
        options[0].description.as_deref(),
        Some(
            "Codex can read and edit files in the current workspace, and run commands. Approval is required to access the internet or edit other files."
        )
    );
}

/// Codex numbers what can be picked, up to nine; what has no number is no part
/// of the option above it.
#[test]
fn a_row_without_a_number_is_none_to_pick() {
    let menu = |rows: &str| {
        format!(
            "  Background server\n\n{rows}\n\n  Press enter to confirm or esc to go back\n{:90}.\n",
            ""
        )
    };
    let labels = |rows: &str| {
        let (question, options) = picks(&menu(rows));
        let said = |one: DialogOption| match one.description {
            Some(more) => format!("{}: {more}", one.label),
            None => one.label,
        };
        let more = question.contains(MORE_SAID);
        (options.into_iter().map(said).collect::<Vec<_>>(), more)
    };
    let (shown, more) = labels(
        "› 1. Restart it\n     Update it (disabled)  Installed another way\n                           and not by Codex\n  2. Stop it  Ends its turns\n     Remove it\n  3. Back",
    );
    assert_eq!(shown, ["Restart it", "Stop it: Ends its turns", "Back"]);
    assert!(!more);
    // The rest of a label or a description that found no room.
    let (shown, _) = labels(
        "› 1. A label that goes on and on until the pane it is drawn in has no room for the rest of\n     what it says\n  2. Stop it  A description that goes on until the pane it is drawn in has no room for the\n              rest of it",
    );
    assert!(shown[0].ends_with("the rest of what it says"), "{shown:?}");
    assert!(shown[1].ends_with("room for the rest of it"), "{shown:?}");
    // One of a menu as wide as it gets goes on in its own column, and so does
    // what is said of it.
    let label = |rows: &str| {
        let menu = format!(
            "  Pick one\n\n{rows}\n\n  enter select · esc back\n{:79}.\n",
            ""
        );
        picks(&menu).1.remove(0)
    };
    let wrapped = label(
        "› 1. Keep the current schema and add one nullable    Safe, and it takes no\n     column for now                                  time.\n  2. Move it                                         Slow.",
    );
    assert_eq!(
        wrapped.label,
        "Keep the current schema and add one nullable column for now"
    );
    assert_eq!(
        wrapped.description.as_deref(),
        Some("Safe, and it takes no time.")
    );
    let nine: String = (1..=9).map(|at| format!("  {at}. Model {at}\n")).collect();
    let (shown, more) = labels(&format!("{}     Model 10", nine.replacen(' ', "›", 1)));
    assert_eq!((shown.len(), shown[8].as_str(), more), (9, "Model 9", true));
}

/// Codex's logo turns above its first question, which stays the same one.
#[test]
fn the_logo_is_no_part_of_the_first_question() {
    let said = "  Welcome to Codex, OpenAI's command-line coding agent\n\n> You are in /work\n\n  Do you trust the contents of this directory?\n\n";
    let asked = "Welcome to Codex, OpenAI's command-line coding agent\n> You are in /work\nDo you trust the contents of this directory?";
    for logo in [
        "             _*,`+*|ecx",
        "      `~~_**\\|_,+/=`\n             ``",
    ] {
        let menu = format!(
            "{logo}\n\n{said}› 1. Yes, continue\n  2. No, quit\n\n  Press enter to continue\n"
        );
        assert_eq!(picks(&menu).0, asked);
        let list = "  Welcome to Codex\n\n  Sign in\n\n  Press enter to continue";
        assert_eq!(
            shows(&format!("{logo}\n\n{list}\n")),
            "Welcome to Codex\nSign in\nPress enter to continue"
        );
    }
}

/// A list of no numbers, and a field without the cursor: the owner reads it,
/// and answers there.
#[test]
fn any_other_view_is_its_text() {
    for (name, first, last) in [
        (
            "179 resume",
            "Resume a previous session",
            "^o comfortable view ^t transcript ^e expand ↑/↓ browse",
        ),
        (
            "179 question notes",
            "Question 1/1",
            "tab or esc to clear notes | enter to submit answer",
        ),
        (
            "179 agents",
            "Command Center by Project ^g",
            "? help · esc back · ↑/↓ move …",
        ),
        (
            "179 warnings",
            "Warnings",
            "k keep & next · esc dismiss & close · ^o copy",
        ),
        (
            "153 resume",
            "Resume a previous session",
            "ctrl+o comfortable view ctrl+t transcript ctrl+e expand ↑/↓ browse",
        ),
        (
            "153 question notes",
            "Question 1/1",
            "tab or esc to clear notes | enter to submit answer",
        ),
    ] {
        let text = shows(&screen(name));
        assert!(text.contains(first), "{name}: {text}");
        assert!(text.ends_with(last), "{name}: {text}");
        for above in ["OpenAI Codex", "Worked for"] {
            assert!(!text.contains(above), "{name}: {text}");
        }
    }
}

/// The transcript, whatever a message in it looks like, and a diff: closed by
/// the key they list, as Esc goes back through the prompts there.
#[test]
fn a_text_over_the_whole_screen_asks_nothing() {
    let message = "\n› 1. fix the first\n  2. fix the second\n\n";
    let rule = "─".repeat(30);
    for (title, keys, closes) in [
        (
            "T R A N S C R I P T",
            " q close · f3 find · esc browse prompts",
            Some('q'),
        ),
        (
            "T R A N S C R I P T",
            " q close · f3 find · esc browse prompts · → to edit next · enter to edit message",
            Some('q'),
        ),
        (
            "T R A N S C R I P T",
            " q to quit   esc to edit prev",
            Some('q'),
        ),
        ("D I F F", " x close", Some('x')),
        ("D I F F", " ctrl + x close", None),
    ] {
        let screen = format!(
            "/ {title} / / / / / / /\n{message}{rule} 100% ─\n ↑/↓ to scroll · pgup/pgdn to page\n{keys}\n"
        );
        let name = title.replace(' ', "");
        let (text, key) = match read(&screen) {
            Some(Holds::View(Blocker::Pager { text, key })) => (text, Some(key)),
            Some(Holds::View(Blocker::Unknown { text })) => (text, None),
            other => panic!("{other:?} on\n{screen}"),
        };
        assert_eq!(key, closes, "{screen}");
        assert!(text.starts_with(&format!("{name}\n")), "{text}");
        assert!(text.contains("2. fix the second"), "{text}");
    }
}

/// A field that opens the next view is no composer: Esc there loses its words.
#[test]
fn the_editor_of_a_preset_is_a_view() {
    for keys in [
        "enter choose slot · esc back",
        "enter review changes · esc back",
    ] {
        let editor = format!("  New preset\n\n› Review the changes\n  for safety\0\n\n  {keys}\n");
        assert!(shows(&editor).starts_with("New preset"), "{keys}");
    }
    // A list under the composer keeps its text there.
    for keys in ["enter insert · esc close", "enter/tab insert · esc close"] {
        let screen = format!("≡\n› see @src\0\n≡\n  {keys}\n");
        let held = read(&screen);
        assert!(
            matches!(held, Some(Holds::Draft { .. })),
            "{keys}: {held:?}"
        );
    }
}

/// One too long keeps the title it is known by, as its rows change.
#[test]
fn a_long_view_keeps_its_title() {
    let list = |own: &str| {
        let rows: String = (0..60).map(|at| format!("  {own} {at}\n")).collect();
        shows(&format!(
            "  Resume a previous session\n\n{rows}\n  enter resume · esc back\n"
        ))
    };
    for own in ["a session", &"a session of many words ".repeat(4)] {
        let text = list(own);
        assert!(
            text.starts_with("Resume a previous session\n\u{2026}\n"),
            "{text}"
        );
        assert!(text.ends_with("59\nenter resume · esc back"), "{text}");
        assert!(text.chars().count() < 2000);
    }
}

#[test]
fn an_approval_is_no_question() {
    for name in ["179 approval", "153 approval"] {
        assert_eq!(read(&screen(name)), Some(Holds::Approval), "{name}");
    }
}

/// Nothing is typed there either, and nothing is put to the owner.
#[test]
fn a_screen_that_shows_nothing_known_is_not_known() {
    for screen in [
        "",
        "$ codex\n",
        "RAW FIXTURE READY\n$ \n",
        "Steps:\n1. Build it\n2. Ship it\n",
        "  >_ OpenAI Codex (v0.179.0)\n     /home/me/app\n",
        "• It says\n\n  Working (3s • esc to interrupt)\n",
    ] {
        assert_eq!(read(screen), None, "{screen}");
    }
}

/// Codex 0.179's agents overview where it covers the conversation, or stands
/// beside it with the keys elsewhere.
#[test]
fn the_agents_overview_holds_the_terminal_while_it_has_the_keys() {
    let alone = "  Agent command center  Group: Project  ⌃g\n   All 2   Needs you 1   Working 1   Ready 0   Inactive 0\n  ──────────────────────────────\n      Tasks                │ Task details\n  /tmp/project  2          │\n  › ● Build the dashboard  │ Build the dashboard\n    ● Repair               │ ● Needs input\n\n  ? help · esc back · ↑/↓ move · enter open · n new\n";
    assert!(shows(alone).starts_with("Agent command center Group: Project"));
    let beside = "  Command Center  by Project  ^g    │\n   All 1   Needs you 0           ›  │ • reply to hello\n  ────────────────────────────────  │\n  /tmp/projA  1                     │ ≡\n  › ○ hello                         │ ≡› \0~Ask Codex to do anything~\n      Ready                         │ ≡\n                                    │   mock-model default · /tmp/projA\n  ^x a focus Command Center         │   ← for agents";
    for form in FORMS {
        assert_eq!(
            holds(&drawn(form, beside), "hello"),
            Some(Holds::Empty),
            "{form:?}"
        );
    }
}

/// The screens a chat meets, each read as the owner answers it, and each
/// answer's keys.
#[test]
fn the_owner_answers_a_menu_by_digit_and_a_list_with_esc() {
    use vendetta_harness::native::{Dialog, DialogAnswer, DialogChoice, DialogKey};
    let open = |name: &str| {
        let Some(Holds::View(blocker)) = read(&screen(name)) else {
            panic!("{name} is no view");
        };
        let shown = blocker.fill(Dialog {
            id: "0".repeat(32),
            header: None,
            question: None,
            options: Vec::new(),
            answer: None,
            asks: false,
        });
        shown.validate().unwrap();
        shown
    };
    let keys = |dialog: &Dialog, at| dialog.keys(&DialogChoice::Option(at)).unwrap();
    let asks = open("179 question");
    let labels: Vec<_> = asks.options.iter().map(|one| one.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Red (Recommended)",
            "Blue",
            "None of the above",
            "Cancel (Esc)",
            "Leave it"
        ]
    );
    assert_eq!(
        asks.answer,
        Some(DialogAnswer::Screen {
            picks: 3,
            panel: false,
            words: true
        })
    );
    assert_eq!(keys(&asks, 1), [DialogKey::Char('2')]);
    assert_eq!(keys(&asks, 3), [DialogKey::Escape]);
    assert!(asks.leaves(&DialogChoice::Option(4)) && keys(&asks, 4).is_empty());
    let list = open("179 resume");
    assert_eq!(keys(&list, 0), [DialogKey::Escape]);
    assert!(list.leaves(&DialogChoice::Option(1)));
}

/// A field with the cursor, wherever a view draws it: what it asks, and
/// whether it holds the owner's words.
#[test]
fn a_field_is_what_it_asks_and_what_is_in_it() {
    use vendetta_harness::native::FieldText::{Empty, Other, Same};
    let notes = "Question 1/1\nWhich colour should it be?\n2. Blue Cold.";
    let server = "Field 1/1\nServer: asker\nFill this in, please.";
    let aside = "1 of 2\nWhich way should it go?\n1. Left\n2. Right";
    for (name, asks, holds, held, error) in [
        ("179 question own notes", notes, "my note", Same, None),
        ("179 question own notes", notes, "my notes", Other, None),
        ("179 question notes empty", notes, "", Empty, None),
        ("179 text", &format!("{server}\nName"), "Ada", Empty, None),
        ("179 number", &format!("{server}\nShare"), "7", Other, None),
        (
            "179 number refused",
            &format!("{server}\nShare"),
            "500",
            Same,
            Some("Enter a value of at most 100."),
        ),
        ("179 rename", "Rename thread", "HELLO", Same, None),
        (
            "179 review instructions",
            "Custom review instructions",
            "x",
            Empty,
            None,
        ),
        ("153 question own notes", notes, "my note", Same, None),
        ("153 question notes empty", notes, "", Empty, None),
        (
            "153 text",
            "Field 1/1\nFill this in, please.\nName",
            "Ada",
            Empty,
            None,
        ),
        ("153 rename", "Rename thread", "HELLO", Same, None),
        (
            "153 review instructions",
            "Custom review instructions",
            "x",
            Empty,
            None,
        ),
        ("179 question aside other", aside, "Bridge", Empty, None),
        ("179 question aside words", aside, "Straight on", Same, None),
    ] {
        for form in FORMS {
            assert_eq!(
                on(form, name, holds),
                Some(Holds::View(Blocker::Field {
                    question: Some(asks.to_owned()),
                    text: held,
                    error: error.map(str::to_owned),
                })),
                "{form:?} {name}"
            );
        }
    }
}

/// Several lines of the owner's, a blank one too, are one answer.
#[test]
fn a_field_holds_all_the_lines_of_an_answer() {
    use vendetta_harness::native::FieldText::{Other, Same};
    for (name, empty, own) in [
        (
            "179 text",
            "  \u{203a} ~\0Type your answer~",
            "  \u{203a} one\n    two\n\n    three\0",
        ),
        (
            "179 rename",
            "\u{203a} HELLO\0",
            "\u{203a} one\n  two\n\n  three\0",
        ),
        (
            "153 rename",
            "\u{258c} HELLO\0",
            "\u{258c} one\n\u{258c} two\n\u{258c}\n\u{258c} three\0",
        ),
    ] {
        let screen = screen(name);
        assert!(screen.contains(empty), "{name}");
        let screen = screen.replace(empty, own);
        for form in FORMS {
            for (text, held) in [("one\ntwo\n\nthree", Same), ("three", Other)] {
                let holds = holds(&drawn(form, &screen), text);
                let Some(Holds::View(Blocker::Field { text, question, .. })) = holds else {
                    panic!("{form:?} {name}: {holds:?}");
                };
                assert_eq!(text, held, "{form:?} {name}");
                assert!(!question.unwrap().contains("one"), "{form:?} {name}");
            }
        }
    }
}

/// The conversation's last line ends right above one drawn beside a bar.
#[test]
fn a_field_beside_a_bar_asks_nothing_of_the_conversation_above_it() {
    let title = "\u{258c} Rename thread";
    let screen = screen("153 rename");
    assert!(screen.contains(title));
    let screen = screen.replace(
        title,
        &format!("\u{25a0} Interrupted. Report the\nissue.\n\n{title}"),
    );
    for form in FORMS {
        let Some(Holds::View(Blocker::Field { question, .. })) = holds(&drawn(form, &screen), "x")
        else {
            panic!("{form:?}");
        };
        assert_eq!(question.as_deref(), Some("Rename thread"), "{form:?}");
    }
}

fn on(form: Form, name: &str, text: &str) -> Option<Holds> {
    holds(&drawn(form, &screen(name)), text)
}

/// Where Enter opens a field at an option, or it is one, the owner answers in
/// their own words there, and the option that is a field is not picked.
#[test]
fn a_question_says_where_the_owners_own_words_go() {
    for (name, labels, at) in [
        (
            "179 question",
            &["Red (Recommended)", "Blue", "None of the above"][..],
            Some(2),
        ),
        ("179 question aside", &["Left", "Right"], Some(2)),
        (
            "179 review",
            &[
                "Review against a base branch",
                "Review uncommitted changes",
                "Review a commit",
                "Custom review instructions",
            ],
            None,
        ),
    ] {
        let Some(Holds::View(Blocker::Choice {
            options,
            cursor,
            words,
            ..
        })) = read(&screen(name))
        else {
            panic!("{name} is no choice");
        };
        let shown: Vec<_> = options.iter().map(|one| one.label.as_str()).collect();
        assert_eq!(shown, labels, "{name}");
        assert_eq!((cursor, words), (Some(0), at), "{name}");
    }
}

#[test]
fn words_that_only_count_are_the_same_ones() {
    for (line, said) in [
        ("Question 1/2 (2 unanswered)", "Question 1/2"),
        ("Field 1/1 (1 required unanswered)", "Field 1/1"),
        (
            "Question 1/1 (1 unanswered) \u{b7} auto-resolves in 0:12",
            "Question 1/1",
        ),
        (
            "Keep it (all unanswered) today",
            "Keep it (all unanswered) today",
        ),
    ] {
        assert_eq!(words(line), said);
    }
}
