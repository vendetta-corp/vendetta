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

/// What holds Claude's terminal on `screen` (plain text, as its host
/// captures it); `None` when its prompt shows. Claude draws a panel or dialog
/// under a `▔` rule, in place of its prompt between two `─` rules.
pub(crate) fn blocker(screen: &str) -> Option<Blocker> {
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let rule = |line: &str, c: char| {
        let line = line.trim();
        line.chars().count() >= 8 && line.chars().all(|x| x == c)
    };
    let top = lines.iter().rposition(|line| rule(line, '\u{2594}'));
    let region: Vec<&str> = match top {
        Some(top) => lines[top + 1..].to_vec(),
        None => {
            // The prompt between its rules, with no panel drawn under a rule.
            let prompt = (1..lines.len()).rev().find(|&index| {
                lines[index].trim_start().starts_with('\u{276f}') && rule(lines[index - 1], '─')
            });
            if prompt.is_some_and(|index| lines[index + 1..].iter().any(|line| rule(line, '─'))) {
                return None;
            }
            let shown: Vec<&str> = lines
                .iter()
                .copied()
                .filter(|l| !l.trim().is_empty())
                .collect();
            shown[shown.len().saturating_sub(30)..].to_vec()
        }
    };
    let region: Vec<&str> = trim_blank(&region);
    if region.is_empty() {
        return None;
    }
    let title = region[0].trim();
    if let Some((_, name)) = PANELS.iter().find(|(start, _)| title.starts_with(start)) {
        return Some(Blocker::Panel {
            name: (*name).into(),
        });
    }
    choice(&region).or_else(|| {
        Some(Blocker::Unknown {
            text: text(&region),
        })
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
/// question.
fn choice(region: &[&str]) -> Option<Blocker> {
    let first = region
        .iter()
        .position(|line| option(line).is_some_and(|(n, _)| n == 1))?;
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

    #[test]
    fn numbered_options_are_a_choice() {
        let model = "  Select model\n  Your pick is the default for new sessions.\n\n  ❯ 1. Default (recommended) ✔  Use the default model\n    2. Opus                     Opus 5.5 · Best for everyday\n    3. Haiku                    Haiku 5.5 · Fastest\n\n  Enter to save · Esc to cancel";
        let Some(Blocker::Choice { question, options }) = blocker(&under(model)) else {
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
