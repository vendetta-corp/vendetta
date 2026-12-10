//! What holds Codex's terminal instead of its composer, read off its screen:
//! typed text and Enter there would go to the picker or list instead. Only a
//! view Codex is known to draw counts; a screen merely without the composer
//! holds nothing.
use vendetta_harness::native::{Blocker, DialogOption};

/// The lines a bottom-pane view or dialog spans at most.
const VIEW_LINES: usize = 30;
/// The most a screen's text says in a chat, in characters.
const MAX_TEXT: usize = 1800;
/// The footer every one of Codex's numbered pickers and dialogs draws.
const PICKER_HINT: &str = "Press enter to";
/// The title of Codex's session list (`/resume`), which takes typed text.
const RESUME_TITLE: &str = "Resume a previous session";

/// What holds Codex's terminal on `screen` (plain text, as its host captures
/// it): a numbered picker under its "Press enter to" footer, or its session
/// list; `None` for anything else, and whenever its composer shows (a `›`
/// line near the bottom that is no numbered option).
pub(crate) fn blocker(screen: &str) -> Option<Blocker> {
    let lines: Vec<&str> = screen
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect();
    let bottom = &lines[lines.len().saturating_sub(4)..];
    if bottom
        .iter()
        .any(|line| line.starts_with('\u{203a}') && option(line).is_none())
    {
        return None;
    }
    let view = &lines[lines.len().saturating_sub(VIEW_LINES)..];
    if let Some(choice) = choice(view) {
        return Some(choice);
    }
    let list = view
        .iter()
        .rposition(|line| line.trim_start().starts_with(RESUME_TITLE))?;
    Some(Blocker::Unknown {
        text: text(&view[list..]),
    })
}

/// A numbered option: `› 1. Label  description`, its cursor optional.
fn option(line: &str) -> Option<(usize, DialogOption)> {
    let line = line.trim_start();
    let line = line.strip_prefix('\u{203a}').unwrap_or(line).trim_start();
    let (number, rest) = line.split_once(". ")?;
    let number: usize = number.parse().ok()?;
    let rest = rest.trim();
    let (label, description) = match rest.split_once("  ") {
        Some((label, description)) => (label.trim(), Some(description.trim())),
        None => (rest, None),
    };
    if label.is_empty() {
        return None;
    }
    let clip = |text: &str, limit: usize| text.chars().take(limit).collect::<String>();
    Some((
        number,
        DialogOption {
            label: clip(label, 200),
            description: description
                .filter(|d| !d.is_empty())
                .map(|d| clip(&d.split_whitespace().collect::<Vec<_>>().join(" "), 500)),
        },
    ))
}

/// Options numbered from 1 above the picker's footer, the lines just above
/// the first its question: up to four, never the transcript's boxes or notices.
fn choice(view: &[&str]) -> Option<Blocker> {
    let first = view
        .iter()
        .rposition(|line| option(line).is_some_and(|(n, _)| n == 1))?;
    if !view[first..]
        .iter()
        .any(|line| line.trim_start().starts_with(PICKER_HINT))
    {
        return None;
    }
    let mut options = Vec::new();
    for line in &view[first..] {
        if let Some((number, option)) = option(line)
            && number == options.len() + 1
        {
            options.push(option);
        }
    }
    let mut start = first;
    while start > 0 && first - start < 4 {
        let line = view[start - 1].trim_start();
        if line.starts_with([
            '\u{26a0}', '\u{2022}', '\u{2570}', '\u{256d}', '\u{2502}', '\u{2500}',
        ]) {
            break;
        }
        start -= 1;
    }
    let question = text(&view[start..first]);
    Some(Blocker::Choice {
        question: (!question.is_empty()).then_some(question),
        options,
    })
}

