//! What holds Claude's terminal instead of its prompt, read off its screen:
//! the Mod can tell only that a dialog holds the keys.
use vendetta_harness::native::{Blocker, DialogOption};

/// Views that only show, by the first line Claude draws them with, and the
/// name a chat reads: Esc closes each, changing nothing.
const PANELS: &[(&str, &str)] = &[
    ("MCP servers", "/mcp"),
    ("Manage MCP servers", "/mcp"),
    ("Settings  Status", "Settings"),
    ("Memory", "/memory"),
    ("Hooks", "/hooks"),
    ("Skills", "/skills"),
    ("Permissions  ", "/permissions"),
    ("Background", "/tasks"),
    ("Help  General", "/help"),
];

/// The most a screen's text says in a chat, in characters.
const MAX_TEXT: usize = 1800;

/// What Esc does in a dialog's or panel's own last line; in Claude's status
/// line, below its prompt, it interrupts.
const FOOTERS: &[&str] = &[
    "esc to cancel",
    "esc to close",
    "esc to go back",
    "esc to skip",
    "esc to exit",
    "esc to dismiss",
];

/// What holds Claude's terminal on `screen` (plain text, as its host
/// captures it); `None` when its prompt shows. Claude draws a panel or dialog
/// under a `▔` rule, in place of its prompt between two `─` rules. A reply can
/// quote either: neither counts with the prompt drawn below it, and only one
/// that ends the screen with its own footer is a panel or a choice. A small
/// terminal cuts a panel's footer off: its title right under a rule across the
/// whole terminal is enough, as Claude indents what it quotes.
pub(crate) fn blocker(screen: &str) -> Option<Blocker> {
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let rule = |line: &str, c: char| {
        let line = line.trim();
        line.chars().count() >= 8 && line.chars().all(|x| x == c)
    };
    // The prompt's upper rule can end in the session's name: `──── name ─`, and
    // either says how much of a long text it cuts off: `─── ↓ 46 more ───`.
    let upper = |line: &str| {
        let line = line.trim();
        line.starts_with("──") && line.ends_with('─') && line.chars().count() >= 8
    };
    let top = lines.iter().rposition(|line| rule(line, '\u{2594}'));
    let prompt = (1..lines.len()).rev().find(|&index| {
        lines[index].trim_start().starts_with('\u{276f}') && upper(lines[index - 1])
    });
    if prompt.is_some_and(|index| {
        top.is_none_or(|top| top < index) && lines[index + 1..].iter().any(|line| upper(line))
    }) {
        return None;
    }
    let region: Vec<&str> = match top {
        Some(top) => lines[top + 1..].to_vec(),
        None => {
            // A dialog Claude draws in the prompt's place, under its rule.
            let start = match prompt {
                None => lines
                    .iter()
                    .rposition(|line| upper(line))
                    .map_or(0, |i| i + 1),
                Some(_) => 0,
            };
            let shown: Vec<&str> = lines[start..]
                .iter()
                .copied()
                .filter(|l| !l.trim().is_empty())
                .collect();
            shown[shown.len().saturating_sub(30)..].to_vec()
        }
    };
    let width = lines.iter().map(|line| line.chars().count()).max();
    let whole = top.filter(|&top| {
        lines[top].starts_with('\u{2594}') && Some(lines[top].chars().count()) == width
    });
    let mut region: Vec<&str> = trim_blank(&region);
    // A tall dialog can end above the rule with the session's name.
    if whole.is_some() && region.last().is_some_and(|line| upper(line)) {
        region.pop();
        region = trim_blank(&region);
    }
    if region.is_empty() {
        return None;
    }
    let titled = whole.is_some_and(|top| lines[top + 1] == region[0]);
    let footed = footed(&region);
    let title = region[0].trim();
    if (footed || titled)
        && let Some((_, name)) = PANELS.iter().find(|(start, _)| title.starts_with(start))
    {
        return Some(Blocker::Panel {
            name: (*name).into(),
        });
    }
    if footed && let Some(choice) = choice(&region) {
        return Some(choice);
    }
    Some(Blocker::Unknown {
        text: text(&region),
    })
}

/// Whether the region's last line is a dialog's footer, or, in a narrow
/// terminal, the end of one wrapped over its last two.
fn footed(region: &[&str]) -> bool {
    let words = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ");
    let last = words(region[region.len() - 1]).to_lowercase();
    let before = region
        .iter()
        .rev()
        .nth(1)
        .map_or(String::new(), |line| words(line));
    let both = format!("{} {last}", before.to_lowercase());
    let ends = both.len() - last.len();
    FOOTERS.iter().any(|footer| {
        both.rfind(footer)
            .is_some_and(|at| at + footer.len() > ends)
    })
}

