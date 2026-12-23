//! A field of a view of Codex's: it has the cursor, and Enter submits it. A
//! question or a form of an MCP server's is one, and so are a question's notes
//! and the option that takes the owner's own words.

use crate::composer::{self, MARK, Screen};
use crate::view::{self, Row};
use vendetta_harness::native::{Blocker, FieldText};

/// What Enter does in one, as its last lines say it.
const SUBMITS: &[&str] = &["enter submit", "enter to submit"];
/// What Enter does in a list under the composer.
const IN_COMPOSER: &[&str] = &["insert", "accept"];
/// What stands between two keys there.
const BETWEEN: &[&str] = &[" | ", " \u{b7} ", "   "];
/// What 0.153.4 draws down the side of a view that is only a field, and what
/// Enter does there.
const BAR: &str = "\u{258c}";
const CONFIRMS: &str = "press enter to confirm";

/// Whether `line` lists the Enter that submits a view's field.
pub(crate) fn submits(line: &str) -> bool {
    segments(line).any(|key| SUBMITS.iter().any(|submits| key.starts_with(submits)))
}

/// Whether `line` lists the keys of a view whose field opens the next one, not
/// of a list under the composer, whose Enter goes on in there.
pub(crate) fn opens(line: &str) -> bool {
    let enter = |key: &str| {
        key.strip_prefix("enter ")
            .is_some_and(|does| !IN_COMPOSER.contains(&does))
    };
    segments(line).any(enter) && segments(line).any(|key| key.starts_with("esc "))
}

pub(crate) fn segments(line: &str) -> impl Iterator<Item = &str> {
    let mut parts = vec![line];
    for between in BETWEEN {
        parts = parts.iter().flat_map(|part| part.split(between)).collect();
    }
    parts.into_iter().map(str::trim)
}

/// The field on `screen` with the cursor, which is at `cursor`, in the pane
/// `rows`, whose first column is `left`; and whether it holds `text`.
pub(crate) fn field(
    screen: &Screen,
    (column, row): (usize, usize),
    left: usize,
    rows: &[Row],
    text: &str,
) -> Option<Blocker> {
    let mut lines: Vec<String> = rows.iter().map(view::line).collect();
    let barred = lines.get(row)?.starts_with(BAR);
    let confirms = |line: &String| barred && line.to_lowercase().starts_with(CONFIRMS);
    let listed =
        view::keys_lines(&lines).find(|at| submits(&lines[*at]) || confirms(&lines[*at]))?;
    if barred {
        for line in &mut lines {
            *line = line.replacen(BAR, " ", 1);
        }
    }
    if row >= listed || column < left {
        return None;
    }
    let edge = |line: &String| line.trim().is_empty() || composer::ruled(line);
    let marked = |line: &String| line.trim_start().starts_with(MARK);
    let blank = |line: &String| line.trim().is_empty();
    // The first row of the bar, where the view starts.
    let title = (0..row)
        .rev()
        .take_while(|at| barred && rows[*at].first() == Some(&BAR))
        .last();
    // From its mark on; one down whose side a bar runs, from the blank row
    // under its title. What the owner wrote there may have blank rows too.
    let from = if barred {
        (title.unwrap_or(row)..row)
            .find(|at| blank(&lines[*at]))
            .map(|at| at + 1)
    } else {
        let indent = |line: &String| line.chars().take_while(|c| *c == ' ').count();
        (0..=row).rev().find(|at| marked(&lines[*at])).filter(|at| {
            let within = |line: &String| blank(line) || indent(line) >= indent(&lines[*at]) + 2;
            lines[at + 1..=row].iter().all(within)
        })
    };
    let mut top = row;
    while !marked(&lines[top]) && top > 0 && !edge(&lines[top - 1]) {
        top -= 1;
    }
    let top = from.unwrap_or(top);
    let end = (row..listed).find(|at| *at > row && edge(&lines[*at]));
    let end = end.unwrap_or(listed);
    let shown = &lines[title.unwrap_or(0).min(top)..top];
    let above = shown.iter().rposition(|line| !edge(line));
    let above = &shown[..above.map_or(0, |last| last + 1)];
    let first = view::first_option(above);
    let asked = first.unwrap_or(above.len());
    // The option that takes the owner's own words has its number before them.
    let named = first.map_or(0, |first| {
        let mut options = above[first..].iter().filter_map(|line| view::option(line));
        options.next_back().map_or(0, |(number, _)| number)
    });
    let mut own: Vec<String> = lines[top..end].to_vec();
    let start = own[0].trim_start();
    let start = start.strip_prefix(MARK).unwrap_or(start).trim_start();
    let numbered = start.strip_prefix(&format!("{}.", named + 1));
    let picked = above[asked..].iter().find(|line| marked(line));
    own[0] = numbered
        .filter(|_| named > 0 && picked.is_none())
        .unwrap_or(start)
        .to_owned();
    let empty = own.concat().trim().is_empty() || screen.dim(column, row);
    let mut asks: Vec<String> = view::question(&above[..asked]).into_iter().collect();
    match (picked, first) {
        // Notes on the option picked.
        (Some(picked), _) => {
            let picked = picked.trim_start();
            asks.push(view::words(picked.strip_prefix(MARK).unwrap_or(picked)));
        }
        (None, Some(first)) => {
            let options = above[first..].iter().map(|line| view::words(line));
            asks.extend(options.filter(|line| !line.is_empty()));
        }
        (None, None) => {}
    }
    let error = segments(&lines[listed]).next();
    Some(Blocker::Field {
        question: (!asks.is_empty()).then(|| asks.join("\n")),
        text: if empty {
            FieldText::Empty
        } else if composer::whole(&own, "", text) {
            FieldText::Same
        } else {
            FieldText::Other
        },
        error: error
            .filter(|error| error.ends_with('.'))
            .map(str::to_owned),
    })
}