/// Lines as a chat shows them: each line's words, the last of them where too long.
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
    if kept.is_empty()
        && let Some(last) = lines.last()
    {
        let chars: Vec<char> = last.chars().collect();
        return chars[chars.len().saturating_sub(MAX_TEXT)..]
            .iter()
            .collect();
    }
    kept.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "╭──────╮\n│ >_ OpenAI Codex (v0.153.4) │\n╰──────╯\n⚠ MCP startup incomplete (failed: figma)\n";

    #[test]
    fn the_composer_holds_nothing() {
        let idle = format!("{HEAD}\n› Ask Codex to do anything\n\n  gpt-6 xhigh · ~/project\n");
        assert_eq!(blocker(&idle), None);
        // A slash command's popup sits under the composer, which still shows.
        let popup =
            format!("{HEAD}› /model\n  /model  choose what model and reasoning effort to use\n");
        assert_eq!(blocker(&popup), None);
    }

    #[test]
    fn a_picker_is_its_numbered_options() {
        let picker = format!(
            "{HEAD}\n  Select Model and Effort\n  Access legacy models by running codex -m <model_name>\n\n› 1. gpt-5.6-luna (default)  Legacy fast model for simpler tasks.\n\n  Press enter to confirm or esc to go back\n"
        );
        let Some(Blocker::Choice { question, options }) = blocker(&picker) else {
            panic!("not a choice");
        };
        assert_eq!(
            question.as_deref(),
            Some("Select Model and Effort\nAccess legacy models by running codex -m <model_name>")
        );
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].label, "gpt-5.6-luna (default)");
        assert_eq!(
            options[0].description.as_deref(),
            Some("Legacy fast model for simpler tasks.")
        );
        let trust = "> You are in /tmp/p\n  Do you trust the contents of this directory?\n› 1. Yes, continue\n  2. No, quit\n  Press enter to continue\n";
        let Some(Blocker::Choice { question, options }) = blocker(trust) else {
            panic!("not a choice");
        };
        assert_eq!(
            question.as_deref(),
            Some("> You are in /tmp/p\nDo you trust the contents of this directory?")
        );
        let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["Yes, continue", "No, quit"]);
    }

    #[test]
    fn the_session_list_is_its_text() {
        let resume = " Resume a previous session\n Type to search    Filter: [Cwd] All\n  Loading sessions…\n──── 0 / 0 ─\n enter resume   esc exit\n";
        let Some(Blocker::Unknown { text }) = blocker(resume) else {
            panic!("not unknown");
        };
        assert!(text.starts_with("Resume a previous session"), "{text}");
        assert_eq!(blocker(""), None);
    }

    #[test]
    fn an_unknown_screen_holds_nothing() {
        // A fixture, a shell, or a view Vendetta does not know: never a blocker.
        assert_eq!(blocker("RAW FIXTURE READY\n$ \n"), None);
        let numbered = "Steps:\n1. Build it\n2. Ship it\n";
        assert_eq!(blocker(numbered), None);
        assert_eq!(
            blocker(&format!("{HEAD}\n  Working (3s • esc to interrupt)\n")),
            None
        );
    }

    /// The screens a chat meets as Codex draws them under its header: each
    /// read as the owner answers it from a chat, and each answer's keys.
    #[test]
    fn the_owner_answers_a_picker_by_digit_and_a_list_with_esc() {
        use vendetta_harness::native::{Dialog, DialogAnswer, DialogChoice, DialogKey};
        let head = "╭──────────────────────────────╮\n│ >_ OpenAI Codex (v0.153.4)   │\n╰──────────────────────────────╯\n\n";
        let open = |blocker: Blocker| {
            blocker.fill(Dialog {
                id: "0".repeat(32),
                header: None,
                question: None,
                options: Vec::new(),
                answer: None,
            })
        };
        let labels = |dialog: &Dialog| {
            dialog
                .options
                .iter()
                .map(|option| option.label.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            blocker(&format!(
                "{head}› Ask Codex to do anything\n\n  gpt-6 xhigh · ~/project"
            )),
            None,
            "the composer takes typed messages"
        );

        let picker = blocker(&format!(
            "{head}  Select Model and Effort\n\n› 1. alpha-model (default)  The first model.\n  2. beta-model  The second model.\n\n  Press enter to confirm or esc to go back"
        ))
        .expect("the picker holds the terminal");
        let shown = open(picker);
        shown.validate().unwrap();
        assert_eq!(
            labels(&shown),
            [
                "alpha-model (default)",
                "beta-model",
                "Cancel (Esc)",
                "Leave it"
            ]
        );
        assert_eq!(
            shown.answer,
            Some(DialogAnswer::Screen {
                picks: 2,
                panel: false
            })
        );
        assert!(
            shown
                .question
                .as_deref()
                .unwrap()
                .starts_with("Select Model and Effort")
        );
        let leave = DialogChoice::Option(3);
        assert!(shown.leaves(&leave) && shown.keys(&leave).unwrap().is_empty());
        assert_eq!(
            shown.keys(&DialogChoice::Option(1)).unwrap(),
            [DialogKey::Char('2')]
        );
        assert_eq!(
            shown.keys(&DialogChoice::Option(2)).unwrap(),
            [DialogKey::Escape]
        );

        let list = blocker(&format!(
            "{head} Resume a previous session\n Type to search    Filter: [Cwd] All\n  Loading sessions…\n\n enter resume   esc exit"
        ))
        .expect("the session list holds the terminal");
        let shown = open(list);
        shown.validate().unwrap();
        assert_eq!(labels(&shown), ["Dismiss (Esc)", "Leave it"]);
        assert!(
            shown
                .question
                .as_deref()
                .unwrap()
                .contains("Resume a previous session")
        );
        assert_eq!(
            shown.keys(&DialogChoice::Option(0)).unwrap(),
            [DialogKey::Escape]
        );
        assert!(shown.leaves(&DialogChoice::Option(1)));
    }
}
