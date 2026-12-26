//! What holds agy's terminal instead of its prompt, read off its screen: its
//! pickers (a question from `ask_question`, a permission prompt, the trust
//! dialog) draw a "↑/↓ Navigate" footer under their options. Numbered options
//! are a choice, each picked by its digit; any other picker is its text. A
//! screen without that footer, or with the slash-command list under the
//! prompt, holds nothing. A screen without its prompt box (blank, or its
//! "Signing in" splash) is agy still starting: what is typed before it draws
//! its prompt is lost.
use vendetta_harness::native::{Blocker, DialogOption};

/// The lines a picker spans at most.
const VIEW_LINES: usize = 30;
/// The most a screen's text says in a chat, in characters.
const MAX_TEXT: usize = 1800;
/// The footer every picker draws.
const FOOTER: &str = "\u{2191}/\u{2193} Navigate";
/// The slash-command list's footer: the prompt still takes text.
const COMPLETION: &str = "tab Complete";
/// agy's feedback survey (launches turn it off: `showFeedbackSurvey`).
const SURVEY: &str = "How's the CLI experience so far?";
pub(crate) const SURVEY_SHOWN: &str =
    "agy's feedback survey holds its prompt: 1-3 answer it, 0 skips it";
/// What a screen without agy's prompt box reads as: it has not drawn its
/// prompt yet.
pub(crate) const STARTING: &str = "Starting";

pub(crate) fn blocker(screen: &str) -> Option<Blocker> {
    if screen.trim().is_empty() {
        return Some(Blocker::Unknown {
            text: STARTING.to_owned(),
        });
    }
    let lines: Vec<&str> = screen
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    // Its status line under the footer wraps in a narrow pane.
    let bottom = lines.len().saturating_sub(6);
    let Some(footer) = lines[bottom..]
        .iter()
        .rposition(|line| line.trim_start().starts_with(FOOTER))
        .map(|footer| bottom + footer)
    else {
        if let Some(name) = crate::screen::view(&lines) {
            return Some(Blocker::Panel { name });
        }
        // Its feedback survey in place of the prompt box, in a turn or after
        // one: digits answer it, so nothing is typed while it shows; never
        // Esc, which would end the turn under it.
        if lines[bottom..].iter().any(|line| line.contains(SURVEY)) {
            return Some(Blocker::Unknown {
                text: SURVEY_SHOWN.to_owned(),
            });
        }
        return crate::screen::parse(&lines)
            .is_none()
            .then(|| Blocker::Unknown {
                text: STARTING.to_owned(),
            });
    };
    if lines[footer].contains(COMPLETION) {
        return None;
    }
    let view = &lines[footer.saturating_sub(VIEW_LINES)..footer];
    // The picker starts under the rule drawn above it.
    let top = view
        .iter()
        .rposition(|line| is_rule(line))
        .map_or(0, |rule| rule + 1);
    let view = &view[top..];
    let first = view
        .iter()
        .position(|line| option(line).is_some_and(|(number, _)| number == 1));
    let Some(first) = first else {
        return Some(Blocker::Unknown { text: text(view) });
    };
    let mut options = Vec::new();
    for line in &view[first..] {
        if let Some((number, option)) = option(line)
            && number == options.len() + 1
        {
            options.push(option);
        }
    }
    let question = text(&view[..first]);
    Some(Blocker::Choice {
        question: (!question.is_empty()).then_some(question),
        options,
        cursor: None,
        words: None,
    })
}

use crate::screen::is_rule;

/// The key that skips agy's feedback survey (`0`) while it holds the prompt
/// of an agent at rest: its footer names no turn running. Mid-turn it stays,
/// a send held with its reason (`SURVEY_SHOWN`).
pub(crate) fn clear_key(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let bottom = lines.len().saturating_sub(6);
    let footer: String = lines.last()?.split_whitespace().collect();
    let running = footer.starts_with("esctocancel") || footer.contains("editqueuedmessage");
    (!running && lines[bottom..].iter().any(|line| line.contains(SURVEY))).then(|| "0".into())
}

/// A numbered option: `> 1. Label`, its cursor optional.
fn option(line: &str) -> Option<(usize, DialogOption)> {
    let line = line.trim_start();
    let line = line.strip_prefix('>').unwrap_or(line).trim_start();
    let (number, rest) = line.split_once(". ")?;
    let number: usize = number.parse().ok()?;
    let label = rest.trim();
    if label.is_empty() {
        return None;
    }
    Some((
        number,
        DialogOption {
            label: label.chars().take(200).collect(),
            description: None,
        },
    ))
}

