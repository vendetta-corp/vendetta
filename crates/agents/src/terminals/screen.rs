//! A pane's visible screen as styled runs of text, for clients that draw it
//! themselves: `screen`, which the chooser previews a sandbox's agent with. And
//! as its harness reads it ([`drawn`]).
//! Untrusted terminal output, never kept.
use std::hash::{Hash, Hasher};
use vendetta_harness::native::{Drawn, Run};
use vendetta_protocol::rpc::agents::{ScreenRun, ScreenShown};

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

/// Each row as styled runs, without trailing blanks; its `id` is the caller's.
pub fn runs(screen: &crate::terminals::terminal::Screen) -> ScreenShown {
    let parser = parse(screen);
    let parsed = parser.screen();
    let (rows, cols) = parsed.size();
    let (rows, cols) = (rows.min(ROWS), cols.min(COLUMNS));
    let style = |cell: &vt100::Cell| Style {
        fg: color(cell.fgcolor()),
        bg: color(cell.bgcolor()),
        bold: cell.bold(),
        dim: cell.dim(),
        italic: cell.italic(),
        underline: cell.underline(),
        inverse: cell.inverse(),
    };
    let blank = |style: &Style| style.bg.is_none() && !style.inverse && !style.underline;
    let lines: Vec<Vec<ScreenRun>> = (0..rows)
        .map(|row| {
            row_runs(parsed, row, cols, style, blank)
                .into_iter()
                .map(|(style, t)| ScreenRun {
                    t,
                    fg: style.fg,
                    bg: style.bg,
                    b: style.bold,
                    d: style.dim,
                    i: style.italic,
                    u: style.underline,
                    v: style.inverse,
                })
                .collect()
        })
        .collect();
    // Hashed as JSON, its keys sorted, as clients compare it.
    let shown = serde_json::to_value(&lines).unwrap_or_default().to_string();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (cols, rows, shown).hash(&mut hasher);
    ScreenShown {
        id: String::new(),
        cols,
        rows,
        lines,
        hash: format!("{:016x}", hasher.finish()),
    }
}

/// The whole screen as its harness reads it.
pub fn drawn(screen: &crate::terminals::terminal::Screen) -> Drawn {
    let parser = parse(screen);
    let parsed = parser.screen();
    let (rows, cols) = parsed.size();
    let style = |cell: &vt100::Cell| (color(cell.bgcolor()), cell.dim());
    let blank = |(background, _): &(Option<String>, bool)| background.is_none();
    let run = |((background, dim), text)| Run {
        text,
        background,
        dim,
    };
    let row = |row| {
        let runs = row_runs(parsed, row, cols, style, blank).into_iter();
        runs.map(run).collect()
    };
    Drawn {
        rows: (0..rows).map(row).collect(),
        cursor: screen
            .cursor_visible
            .then_some((screen.cursor_x, screen.cursor_y)),
    }
}

/// The first `cols` cells of `row` as runs of one style each, without the
/// blanks at its end in a style that is `blank`: they show nothing.
fn row_runs<S: PartialEq>(
    parsed: &vt100::Screen,
    row: u16,
    cols: u16,
    style: impl Fn(&vt100::Cell) -> S,
    blank: impl Fn(&S) -> bool,
) -> Vec<(S, String)> {
    let mut runs: Vec<(S, String)> = Vec::new();
    let cells = (0..cols).filter_map(|col| parsed.cell(row, col));
    for cell in cells.filter(|cell| !cell.is_wide_continuation()) {
        let style = style(cell);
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
    while let Some((style, run)) = runs.last_mut()
        && blank(style)
    {
        run.truncate(run.trim_end_matches(' ').len());
        if !run.is_empty() {
            break;
        }
        runs.pop();
    }
    runs
}

/// The captured screen in a terminal emulator. A capture holds physical
/// rows: each is placed on its own, so a full last row never wraps and
/// scrolls the screen up.
fn parse(screen: &crate::terminals::terminal::Screen) -> vt100::Parser {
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
    use serde_json::{Value, json};

    fn runs(screen: &crate::terminals::terminal::Screen) -> Value {
        serde_json::to_value(super::runs(screen)).unwrap()
    }

    fn screen(text: &str, width: u16, height: u16) -> crate::terminals::terminal::Screen {
        crate::terminals::terminal::Screen {
            text: text.into(),
            width,
            height,
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: true,
            title: None,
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

    /// Its harness gets all of it, however large, with the cursor while that
    /// shows.
    #[test]
    fn a_harness_reads_a_screens_cells_and_cursor() {
        let text = "\x1b[48;2;1;2;3m\u{203a} \x1b[2mAsk\x1b[22m   \n\x1b[0m  \x1b[44m \x1b[0m ";
        let mut screen = screen(text, 400, 200);
        (screen.cursor_x, screen.cursor_y) = (2, 0);
        let drawn = super::drawn(&screen);
        assert_eq!((drawn.rows.len(), drawn.cursor), (200, Some((2, 0))));
        assert_eq!(
            serde_json::to_value(&drawn.rows[..3]).unwrap(),
            json!([
                [
                    {"text": "\u{203a} ", "background": "#010203"},
                    {"text": "Ask", "background": "#010203", "dim": true},
                    {"text": "   ", "background": "#010203"},
                ],
                [{"text": "  "}, {"text": " ", "background": "4"}],
                [],
            ])
        );
        screen.cursor_visible = false;
        assert_eq!(super::drawn(&screen).cursor, None);
    }
}