fn trim_blank<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let start = lines.iter().position(|l| !l.trim().is_empty());
    let end = lines.iter().rposition(|l| !l.trim().is_empty());
    match (start, end) {
        (Some(start), Some(end)) => lines[start..=end].to_vec(),
        _ => Vec::new(),
    }
}

/// The region's text as a chat shows it: each line's words, the last of
/// them where it is too long.
fn text(region: &[&str]) -> String {
    let lines: Vec<String> = region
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

/// A numbered option: `❯ 1. Label   description`, its cursor optional.
fn option(line: &str) -> Option<(usize, DialogOption)> {
    let line = line.trim_start();
    let line = line.strip_prefix('\u{276f}').unwrap_or(line).trim_start();
    let (number, rest) = line.split_once(". ")?;
    let number: usize = number.parse().ok()?;
    let rest = rest.trim();
    let (label, description) = match rest.split_once("  ") {
        Some((label, description)) => (label.trim(), Some(description.trim())),
        None => (rest, None),
    };
    let label = label.trim_end_matches('\u{2714}').trim();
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

/// A dialog of options numbered from 1, the lines before the first its
/// question: a plan there may number its own.
fn choice(region: &[&str]) -> Option<Blocker> {
    let first = region
        .iter()
        .rposition(|line| option(line).is_some_and(|(n, _)| n == 1))?;
    let mut options = Vec::new();
    for line in &region[first..] {
        match option(line) {
            Some((number, option)) if number == options.len() + 1 => options.push(option),
            _ => {}
        }
    }
    if options.len() < 2 {
        return None;
    }
    let question = text(&region[..first]);
    Some(Blocker::Choice {
        question: (!question.is_empty()).then_some(question),
        options,
        cursor: None,
        words: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: &str = "▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔";
    const PROMPT: &str = "────────────────────────────\n❯ \n────────────────────────────\n  ⏸ manual mode on · ? for shortcuts";

    fn under(panel: &str) -> String {
        format!(
            " ▐▛███▛█   Claude Code v2.1.336\n❯ /rename ok\n  ⎿  Session renamed to: ok\n{RULE}\n{panel}\n"
        )
    }

    /// A text longer than the prompt shows is cut off at either end.
    #[test]
    fn a_prompt_that_scrolls_holds_nothing() {
        let below =
            "──── name ─\n❯ first\n  second\n─── ↓ 46 more ───────────────\n  ⏸ manual mode on";
        assert_eq!(blocker(below), None);
    }

    #[test]
    fn the_prompt_holds_nothing() {
        assert_eq!(blocker(&format!("● ok\n\n{PROMPT}\n")), None);
    }

    #[test]
    fn read_only_views_are_panels() {
        for (panel, name) in [
            (
                "  MCP servers\n  1 server\n  ❯ ✘ fixture-broken\n\n  Enter to view · Esc to close",
                "/mcp",
            ),
            (
                "  Settings  Status   Config   Usage   Stats\n\n  Session\n  ←/→ to switch · Esc to close",
                "Settings",
            ),
            (
                "  Memory\n\n  ❯ Auto-memory  on\n  ↑/↓ to navigate · Enter to select · Esc to close",
                "/memory",
            ),
            ("  Hooks\n  1 hook on 1 event\n  Esc to close", "/hooks"),
            (
                "  Help  General   Commands   Custom commands\n  ←/→ to switch · Esc to close",
                "/help",
            ),
            (
                "  Background\n  No tasks currently running\n  Esc to close",
                "/tasks",
            ),
        ] {
            assert_eq!(
                blocker(&under(panel)),
                Some(Blocker::Panel { name: name.into() }),
                "{panel}"
            );
        }
    }

    /// In a small terminal, whose screen ends before the panel's footer.
    #[test]
    fn a_panel_cut_off_before_its_footer_is_still_one() {
        let rule = "▔".repeat(46);
        for (panel, name) in [
            (
                "  Settings  Status   Config   Usage   Stats\n\n  Version:                    2.1.354\n  Model:\n  claude-sonnet-5-6\n  MCP servers:                1 failed ·     ↓",
                "Settings",
            ),
            (
                "  Help  General   Commands   Custom commands\n\n  Claude understands your codebase, makes\n  edits with your permission, and executes   ↓",
                "/help",
            ),
        ] {
            let open = format!("● ok\n\n✻ Churned for 0s · done 8:47\n{rule}\n{panel}\n");
            assert_eq!(
                blocker(&open),
                Some(Blocker::Panel { name: name.into() }),
                "{panel}"
            );
            // Quoted, it is indented, and never closed.
            let quoted = open.replace(&rule, &format!("  {}", "▔".repeat(44)));
            assert!(
                matches!(blocker(&quoted), Some(Blocker::Unknown { .. })),
                "{quoted}"
            );
            assert_eq!(
                blocker(&format!("{open}\n{}\n❯ \n{0}\n", "─".repeat(46))),
                None
            );
        }
    }

    #[test]
    fn numbered_options_are_a_choice() {
        let model = "  Select model\n  Your pick is the default for new sessions.\n\n  ❯ 1. Default (recommended) ✔  Use the default model\n    2. Opus                     Opus 5.5 · Best for everyday\n    3. Haiku                    Haiku 5.5 · Fastest\n\n  Enter to save · Esc to cancel";
        let Some(Blocker::Choice {
            question, options, ..
        }) = blocker(&under(model))
        else {
            panic!("not a choice");
        };
        assert_eq!(
            question.as_deref(),
            Some("Select model\nYour pick is the default for new sessions.")
        );
        let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["Default (recommended)", "Opus", "Haiku"]);
        assert_eq!(
            options[1].description.as_deref(),
            Some("Opus 5.5 · Best for everyday")
        );

        let confirm = " ☐ Mods\n│ Turn on the mods Claude writes in this session?\n❯ 1. How does this work?\n  2. Turn them on\n  3. Not now\n     New and changed mods load.\n───\n  4. Chat about this\nEnter to select · ↑/↓ to navigate · Esc to cancel";
        let Some(Blocker::Choice { options, .. }) = blocker(&under(confirm)) else {
            panic!("not a choice");
        };
        assert_eq!(options.len(), 4);
        assert_eq!(options[3].label, "Chat about this");
    }

    /// A plan's own numbered steps are its question's, not its options.
    #[test]
    fn a_plan_that_numbers_its_steps_is_asked_with_the_dialogs_options() {
        let plan = "   Ready to code?\n   Here is Claude's plan:\n  ╌╌╌╌╌╌╌╌╌╌\n   Plan\n   1. One\n   2. Two\n  ╌╌╌╌╌╌╌╌╌╌\n  ──────────\n   Would you like to proceed?\n\n   ❯ 1. Yes, and switch to BYPASS PERMISSIONS (no further prompts) for this session\n     2. Yes, manually approve edits\n     3. Tell Claude what to change\n        shift+tab to approve with this feedback\n\n   ctrl+g to edit in Vim · ~/.claude/plans/a.md · esc to cancel";
        let Some(Blocker::Choice {
            question, options, ..
        }) = blocker(&under(plan))
        else {
            panic!("not a choice");
        };
        assert!(question.unwrap().ends_with("\nWould you like to proceed?"));
        let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Yes, and switch to BYPASS PERMISSIONS (no further prompts) for this session",
                "Yes, manually approve edits",
                "Tell Claude what to change"
            ]
        );
    }

    /// The session's name can be drawn under a dialog, which a quoted one is not.
    #[test]
    fn a_dialog_over_the_sessions_name_is_still_a_choice() {
        let ask = "   Would you like to proceed?\n\n   ❯ 1. Yes, manually approve edits\n     2. Tell Claude what to change\n\n   ctrl+g to edit in Vim · esc to cancel";
        let name = format!("{} Synthetic plan fixture ─", "─".repeat(55));
        let open = format!("● ok\n{}\n{ask}\n{name}\n\n", "▔".repeat(80));
        assert!(matches!(blocker(&open), Some(Blocker::Choice { .. })));
        let quoted = open.replace(&"▔".repeat(80), &format!("  {}", "▔".repeat(76)));
        assert!(matches!(blocker(&quoted), Some(Blocker::Unknown { .. })));
    }

    /// A model switch the Mod sees no hook of: only the worker reads which.
    #[test]
    fn a_switch_asks_by_its_question_and_its_progress_is_no_choice() {
        let ask = "  Switch model?\n  A PreModelSwitch hook asked you to confirm\n\n  FIXTURE\n\n  ❯ 1. Yes, switch to Haiku 5.5\n    2. No, go back\n\n  enter to confirm · esc to cancel";
        let Some(Blocker::Choice { question, .. }) = blocker(&under(ask)) else {
            panic!("not a choice");
        };
        assert!(question.unwrap().starts_with("Switch model?\n"));
        // Even over a transcript that lists choices.
        let progress = "  Running PreModelSwitch hooks… (esc to cancel)";
        let screen = format!("● 1. One\n  2. Two\n{RULE}\n{progress}\n");
        assert!(matches!(blocker(&screen), Some(Blocker::Unknown { .. })));
    }

    /// A reply quoting a capture of a dialog, as a session at work on
    /// Vendetta shows one, over whatever Claude draws below it.
    #[test]
    fn a_dialog_quoted_in_the_conversation_never_asks() {
        let quoted = format!(
            "● Here is the capture:\n\n  {RULE}\n    Switch model?\n    Your next response will be slower\n\n    ❯ 1. Yes, switch to Haiku 5.5\n      2. No, go back\n\n    enter to confirm · esc to cancel"
        );
        let named = "──────────────────────── ok-humming-willow ─\n❯ \n────────────────────────────────────────────\n  ⏸ manual mode on · esc to interrupt";
        for prompt in [
            PROMPT.to_owned(),
            named.to_owned(),
            named.replace("❯ ", "❯ typed\n  on two lines"),
        ] {
            for after in ["", "\n\n  That is all.\n\n❯ SECOND\n\n✻ Baking… (3s)"] {
                assert_eq!(blocker(&format!("{quoted}{after}\n\n{prompt}\n")), None);
            }
        }
        // Its prompt in a form not known here, or none on the screen: the
        // last line is no dialog's.
        for below in [
            "────────────────────────────\n! ls\n────────────────────────────\n  ! for bash mode",
            "✻ Baking… (3s · esc to interrupt)",
            "  That is all.",
        ] {
            assert!(
                !matches!(
                    blocker(&format!("{quoted}\n\n{below}\n")),
                    Some(Blocker::Choice { .. } | Blocker::Panel { .. })
                ),
                "{below}"
            );
        }
        // The real one under such a quote is still read, its own words alone.
        let ask = "  Switch model?\n  Real\n\n  ❯ 1. Yes, switch to Opus 5.6\n    2. No, go back\n\n  enter to confirm · esc\n  to cancel";
        let real = format!("{quoted}\n\n{named}\n{RULE}\n{ask}\n");
        let Some(Blocker::Choice {
            question, options, ..
        }) = blocker(&real)
        else {
            panic!("not a choice");
        };
        assert_eq!(question.as_deref(), Some("Switch model?\nReal"));
        assert_eq!(options[0].label, "Yes, switch to Opus 5.6");
    }

    #[test]
    fn claudes_refusal_dialog_is_its_own_text_and_choices() {
        for rule in [
            "────────────────────────────",
            "────────────────── ok-wild-naur ─",
        ] {
            let screen = "❯ PROMPT\n● earlier words\nRULE\n  Session paused\n\n  Fable 5.2's safeguards flagged this message.\n\n  ❯ 1. Switch to Opus 4.8\n    2. Edit prompt and retry with Fable 5.2\n\n  enter to confirm · esc to cancel\n".replace("RULE", rule);
            let Some(Blocker::Choice {
                question, options, ..
            }) = blocker(&screen)
            else {
                panic!("not a choice");
            };
            assert_eq!(
                question.as_deref(),
                Some("Session paused\nFable 5.2's safeguards flagged this message.")
            );
            let labels: Vec<_> = options.iter().map(|o| o.label.as_str()).collect();
            assert_eq!(
                labels,
                ["Switch to Opus 4.8", "Edit prompt and retry with Fable 5.2"]
            );
        }
    }

    #[test]
    fn anything_else_is_its_text() {
        let resume = "  Resume session\n\n  ⌕ type to search\n    project\n  No sessions in this project yet\n  Ctrl+A to show all projects · Esc to close";
        assert_eq!(
            blocker(&under(resume)),
            Some(Blocker::Unknown {
                text: "Resume session\n⌕ type to search\nproject\nNo sessions in this project yet\nCtrl+A to show all projects · Esc to close".into()
            })
        );
        // An editor Claude opened: no rule, no prompt.
        let Some(Blocker::Unknown { text }) =
            blocker("{\n  \"bindings\": []\n}\n~/keybindings.json   1,1\n")
        else {
            panic!("not unknown");
        };
        assert!(text.ends_with("keybindings.json 1,1"));
        let long = format!("{RULE}\n{}", "word ".repeat(2000));
        let Some(Blocker::Unknown { text }) = blocker(&long) else {
            panic!("not unknown");
        };
        assert_eq!(text.chars().count(), MAX_TEXT);
    }
}
