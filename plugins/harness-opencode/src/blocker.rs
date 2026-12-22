//! What holds OpenCode's terminal, read off its screen: a dialog it draws
//! over the session (its model, session, agent, and command pickers), whose
//! search box a typed command and its Enter would go to. Messages go natively
//! past it. Only that dialog counts; any other screen holds nothing.
use vendetta_harness::native::Blocker;

/// The rows a dialog spans at most, its header included.
const DIALOG_ROWS: usize = 24;
/// The most a screen's text says in a chat, in characters.
const MAX_TEXT: usize = 1800;
/// The close hint at the right end of every dialog's header row.
const CLOSE: &str = "esc";

/// What holds OpenCode's terminal on `screen` (plain text, as its host
/// captures it): its dialog's header row, `Title …… esc`, and the rows under
/// it, as its text; `None` without that row.
pub(crate) fn blocker(screen: &str) -> Option<Blocker> {
    let lines: Vec<Vec<char>> = screen
        .lines()
        .map(|line| line.trim_end().chars().collect())
        .collect();
    let (row, column) = lines
        .iter()
        .enumerate()
        .rev()
        .find_map(|(row, line)| header(line).map(|column| (row, column)))?;
    let title: String = lines[row].iter().skip(column).collect();
    let title = title
        .strip_suffix(CLOSE)
        .unwrap_or(&title)
        .trim()
        .to_owned();
    let mut text = vec![title];
    // A row's marker (`●` for the current choice) sits two columns left.
    for line in lines.iter().skip(row + 1).take(DIALOG_ROWS) {
        let cell: String = line.iter().skip(column.saturating_sub(2)).collect();
        let cell = cell.split_whitespace().collect::<Vec<_>>().join(" ");
        if cell.is_empty() {
            continue;
        }
        let hint = cell.contains("ctrl+");
        text.push(cell);
        if hint {
            break;
        }
    }
    let mut kept = String::new();
    for cell in text {
        if kept.chars().count() + cell.chars().count() + 1 > MAX_TEXT {
            break;
        }
        if !kept.is_empty() {
            kept.push('\n');
        }
        kept.push_str(&cell);
    }
    Some(Blocker::Unknown { text: kept })
}

/// A dialog's header row: a title, then at least three spaces and `esc`
/// ending the row; the title's column.
fn header(line: &[char]) -> Option<usize> {
    let line: String = line.iter().collect();
    let before = line.strip_suffix(CLOSE)?;
    if !before.ends_with("   ") {
        return None;
    }
    let title = before.trim_end();
    // The title is the row's last run of text, three spaces from what the
    // session shows beside the dialog.
    let start = title
        .rfind("   ")
        .map_or(title.len() - title.trim_start().len(), |gap| gap + 3);
    let start = start + title[start..].len() - title[start..].trim_start().len();
    let name = &title[start..];
    if name.is_empty() || !name.chars().next().is_some_and(char::is_alphanumeric) {
        return None;
    }
    Some(line[..start].chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODELS: &str = "  ┃  MSG over /models                       Select model                                     esc
  ┃
                                            Search
  ┃
  ┃  Google Generative AI API key is mis    Gemini 3.8 Flash
  ┃  GOOGLE_GENERATIVE_AI_API_KEY enviro    Gemini 4 Carbon
     ▣  Build · Nano Banana Pro             Gemini 4 Neon
                                          ● Nano Banana Pro
                                            Connect provider ctrl+a  Favorite ctrl+f
  ┃
  ┃  Build · Nano Banana Pro Google                                         /tmp/project
  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀
                                                     tab agents  ctrl+p commands    • OpenCode 1.17.7
";

    /// OpenCode 2.6.6's, over a session with its sidebar.
    const MODELS_2: &str = "   First session                   Second session                • Third session                 +
  ┃
  ┃  Find it                                                                                        Third session
  ┃
                                                                                                    MCP
     + 1 tool                                                                                       • vendetta                  Connected

     ↳ General finished · child work        Search models                                    esc

     Done with <background-result kind=\"    Fake
                                        ┃ ▪ M
     Build · M · 182ms
                                            Free
  ┃                                         DeepSeek V4.1 Flash 1214 Free
  ┃  hello                                  Big Pickle
  ┃

     Build · M · 20ms                       connect integration ctrl+a           favorite ctrl+f

  ┃  Build · M Fake
  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀
  /tmp/project                                                 shift+tab agents  ctrl+p commands    /tmp/project
";

    #[test]
    fn a_dialog_is_its_header_and_rows() {
        let Some(Blocker::Unknown { text }) = blocker(MODELS) else {
            panic!("not a dialog");
        };
        assert_eq!(
            text,
            "Select model\nSearch\nGemini 3.8 Flash\nGemini 4 Carbon\nGemini 4 Neon\n● Nano Banana Pro\nConnect provider ctrl+a Favorite ctrl+f"
        );
        let Some(Blocker::Unknown { text }) = blocker(MODELS_2) else {
            panic!("not a dialog");
        };
        assert_eq!(
            text,
            "Search models\nFake\n▪ M\nFree\nDeepSeek V4.1 Flash 1214 Free\nBig Pickle\nconnect integration ctrl+a favorite ctrl+f"
        );
    }

    #[test]
    fn anything_else_holds_nothing() {
        let session = "  ┃  hello\n  ┃  Build · Nano Banana Pro Google\n  ╹▀▀▀▀▀▀▀▀\n          tab agents  ctrl+p commands    • OpenCode 1.17.7\n";
        assert_eq!(blocker(session), None);
        let session = MODELS_2.replace("esc", "   ");
        assert_eq!(blocker(&session), None);
        assert_eq!(blocker("RAW FIXTURE READY\n$ \n"), None);
        // A reply that ends in "esc" is no header.
        assert_eq!(blocker("  ┃  press esc\n"), None);
        assert_eq!(blocker("  ┃  Working      esc interrupt\n"), None);
        assert_eq!(blocker(""), None);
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
                asks: false,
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
    fn the_model_picker_is_dismissed_from_a_chat_with_esc() {
        answered_from_a_chat(MODELS, "Select model");
        answered_from_a_chat(MODELS_2, "Search models");
    }
}
