//! What has the keys of Codex's terminal, read off its cells: its composer, by
//! what is in it, or else what `view.rs` makes of the screen. How 0.179 draws
//! one turns on what it knows of the terminal: between two rules, on a shade,
//! or on nothing at all. Always its text starts by a `›` at the edge of its
//! pane, and the cursor shows there while it has the keys; no menu, question or
//! approval shows the cursor at such a place.

use unicode_width::UnicodeWidthChar;
use vendetta_harness::native::{Drawn, Holds};

/// What stands between a conversation and what is open beside it: the agents
/// overview, a diff, a side chat.
pub(crate) const DIVIDER: &str = "\u{2502}";
pub(crate) const RULE: &str = "\u{2500}";
/// What marks what has the keys: the composer, the row of a list, a field.
pub(crate) const MARK: &str = "\u{203a}";
/// What marks the composer, the second at the highest effort.
const MARKS: &[&str] = &[MARK, "\u{bb}"];
/// What marks it instead while what is typed there runs in the shell: the
/// first character of its text.
const SHELL: &str = "!";
/// The columns from there to its text.
const INDENT: usize = 2;
/// What an empty composer says, dim: no text in it is dim. As much of it as
/// fits.
const EMPTY: &[&str] = &["Ask Codex to do anything", "Ask a follow-up question"];
/// What the last line under it says while the transcript is browsed.
const BROWSING: &str = "Browsing";
/// What stands for a paste too long to show.
const LONG_PASTE: &str = "[Pasted Content ";
/// The rows the composer shows at least before it scrolls.
const SCROLLS: usize = 3;
/// The most rows Codex draws under it.
const UNDER: usize = 4;

/// A composer as it is drawn.
pub(crate) struct Composer {
    /// The rows of its text.
    rows: Vec<String>,
    /// What is under it.
    pub(crate) under: Vec<String>,
    /// The cursor is in it, not hidden.
    keyed: bool,
    empty: bool,
    /// It says something else that is not in it, as one that takes no text does.
    says: bool,
    shell: bool,
}

impl Composer {
    /// Whether what is pasted goes into it: it has the keys, or takes them back
    /// as the transcript is browsed. A dialog floating over it hides the cursor
    /// too.
    fn takes(&self) -> bool {
        let browsed = |line: &String| {
            let rest = line.trim().strip_prefix(BROWSING);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        };
        self.keyed || self.under.last().is_some_and(browsed)
    }
}

/// A cell: its character, none behind a wide one, on its background.
#[derive(Clone, Copy)]
struct Cell<'a> {
    text: &'a str,
    background: Option<&'a str>,
    dim: bool,
}

/// A pane of the screen's: what is right of its `left` dividers and left of
/// `right` others. A row's own dividers say where that is, as a character may be
/// wider on the terminal than here.
#[derive(Clone, Copy)]
struct Pane {
    left: usize,
    right: usize,
}

pub(crate) struct Screen<'a>(Vec<Vec<Cell<'a>>>);

