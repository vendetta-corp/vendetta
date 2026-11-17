//! A pane's visible screen as styled runs of text, for clients that draw it
//! themselves: `screen`, which the chooser previews a machine's agent with.
//! Untrusted terminal output, never kept.
use serde_json::{Value, json};
use std::hash::{Hash, Hasher};

/// The most of a screen sent.
const COLUMNS: u16 = 300;
const ROWS: u16 = 120;

#[derive(Clone, Default, PartialEq)]
struct Style {
    fg: Option<String>,
    bg: Option<String>,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
}

/// `{cols, rows, lines, hash}`: each row as runs `{t, fg?, bg?, b?, d?, i?,
/// u?, v?}`, without trailing blanks.
pub(crate) fn runs(screen: &crate::hosts::host::Screen) -> Value {
    let parser = parse(screen);
    let parsed = parser.screen();
    let (rows, cols) = parsed.size();
    let (rows, cols) = (rows.min(ROWS), cols.min(COLUMNS));
    let lines: Vec<Value> = (0..rows)
        .map(|row| {
            let mut runs: Vec<(Style, String)> = Vec::new();
            for col in 0..cols {
                let Some(cell) = parsed.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let style = Style {
                    fg: color(cell.fgcolor()),
                    bg: color(cell.bgcolor()),
                    bold: cell.bold(),
                    dim: cell.dim(),
                    italic: cell.italic(),
                    underline: cell.underline(),
                    inverse: cell.inverse(),
                };
                let text = if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                };
                match runs.last_mut() {
                    Some((last, run)) if *last == style => run.push_str(text),
                    _ => runs.push((style, text.to_owned())),
                }
            }
            // Blanks that show nothing end a row early.
            while let Some((style, run)) = runs.last_mut()
                && style.bg.is_none()
                && !style.inverse
                && !style.underline
            {
                let kept = run.trim_end_matches(' ').len();
                run.truncate(kept);
                if !run.is_empty() {
                    break;
                }
                runs.pop();
            }
            runs.into_iter()
                .map(|(style, text)| {
                    let mut run = json!({"t": text});
                    for (key, color) in [("fg", style.fg), ("bg", style.bg)] {
                        if let Some(color) = color {
                            run[key] = json!(color);
                        }
                    }
                    for (key, on) in [
                        ("b", style.bold),
                        ("d", style.dim),
                        ("i", style.italic),
                        ("u", style.underline),
                        ("v", style.inverse),
                    ] {
                        if on {
                            run[key] = json!(true);
                        }
                    }
                    run
                })
                .collect()
        })
        .collect();
    let lines = Value::Array(lines);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (cols, rows, lines.to_string()).hash(&mut hasher);
    json!({"cols": cols, "rows": rows, "lines": lines, "hash": format!("{:016x}", hasher.finish())})
}

/// The captured screen in a terminal emulator. A capture holds physical
/// rows: each is placed on its own, so a full last row never wraps and
/// scrolls the screen up.
fn parse(screen: &crate::hosts::host::Screen) -> vt100::Parser {
    let height = screen.height.max(1);
    let mut parser = vt100::Parser::new(height, screen.width.max(1), 0);
    for (row, line) in screen
        .text
        .split_terminator('\n')
        .take(usize::from(height))
        .enumerate()
    {
        parser.process(format!("\x1b[{};1H", row + 1).as_bytes());
        parser.process(line.as_bytes());
    }
    parser
}

/// The terminal's own palette for its first 16 colors, exact otherwise.
fn color(color: vt100::Color) -> Option<String> {
    match color {
        vt100::Color::Default => None,
        vt100::Color::Idx(index) if index < 16 => Some(index.to_string()),
        vt100::Color::Idx(index) => {
            let (r, g, b) = xterm(index);
            Some(format!("#{r:02x}{g:02x}{b:02x}"))
        }
        vt100::Color::Rgb(r, g, b) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
    }
}

/// xterm's 6×6×6 color cube and grey ramp, for indexes 16 to 255.
fn xterm(index: u8) -> (u8, u8, u8) {
    if index >= 232 {
        let level = 8 + (index - 232) * 10;
        return (level, level, level);
    }
    let cube = index - 16;
    let level = |value: u8| if value == 0 { 0 } else { 55 + value * 40 };
    (level(cube / 36), level(cube / 6 % 6), level(cube % 6))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(text: &str, width: u16, height: u16) -> crate::hosts::host::Screen {
        crate::hosts::host::Screen {
            text: text.into(),
            width,
            height,
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: true,
        }
    }

    #[test]
    fn rows_become_styled_runs_without_trailing_blanks() {
        let value = runs(&screen(
            "plain \x1b[1;31mred bold\x1b[0m   \n\x1b[38;5;196mcube\x1b[38;2;1;2;3m rgb\x1b[0m\n\x1b[7m \x1b[0m",
            40,
            4,
        ));
        assert_eq!(value["cols"], 40);
        assert_eq!(value["rows"], 4);
        assert_eq!(
            value["lines"],
            json!([
                [{"t": "plain "}, {"t": "red bold", "fg": "1", "b": true}],
                [{"t": "cube", "fg": "#ff0000"}, {"t": " rgb", "fg": "#010203"}],
                [{"t": " ", "v": true}],
                []
            ])
        );
    }

    #[test]
    fn the_hash_follows_the_screen_and_size_is_bounded() {
        let first = runs(&screen("one", 10, 2));
        assert_eq!(first["hash"], runs(&screen("one", 10, 2))["hash"]);
        assert_ne!(first["hash"], runs(&screen("two", 10, 2))["hash"]);
        let wide = runs(&screen("x", 500, 300));
        assert_eq!(
            (wide["cols"].as_u64(), wide["rows"].as_u64()),
            (Some(300), Some(120))
        );
        assert_eq!(wide["lines"].as_array().unwrap().len(), 120);
    }

    #[test]
    fn wide_characters_are_sent_once() {
        let value = runs(&screen("界x", 10, 1));
        assert_eq!(value["lines"], json!([[{"t": "界x"}]]));
    }
}
