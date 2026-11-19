//! Claude's composer as its terminal shows it: whether it holds text someone
//! typed and has not sent, read from the pane's screen with its attributes.

/// Whether Claude's composer on `screen` (text with its SGR escapes, as the
/// host captures it) holds text; `None` when no composer shows. Claude draws
/// it as a `❯` line between two rules, a long input on the lines beneath;
/// its suggestions are dim and hold nothing.
pub(crate) fn holds_text(screen: &str) -> Option<bool> {
    let lines: Vec<Vec<(char, bool)>> = screen.lines().map(cells).collect();
    let plain = |line: &[(char, bool)]| line.iter().map(|(c, _)| *c).collect::<String>();
    let rule = |line: &[(char, bool)]| {
        let text = plain(line);
        let text = text.trim();
        text.starts_with("──") && text.ends_with('─')
    };
    let prompt = (1..lines.len()).rev().find(|&index| {
        plain(&lines[index]).trim_start().starts_with('❯') && rule(&lines[index - 1])
    })?;
    let end = (prompt + 1..lines.len()).find(|&index| rule(&lines[index]))?;
    let typed = lines[prompt..end].iter().enumerate().any(|(row, line)| {
        let mut cells = line.iter().skip_while(|(c, _)| c.is_whitespace());
        if row == 0 {
            cells.next();
        }
        cells
            .filter(|(_, dim)| !dim)
            .any(|(c, _)| !c.is_whitespace())
    });
    Some(typed)
}

/// A line's characters, each with whether it is drawn dim.
fn cells(line: &str) -> Vec<(char, bool)> {
    let mut cells = Vec::new();
    let mut dim = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            if !c.is_control() {
                cells.push((c, dim));
            }
            continue;
        }
        match chars.next() {
            Some('[') => {
                let mut parameters = String::new();
                let mut last = None;
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        last = Some(c);
                        break;
                    }
                    parameters.push(c);
                }
                if last == Some('m') {
                    dim = sgr(&parameters, dim);
                }
            }
            // An OSC (a hyperlink) ends at BEL or ST.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    cells
}

/// Whether text is dim after an SGR sequence's `parameters`.
fn sgr(parameters: &str, mut dim: bool) -> bool {
    let codes: Vec<&str> = parameters.split([';', ':']).collect();
    let mut index = 0;
    while index < codes.len() {
        match codes[index] {
            "" | "0" | "22" => dim = false,
            "2" => dim = true,
            // Extended colours carry their own arguments.
            "38" | "48" | "58" => {
                index += match codes.get(index + 1) {
                    Some(&"5") => 2,
                    Some(&"2") => 4,
                    _ => 0,
                };
            }
            _ => {}
        }
        index += 1;
    }
    dim
}

#[cfg(test)]
mod tests {
    use super::holds_text;

    const RULE: &str = "────────────────────────────────────────";

    fn screen(composer: &[&str]) -> String {
        let mut lines = vec![
            "● Done.".to_owned(),
            "\x1b[39m❯\u{a0}\x1b[0mearlier prompt in the transcript".to_owned(),
            String::new(),
            RULE.to_owned(),
        ];
        lines.extend(composer.iter().map(|line| (*line).to_owned()));
        lines.push(RULE.to_owned());
        lines.push("  -- INSERT -- ⏵⏵ bypass permissions on".to_owned());
        lines.join("\n")
    }

    #[test]
    fn an_empty_composer_holds_nothing() {
        assert_eq!(holds_text(&screen(&["\x1b[39m❯\u{a0}"])), Some(false));
        assert_eq!(holds_text(&screen(&["❯                    "])), Some(false));
    }

    #[test]
    fn a_dim_suggestion_holds_nothing() {
        let suggestion = "\x1b[39m❯\u{a0}\x1b[2myes shorten the message too";
        assert_eq!(holds_text(&screen(&[suggestion])), Some(false));
        let reset = "\x1b[39m❯\u{a0}\x1b[38;2;1;2;3;2mtry this\x1b[0m   ";
        assert_eq!(holds_text(&screen(&[reset])), Some(false));
    }

    #[test]
    fn typed_text_is_held() {
        assert_eq!(
            holds_text(&screen(&["\x1b[39m❯\u{a0}works now"])),
            Some(true)
        );
        // Dim ended, then typed.
        let after = "\x1b[39m❯\u{a0}\x1b[2m\x1b[22mworks now";
        assert_eq!(holds_text(&screen(&[after])), Some(true));
        // On a later line of a long input.
        assert_eq!(
            holds_text(&screen(&["❯\u{a0}", "  second line"])),
            Some(true)
        );
        // A titled rule above the composer.
        let titled =
            format!("{RULE}\n❯ works now\n{RULE}").replacen(RULE, "──────── Issue 20 ─", 1);
        assert_eq!(holds_text(&titled), Some(true));
    }

    #[test]
    fn no_composer_is_unknown() {
        assert_eq!(holds_text("● Done.\nctrl+o to toggle the transcript"), None);
        assert_eq!(holds_text(&format!("{RULE}\n❯ text")), None);
        assert_eq!(holds_text(""), None);
    }
}