impl<'a> Screen<'a> {
    pub(crate) fn of(drawn: &'a Drawn) -> Self {
        let row = |runs: &'a Vec<vendetta_harness::native::Run>| {
            let mut cells: Vec<Cell> = Vec::new();
            for run in runs {
                let cell = |text| Cell {
                    text,
                    background: run.background.as_deref(),
                    dim: run.dim,
                };
                for (at, c) in run.text.char_indices() {
                    let width = c.width().unwrap_or(0);
                    if width > 0 {
                        cells.push(cell(&run.text[at..at + c.len_utf8()]));
                        cells.extend((1..width).map(|_| cell("")));
                    }
                }
            }
            cells
        };
        Self(drawn.rows.iter().map(row).collect())
    }

    /// The text of each cell, by row.
    pub(crate) fn texts(&self) -> Vec<Vec<&'a str>> {
        let texts = |row: &Vec<Cell<'a>>| row.iter().map(|cell| cell.text).collect();
        self.0.iter().map(texts).collect()
    }

    pub(crate) fn dim(&self, column: usize, row: usize) -> bool {
        let cell = self.0.get(row).and_then(|row| row.get(column));
        cell.is_some_and(|cell| cell.dim)
    }

    /// The columns of the dividers in `row`.
    fn dividers(&self, row: usize) -> Vec<usize> {
        let cells = self.0[row].iter().enumerate();
        cells
            .filter(|(_, cell)| cell.text == DIVIDER)
            .map(|(column, _)| column)
            .collect()
    }

    /// The part of `row` that is in `pane`.
    fn part(&self, row: usize, pane: Pane) -> Option<&[Cell<'a>]> {
        let dividers = self.dividers(row);
        let from = match pane.left {
            0 => 0,
            nth => dividers.get(nth - 1)? + 1,
        };
        let to = match pane.right {
            0 => self.0[row].len(),
            nth => *dividers.get(dividers.len().checked_sub(nth)?)?,
        };
        self.0[row].get(from..to)
    }

    /// The composer marked in `row`, in the pane right of `left` dividers, while
    /// the cursor, if it shows, is in row `cursor`.
    fn composer(&self, row: usize, left: usize, cursor: Option<usize>) -> Option<Composer> {
        let marked = self.part(row, Pane { left, right: 0 })?;
        let blank = |cell: Option<&Cell>| cell.is_none_or(|cell| cell.text == " ");
        // The overview's divider has a column after it, a side chat's none.
        let edge = usize::from(left > 0 && blank(marked.first()));
        let mark = marked.get(edge)?;
        let shell = mark.text == SHELL && cursor.is_some();
        if !(shell || MARKS.contains(&mark.text)) || !blank(marked.get(edge + 1)) {
            return None;
        }
        // Over it is its rule or a blank row, and so only the dividers; a low
        // terminal has no room for that.
        let beside = row.checked_sub(1).unwrap_or(row);
        let right = self.dividers(beside).len().checked_sub(left)?;
        let pane = Pane { left, right };
        let part = |row: usize| self.part(row, pane).unwrap_or_default();
        let line = |row: usize| text(part(row));
        let ruled = if beside < row {
            let over = text(self.part(beside, pane)?);
            if !self::ruled(&over) && !over.trim().is_empty() {
                return None;
            }
            self::ruled(&over)
        } else {
            (row + 1..self.0.len()).any(|row| self::ruled(&line(row)))
        };
        let last = cursor.unwrap_or(row);
        let mut later = row + 1..self.0.len();
        let end = if ruled {
            later.find(|row| self::ruled(&line(*row)))?
        } else if mark.background.is_some() {
            let shaded = |row: usize| part(row).get(edge).and_then(|cell| cell.background);
            later
                .find(|row| shaded(*row) != mark.background)
                .unwrap_or(self.0.len())
        } else {
            later
                .find(|row| *row > last && line(*row).trim().is_empty())
                .unwrap_or(self.0.len())
        };
        if last >= end {
            return None;
        }
        let own = part(row).get(edge + INDENT..).unwrap_or_default();
        let dim = own.iter().take_while(|cell| cell.dim).count();
        let says = text(&own[..dim]);
        let mut rows = vec![text(own)];
        for row in row + 1..end {
            let (indent, own) = part(row).split_at((edge + INDENT).min(part(row).len()));
            if !text(indent).trim().is_empty() {
                return None;
            }
            rows.push(text(own));
        }
        while rows.len() > 1 && rows.last().is_some_and(|row| row.trim().is_empty()) {
            rows.pop();
        }
        let empty = |empty: &&str| says.starts_with(empty) || empty.starts_with(&says);
        let empty = dim > 0 && EMPTY.iter().any(empty);
        let under = (end..self.0.len()).map(line);
        let under = under.filter(|line| !line.trim().is_empty() && !self::ruled(line));
        let mut under: Vec<String> = under.collect();
        // The field of a view of its own stands at the edge too.
        if under
            .first()
            .is_some_and(|line| crate::field::submits(line) || crate::field::opens(line))
        {
            return None;
        }
        if under.len() > UNDER {
            under.clear();
        }
        Some(Composer {
            rows,
            under,
            keyed: cursor.is_some(),
            empty: empty && !shell,
            says: dim > 0,
            shell,
        })
    }
}

