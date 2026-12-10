//! What holds omp's terminal instead of its editor, read off its screen: a
//! command typed there would go to the selector or view instead, its Enter
//! picking (`/tree` switches the session). Messages go natively past it.
use vendetta_harness::native::Blocker;

/// The lines a selector spans at most, from the bottom.
const VIEW_LINES: usize = 20;
/// The most a screen's text says in a chat, in characters.
const MAX_TEXT: usize = 1800;
/// Box drawing around a selector's rows, never their text.
const FRAME: &[char] = &[
    '\u{2502}', '\u{256d}', '\u{256e}', '\u{2570}', '\u{256f}', '\u{2500}', '\u{251c}', '\u{2524}',
    '\u{2534}', '\u{252c}', '\u{2588}', ' ',
];

/// What holds omp's terminal on `screen` (plain text, as its host captures
/// it): a selector omp draws, a titled frame (`╭─ Session Tree ─╮`) closed
/// (`╰──╯`) on the screen's last line, as its text; `None` for anything
/// else, and whenever its editor shows (the `╰─` line under its status line).
pub(crate) fn blocker(screen: &str) -> Option<Blocker> {
    let lines: Vec<&str> = screen
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    let bottom = &lines[lines.len().saturating_sub(12)..];
    if bottom
        .iter()
        .any(|line| line.starts_with("\u{2570}\u{2500}") && !line.ends_with('\u{256f}'))
    {
        return None;
    }
    let last = lines.last()?;
    if !(last.starts_with("\u{2570}\u{2500}") && last.ends_with('\u{256f}')) {
        return None;
    }
    let view = &lines[lines.len().saturating_sub(VIEW_LINES)..];
    let top = view.iter().rposition(|line| {
        line.strip_prefix("\u{256d}\u{2500} ")
            .is_some_and(|title| title.chars().next().is_some_and(char::is_alphanumeric))
    });
    // A selector taller than the view shows its rows without its title.
    let tall = top.is_none()
        && view.len() == VIEW_LINES
        && view
            .iter()
            .all(|line| line.starts_with(['\u{2502}', '\u{251c}', '\u{2570}']));
    if top.is_none() && !tall {
        return None;
    }
    Some(Blocker::Unknown {
        text: text(top.map_or(view, |top| &view[top..])),
    })
}

/// Rows as a chat shows them: each row's words without its frame, the last
/// of them where too long.
fn text(lines: &[&str]) -> String {
    let rows: Vec<String> = lines
        .iter()
        .map(|line| {
            line.trim_matches(FRAME)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|row| !row.is_empty() && !row.chars().all(|c| FRAME.contains(&c)))
        .collect();
    let mut kept = Vec::new();
    let mut size = 0;
    for row in rows.iter().rev() {
        size += row.chars().count() + 1;
        if size > MAX_TEXT {
            break;
        }
        kept.push(row.as_str());
    }
    kept.reverse();
    kept.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = " π > ⬢ Fixture A > 🗑 p/project ▶─0.6%────────╎──┃────128K─\n";

    #[test]
    fn the_editor_holds_nothing() {
        let idle = format!(" MSG\n REPLY_1\n╰┄┄┄┄┄╯\n{STATUS}╰─\n");
        assert_eq!(blocker(&idle), None);
        let typing = format!(
            "{STATUS}╰─ /extensions\n❯ 🧩 extensions  Open Extension Control Center\n  ↻  loop        Loop: off\n"
        );
        assert_eq!(blocker(&typing), None);
        assert_eq!(blocker(""), None);
    }

    #[test]
    fn an_unknown_screen_holds_nothing() {
        assert_eq!(blocker("RAW FIXTURE READY\n$ \n"), None);
        // A reply's box is no selector.
        assert_eq!(blocker(" MSG\n╭┄┄┄┄╮\n┆ REPLY ┆\n╰┄┄┄┄╯\n"), None);
        assert_eq!(blocker("╭──────╮\n│ boxed │\n╰──────╯\n"), None);
    }

    #[test]
    fn a_selector_is_its_framed_text() {
        let login = " REPLY_5\n╭─ Select provider to login ─────────────╮\n│ ❯ ChatGPT Plus/Pro (Codex Subscription) █ │\n│   Anthropic (Claude Pro/Max)            │ │\n│ Type to search                          │\n╰─────────────────────────────────────────╯\n";
        let Some(Blocker::Unknown { text }) = blocker(login) else {
            panic!("not unknown");
        };
        assert_eq!(
            text,
            "Select provider to login\n❯ ChatGPT Plus/Pro (Codex Subscription)\nAnthropic (Claude Pro/Max)\nType to search"
        );
    }

    /// The selector as the owner answers it from a chat: its text, then
    /// Esc, which closes it, or leaving it.
    fn answered_from_a_chat(screen: &str, title: &str) {
        use vendetta_harness::native::{Dialog, DialogChoice, DialogKey};
        let shown = blocker(screen)
            .expect("the selector holds the terminal")
            .fill(Dialog {
                id: "0".repeat(32),
                header: None,
                question: None,
                options: Vec::new(),
                answer: None,
            });
        shown.validate().unwrap();
        let labels: Vec<_> = shown.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["Dismiss (Esc)", "Leave it"]);
        assert!(
            shown
                .question
                .as_deref()
                .unwrap()
                .contains(&format!("\n{title}\n")),
            "{:?}",
            shown.question
        );
        assert_eq!(
            shown.keys(&DialogChoice::Option(0)).unwrap(),
            [DialogKey::Escape]
        );
        assert!(shown.leaves(&DialogChoice::Option(1)));
    }

    #[test]
    fn the_session_tree_is_dismissed_from_a_chat_with_esc() {
        let tree = format!(
            " OWNED_REPLY_1\n{STATUS}╭─ Session Tree ─────────────────────────╮\n│ ❯ user: SENT PAST THE TREE              │\n│   assistant: OWNED_REPLY_1              │\n│ Enter switch · Esc close                │\n╰─────────────────────────────────────────╯\n"
        );
        answered_from_a_chat(&tree, "Session Tree");
    }
}