/// Lines as a chat shows them: each line's words, the last ones where too long.
fn text(lines: &[&str]) -> String {
    let lines: Vec<String> = lines
        .iter()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect();
    let mut kept = Vec::new();
    let mut size = 0;
    for line in lines.iter().rev() {
        size += line.chars().count() + 1;
        if size > MAX_TEXT {
            break;
        }
        kept.push(line.as_str());
    }
    kept.reverse();
    kept.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: &str = "────────────────────────────────────────";
    const STATUS: &str = "esc to cancel                         Gemini 4 Hydrogen · high";

    fn labels(blocker: Option<Blocker>) -> (Option<String>, Vec<String>) {
        match blocker {
            Some(Blocker::Choice {
                question, options, ..
            }) => (question, options.into_iter().map(|o| o.label).collect()),
            other => panic!("not a choice: {other:?}"),
        }
    }

    #[test]
    fn a_question_is_its_numbered_options() {
        let screen = format!(
            "> Use your ask_question tool\n? Do you prefer red or blue?\nQuestion\n{RULE}\nQuestion 1/1: Do you prefer red or blue?\n> 1. Red\n  2. Blue\n  3. Write-in...\n  ↑/↓ Navigate · enter Select · esc Skip\n{STATUS}\n"
        );
        let (question, options) = labels(blocker(&screen));
        assert_eq!(
            question.as_deref(),
            Some("Question 1/1: Do you prefer red or blue?")
        );
        assert_eq!(options, ["Red", "Blue", "Write-in..."]);
    }

    #[test]
    fn a_permission_prompt_names_its_command() {
        let screen = format!(
            "● Ran (touch x) (ctrl+o to expand)\nCommand\n{RULE}\nRequesting permission for:\n   touch /tmp/made.txt\nRun this command?\n> 1. Yes, run command\n  2. Yes, and always allow in this conversation for commands that start with 'touch'\n  3. Yes, and always allow for commands that start with 'touch' (Persist to settings.json)\n  4. No, cancel\n  ↑/↓ Navigate · tab Amend · ctrl+g edit/expand command\n{STATUS}\n"
        );
        let (question, options) = labels(blocker(&screen));
        assert_eq!(
            question.as_deref(),
            Some("Requesting permission for:\ntouch /tmp/made.txt\nRun this command?")
        );
        assert_eq!(options.len(), 4);
        assert_eq!(options[3], "No, cancel");
    }

    #[test]
    fn an_unnumbered_picker_is_its_text() {
        let screen = "Accessing workspace:\n/tmp/p\nDo you trust the contents of this project?\n> Yes, I trust this folder\n  No, exit\n  ↑/↓ Navigate · enter Confirm\n                    auto · Gemini 4 Hydrogen · high\n";
        let Some(Blocker::Unknown { text }) = blocker(screen) else {
            panic!("not text");
        };
        assert!(
            text.contains("Do you trust the contents of this project?"),
            "{text}"
        );
    }

    #[test]
    fn the_prompt_and_its_command_list_hold_nothing() {
        let idle = format!(
            "> say hi\n  hi\n{RULE}\n>\n{RULE}\n? for shortcuts      auto · Gemini 4 Hydrogen · high\n"
        );
        assert_eq!(blocker(&idle), None);
        let commands = format!(
            "{RULE}\n> /\n{RULE}\n> /add-dir   Add a directory\n  /agents   List agents\n   ↓ 91 more\n  ↑/↓ Navigate · enter Select · tab Complete\n{STATUS}\n"
        );
        assert_eq!(blocker(&commands), None);
        let working =
            format!("1. Build it\n2. Ship it\n  \u{280b} Working\n{RULE}\n>\n{RULE}\n{STATUS}\n");
        assert_eq!(blocker(&working), None);
    }

    #[test]
    fn a_screen_without_its_prompt_box_is_starting() {
        // agy 1.5.30 draws its sign-in splash for a second before its prompt:
        // what is typed into it is lost.
        let splash = "     \u{2584}\u{2580}\u{2580}\u{2584}\n    \u{2580}\u{2580}\u{2580}\u{2580}\u{2580}\u{2580}\n Welcome to the Antigravity CLI. You are currently not signed in.\n \u{28f7}  Signing in...\n";
        for screen in ["", "\n\n   \n", splash, "Steps:\n1. Build it\n2. Ship it\n"] {
            let Some(Blocker::Unknown { text }) = blocker(screen) else {
                panic!("not starting: {screen:?}");
            };
            assert_eq!(text, STARTING);
        }
    }

    /// agy 1.5.28's start screen: the Auto-mode banner above an empty prompt,
    /// whose placeholder names the mode. Input goes to the prompt.
    /// agy 1.5.30 at 45 columns: its feedback survey drawn in place of its
    /// prompt box, mid-turn and after it, holds the screen as itself, never
    /// a choice to put to the owner, a panel Esc would close, or "Starting".
    #[test]
    fn the_feedback_survey_holds_the_prompt() {
        for screen in [
            include_str!("screens/n45-survey-working.txt"),
            include_str!("screens/n45-survey-idle.txt"),
        ] {
            assert_eq!(
                blocker(screen),
                Some(Blocker::Unknown {
                    text: SURVEY_SHOWN.into()
                })
            );
            assert_eq!(crate::screen::screen_status(screen), None);
        }
    }

    /// At rest, a send first skips the survey with `0`; mid-turn it is left
    /// alone; with no survey there is nothing to clear.
    #[test]
    fn only_a_survey_at_rest_is_skipped() {
        let idle = include_str!("screens/n45-survey-idle.txt");
        assert_eq!(clear_key(idle).as_deref(), Some("0"));
        assert_eq!(
            clear_key(include_str!("screens/n45-survey-working.txt")),
            None
        );
        let queued = idle.replace("? for shortcuts", "  Press up to edit queued message");
        assert_eq!(clear_key(&queued), None);
        assert_eq!(clear_key(include_str!("screens/n-tasks.txt")), None);
        assert_eq!(clear_key(include_str!("screens/n33-joined.txt")), None);
        assert_eq!(clear_key(""), None);
    }

    #[test]
    fn the_auto_mode_banner_holds_nothing() {
        let screen = format!(
            "      \u{2584}\u{2580}\u{2580}\u{2584}        Antigravity CLI 1.5.28\n     \u{2580}\u{2580}\u{2580}\u{2580}\u{2580}\u{2580}       Gemini 4 Hydrogen (Low)\n \u{2503} Auto is now the default agent mode\n \u{2503} Press Shift+Tab to switch agent modes, or change Agent Mode in /config.\n \u{2503} esc to dismiss\n{RULE}\n> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)\n{RULE}\n? for shortcuts      auto \u{b7} Gemini 4 Hydrogen \u{b7} low\n"
        );
        assert_eq!(blocker(&screen), None);
    }
}