/// The composer on `drawn`: the one the cursor is in, or, while none shows, the
/// empty one that says so.
pub(crate) fn composer(drawn: &Drawn) -> Option<Composer> {
    let screen = Screen::of(drawn);
    let Some((column, row)) = drawn.cursor.map(|(x, y)| (usize::from(x), usize::from(y))) else {
        let mut rows = (0..screen.0.len()).rev();
        return rows.find_map(|row| {
            let mut panes = 0..=screen.dividers(row).len();
            let own = panes.find_map(|left| screen.composer(row, left, None));
            own.filter(|composer| composer.empty)
        });
    };
    let dividers = (row < screen.0.len()).then(|| screen.dividers(row))?;
    let before = dividers.iter().filter(|at| **at < column).count();
    // Its text may have the divider's character in it too.
    let composer = (0..=before).rev().find_map(|left| {
        let mut rows = (0..=row).rev();
        rows.find_map(|top| screen.composer(top, left, Some(row)))
    })?;
    // The cursor is below its text, as in the search for a line.
    let left_it = composer.empty && !composer.rows[1..].iter().all(|row| row.trim().is_empty());
    (!left_it).then_some(composer)
}

/// What has the keys on `drawn`, and for the composer whether `text` is all it
/// holds, unsent; none for a screen that shows neither it nor a view.
pub(crate) fn holds(drawn: &Drawn, text: &str) -> Option<Holds> {
    let Some(composer) = composer(drawn).filter(Composer::takes) else {
        return crate::view::view(drawn, text);
    };
    if composer.empty {
        return Some(Holds::Empty);
    }
    if composer.says {
        return None;
    }
    let mark = if composer.shell { SHELL } else { "" };
    Some(if whole(&composer.rows, mark, text) {
        Holds::Text
    } else {
        Holds::Draft {
            command: !composer.shell && composer.rows[0].trim_start().starts_with('/'),
            starts: starts(&composer.rows, mark, text),
        }
    })
}

/// Whether `mark` and the `rows` after it are all of `text`, or as much of its
/// end as a field shows of it.
pub(crate) fn whole(rows: &[String], mark: &str, text: &str) -> bool {
    let (text, length) = (solid(text), text.chars().count());
    let whole = |holds: String| {
        let long = holds
            .strip_prefix(&solid(LONG_PASTE))
            .and_then(|rest| rest.strip_suffix("chars]")?.parse().ok());
        holds == text
            || (rows.len() >= SCROLLS && !holds.is_empty() && text.ends_with(&holds))
            || long == Some(length)
    };
    whole(mark.to_owned() + &solid(&rows.concat()))
        || whole(mark.to_owned() + &rows.iter().map(|row| scrolled(row)).collect::<String>())
}

/// `row` without the arrows that say it is scrolled.
fn scrolled(row: &str) -> String {
    solid(row.trim_end().trim_end_matches(['\u{2191}', '\u{2193}']))
}

/// By how many characters `mark` and the `rows` after it are the start of
/// `text`, or as much of that start's end as a field shows of it; else 0.
fn starts(rows: &[String], mark: &str, text: &str) -> usize {
    let holds = mark.to_owned() + &rows.iter().map(|row| scrolled(row)).collect::<String>();
    let text = solid(text);
    if text.starts_with(&holds) || (rows.len() >= SCROLLS && text.contains(&holds)) {
        holds.chars().count()
    } else {
        0
    }
}

fn text(cells: &[Cell]) -> String {
    let text: String = cells.iter().map(|cell| cell.text).collect();
    text.trim_end().to_owned()
}

/// Whether `line` is one of the rules around the composer.
pub(crate) fn ruled(line: &str) -> bool {
    let line = line.trim();
    line.chars().count() > 1 && line.replace(RULE, "").is_empty()
}

/// `text` without its spaces, which wrapping changes, and what has no cell of
/// its own.
pub(crate) fn solid(text: &str) -> String {
    let shown = |c: &char| !c.is_whitespace() && c.width().is_some_and(|width| width > 0);
    text.chars().filter(shown).collect()
}

#[cfg(test)]
pub(crate) mod tests;
