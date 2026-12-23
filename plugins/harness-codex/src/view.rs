//! What has Codex's terminal while its composer does not: a menu, a question,
//! an approval, a list. Read off its cells for the owner to answer, never to
//! tell whether something is open: the composer alone says that
//! (`composer.rs`), as Codex rewords its views from version to version.

use crate::composer::{DIVIDER, MARK, RULE, Screen};
use unicode_width::UnicodeWidthStr;
use vendetta_harness::native::{Blocker, DialogOption, Drawn, Holds, MAX_DIALOG_PICKS};

/// The lines a view spans at most.
const VIEW_LINES: usize = 30;
/// The most a screen's text says in a chat, in characters.
const MAX_TEXT: usize = 1800;
/// The most lines above its options that are its question.
const QUESTION_LINES: usize = 8;
/// The fewest rows a rule between two panes is drawn down.
const PANE_ROWS: usize = 5;
/// The last lines of a view, where it lists its keys.
const KEYS_LINES: usize = 2;
/// How much of the pane's width the column before the descriptions has, in
/// percent, where a label may go on below: Codex gives it 70 of its own.
const WRAPS: usize = 60;
/// What an option that cannot be picked is told by; it has no number.
const DISABLED: &str = " (disabled)";
/// The columns a row leaves free at most when the next word did not fit.
const MARGIN: usize = 6;
/// How the first choice of every approval ends: its key.
const APPROVES: &str = "(y)";
/// What a list drawn in part ends with, or starts with.
const MORE: &[&str] = &["\u{2193}", "\u{2191}"];
const MORE_SAID: &str = "More options are in the terminal.";
/// The option of a question that Enter opens a field for the owner's own words
/// at, by what it says of them.
const NOTES: &str = "Optionally, add details in notes";
/// The one that is such a field, of a question that does not wait.
const OTHER: &[&str] = &["Other", "Other (write an answer)"];
/// What counts down, and what follows its number.
const COUNTS: &[(&str, &str)] = &[
    (" \u{b7} auto-resolves in ", ""),
    ("Dismissing in ", "Dismissing\u{2026}"),
];
/// The first line of Codex's own screens as it starts; what is above it is its
/// logo, which moves.
const WELCOME: &str = "Welcome to Codex";
/// What follows the key that closes a text over the whole screen.
const CLOSES: &[&str] = &[" close", " to quit"];
/// How what is left to answer ends.
const LEFT: &str = " unanswered)";

pub(crate) type Row<'a> = Vec<&'a str>;

/// The view on `drawn`, and for a field of its whether that holds `text`; none
/// for a screen that shows none it knows.
pub(crate) fn view(drawn: &Drawn, text: &str) -> Option<Holds> {
    let screen = Screen::of(drawn);
    let rows = screen.texts();
    if let Some(overlay) = overlay(&rows) {
        return Some(Holds::View(overlay));
    }
    if let Some(floating) = floating(&rows) {
        return Some(read(&floating));
    }
    // Beside another pane, the one whose keys are listed has them.
    let panes = panes(&rows);
    let listed = panes.iter().find(|(_, pane)| lists_keys(pane));
    let (left, whole) = listed.or(panes.first().filter(|_| panes.len() == 1))?;
    let cursor = drawn.cursor.map(|(x, y)| (usize::from(x), usize::from(y)));
    let field = cursor.and_then(|at| crate::field::field(&screen, at, *left, whole, text));
    if let Some(field) = field {
        return Some(Holds::View(field));
    }
    (listed.is_some() || choice(whole).is_some()).then(|| read(whole))
}

/// The transcript, a diff, or another text over the whole screen, whose first
/// line is its title between slashes (`/ D I F F / / /`). What is in it is
/// never asked, and only the key it lists closes it: Esc browses its prompts.
fn overlay(rows: &[Row]) -> Option<Blocker> {
    let lines: Vec<String> = rows.iter().map(line).collect();
    let first = lines.iter().position(|line| !line.is_empty())?;
    let header = &lines[first];
    if !header.starts_with("/ ") || !header.ends_with(" /") {
        return None;
    }
    let title: String = header.chars().filter(|c| !"/ ".contains(*c)).collect();
    if title.is_empty() {
        return None;
    }
    let shown: Vec<&str> = lines[first + 1..]
        .iter()
        .map(String::as_str)
        .filter(|line| line.chars().any(char::is_alphanumeric))
        .collect();
    let last = text(&shown[shown.len().saturating_sub(VIEW_LINES)..]);
    let text = format!("{title}\n{last}");
    let closes = |key: &str| {
        let key = CLOSES.iter().find_map(|closes| key.strip_suffix(closes))?;
        let mut only = key.chars();
        only.next().filter(|_| only.next().is_none())
    };
    let key = keys_lines(&lines).find_map(|at| crate::field::segments(&lines[at]).find_map(closes));
    Some(match key {
        Some(key) => Blocker::Pager { text, key },
        None => Blocker::Unknown { text },
    })
}

pub(crate) fn line(row: &Row) -> String {
    row.concat().trim_end().to_owned()
}

fn cut<'a>(rows: &[Row<'a>], from: usize, to: usize) -> Vec<Row<'a>> {
    let cut = |row: &Row<'a>| row[from.min(row.len())..to.min(row.len())].to_vec();
    rows.iter().map(cut).collect()
}

/// The panes from left to right, each from its first column, between the rules
/// drawn down all of them.
fn panes<'a>(rows: &[Row<'a>]) -> Vec<(usize, Vec<Row<'a>>)> {
    let last = rows.iter().rposition(|row| !line(row).is_empty());
    let rows = &rows[..last.map_or(0, |last| last + 1)];
    let width = rows.iter().map(Vec::len).min().unwrap_or(0);
    let ruled = |x: &usize| rows.len() >= PANE_ROWS && rows.iter().all(|row| row[*x] == DIVIDER);
    let mut from = 0;
    let mut panes = Vec::new();
    for x in (1..width).filter(ruled).chain([usize::MAX]) {
        panes.push((from, cut(rows, from, x)));
        from = x.saturating_add(1);
    }
    panes
}

/// Whether `line` says what Enter or Esc does in a view, not in a turn that
/// runs (`Working (3s • esc to interrupt)`).
fn keys(line: &str) -> bool {
    let line = line.trim().to_lowercase();
    let mut words = line.split(|c: char| !c.is_alphanumeric());
    !line.ends_with(')') && words.any(|word| ["esc", "enter"].contains(&word))
}

/// The last of `lines`, from the bottom, where a view lists its keys.
pub(crate) fn keys_lines(lines: &[String]) -> impl Iterator<Item = usize> {
    let shown = |at: &usize| !lines[*at].trim().is_empty();
    (0..lines.len()).rev().filter(shown).take(KEYS_LINES)
}

/// Whether the last lines of `rows` list a view's keys.
fn lists_keys(rows: &[Row]) -> bool {
    let lines: Vec<String> = rows.iter().map(line).collect();
    keys_lines(&lines).any(|at| keys(&lines[at]))
}

/// The dialog or panel drawn over the rest, which stays on the screen: its
/// title or the row its keys act on, and those two columns further in below.
fn floating<'a>(rows: &[Row<'a>]) -> Option<Vec<Row<'a>>> {
    for (top, row) in rows.iter().enumerate() {
        for x in 2..row.len().saturating_sub(1) {
            let alone = row[x - 1] == " " && row[x + 1] == " ";
            let titled = alone && row[x] == RULE;
            if !titled && !(alone && row[x] == MARK) {
                continue;
            }
            let listed = |row: &Row| match row.get(x..) {
                Some([" ", " ", own @ ..]) => {
                    own.first().is_some_and(|cell| *cell != " ") && keys(&own.concat())
                }
                _ => false,
            };
            let below = &rows[top..];
            let Some(end) = below.iter().take(VIEW_LINES).position(listed) else {
                continue;
            };
            let from = if titled {
                top
            } else {
                top.saturating_sub(VIEW_LINES)
            };
            let dialog = cut(&rows[from..=top + end], x, usize::MAX);
            // What it covers runs on through its margin.
            let covered = |row: &Row| !row.iter().take(2).all(|cell| *cell == " ");
            let start = dialog[..top - from].iter().rposition(covered);
            return Some(dialog[start.map_or(0, |at| at + 1)..].to_vec());
        }
    }
    None
}

/// What the view `rows` asks: its numbered options where a chat can offer
/// them, else its text.
fn read(rows: &[Row]) -> Holds {
    let lines: Vec<String> = rows.iter().map(line).collect();
    match choice(rows) {
        Some(choice) if choice.options[0].label.ends_with(APPROVES) => return Holds::Approval,
        Some(choice) if choice.options.len() <= MAX_DIALOG_PICKS => return choice.asked(&lines),
        _ => {}
    }
    let lines: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| line.chars().any(char::is_alphanumeric))
        .collect();
    let welcome = lines.iter().rposition(|line| welcomes(line));
    let lines = &lines[welcome.unwrap_or_default()..];
    // Its own lines are indented; of the conversation's above it, only the one
    // a turn ends with is.
    let own = |line: &&str| {
        !line.trim_start().starts_with("Worked for ")
            && (line.starts_with([' ', '\u{203a}', '\u{258c}', '\u{2500}']) || keys(line))
    };
    let start = lines.iter().rposition(|line| !own(line));
    let start = start.map_or(0, |at| at + 1);
    let shown = if start < lines.len() {
        &lines[start..]
    } else {
        lines
    };
    Holds::View(Blocker::Unknown { text: long(shown) })
}

/// [`text`] of a whole view: of one too long its title, which tells it from
/// another as its rows change, and its last lines.
fn long(lines: &[&str]) -> String {
    let whole = text(lines);
    let Some(title) = lines.first().map(|line| words(line)) else {
        return whole;
    };
    if lines.len() <= VIEW_LINES && whole.starts_with(&title) {
        return whole;
    }
    let last = text(&lines[1..][lines.len().saturating_sub(VIEW_LINES)..]);
    format!("{title}\n\u{2026}\n{last}")
}

/// A numbered option: `› 1. Label  description`, its cursor optional.
pub(crate) fn option(line: &str) -> Option<(usize, DialogOption)> {
    let line = line.trim_start();
    let line = line.strip_prefix(MARK).unwrap_or(line).trim_start();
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

/// The last of `lines` that is a first option.
pub(crate) fn first_option(lines: &[String]) -> Option<usize> {
    let first = |line: &String| option(line).is_some_and(|(number, _)| number == 1);
    lines.iter().rposition(first)
}

/// A list of options as it is drawn.
struct Choice {
    question: Option<String>,
    options: Vec<DialogOption>,
    /// The one its keys act on.
    cursor: usize,
    /// It goes on below.
    more: bool,
}

impl Choice {
    /// What it asks the owner, `lines` being its view.
    fn asked(mut self, lines: &[String]) -> Holds {
        let last = self.options.len() - 1;
        let notes = self.options[last].description.as_deref();
        let mut words = notes.is_some_and(|text| text.starts_with(NOTES)) && !self.more;
        // That one is a field itself, never picked.
        if last > 0
            && self.cursor < last
            && OTHER.contains(&self.options[last].label.as_str())
            && keys_lines(lines).any(|at| crate::field::submits(&lines[at]))
        {
            self.options.pop();
            words = true;
        }
        if self.more {
            let asks = self.question.into_iter().chain([MORE_SAID.to_owned()]);
            self.question = Some(asks.collect::<Vec<_>>().join("\n"));
        }
        Holds::View(Blocker::Choice {
            question: self.question,
            options: self.options,
            cursor: Some(self.cursor),
            words: words.then_some(last),
        })
    }
}

/// The options numbered from 1 at the end of `rows`, the cursor on one, and
/// the lines just above the first, their question.
fn choice(rows: &[Row]) -> Option<Choice> {
    let lines: Vec<String> = rows.iter().map(line).collect();
    let first = first_option(&lines)?;
    let mut options: Vec<DialogOption> = Vec::new();
    let mut cursor = None;
    let mut ended = false;
    let mut more = false;
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let lines = &lines;
    for (at, line) in lines.iter().enumerate().skip(first) {
        let marked = line.trim_start().starts_with(MARK);
        if let Some((number, option)) = option(line)
            && number == options.len() + 1
        {
            cursor = cursor.or(marked.then_some(options.len()));
            options.push(option);
            ended = false;
        } else if marked {
            // A field under them takes the digits.
            return None;
        } else if MORE.contains(&line.trim()) || option(line).is_some_and(|(number, _)| number == 0)
        {
            ended = true;
            more = true;
        } else if line.is_empty() || keys(line) {
            ended = true;
        } else if separate(rows, at, width) {
            // Its keys number nine alone.
            more |= options.len() == MAX_DIALOG_PICKS && !line.contains(DISABLED);
            ended = true;
        } else if let Some(last) = options.last_mut().filter(|_| !ended) {
            // Too long for one line, in either column.
            let (label, description) = columns(&rows[..=at], last.description.is_some());
            extend(&mut last.label, label);
            if let Some(own) = &mut last.description {
                extend(own, description);
            }
        }
    }
    Some(Choice {
        question: question(&lines[..first]),
        options,
        cursor: cursor?,
        more,
    })
}

/// The column the label of the option in `row` starts at.
fn labelled(row: &Row) -> Option<usize> {
    option(&line(row))?;
    let dot = row.iter().position(|cell| *cell == ".")?;
    let label = row[dot + 1..].iter().position(|cell| *cell != " ")?;
    Some(dot + 1 + label)
}

/// The column its description starts at.
fn described(row: &Row) -> Option<usize> {
    let label = labelled(row)?;
    let gap = row[label..]
        .windows(2)
        .position(|cells| cells == [" ", " "])?;
    let description = row[label + gap..].iter().position(|cell| *cell != " ")?;
    Some(label + gap + description)
}

/// The rest of a label and of its description in the last of `rows`, one under
/// their option's: each stands in its own column.
fn columns<'a, 'b>(rows: &'b [Row<'a>], says: bool) -> (&'b [&'a str], &'b [&'a str]) {
    let row = &rows[rows.len() - 1];
    if !says {
        return (row, &[]);
    }
    let own = rows.iter().rev().find_map(described).unwrap_or(0);
    let apart = |cells: &[&str]| cells.iter().rev().take(2).all(|cell| *cell == " ");
    match row.split_at(own.min(row.len())) {
        (label, description) if description.is_empty() || apart(label) => (label, description),
        _ => (&[], row),
    }
}

fn extend(text: &mut String, more: &[&str]) {
    let more = more.concat();
    if !more.trim().is_empty() {
        *text = format!("{text} {}", more.trim());
    }
}

/// Whether the row `at`, under an option, is one of its own that has no number,
/// not the rest of that option: the row above had room for its first word, or
/// it says that it cannot be picked.
fn separate(rows: &[Row], at: usize, width: usize) -> bool {
    let shown = line(&rows[at]);
    if shown.contains(DISABLED) {
        return true;
    }
    let option = rows[..at].iter().rev().find(|row| labelled(row).is_some());
    let Some(option) = option else {
        return false;
    };
    let starts = rows[at].iter().position(|cell| *cell != " ");
    if labelled(option) != starts {
        return false;
    }
    // A label goes on below in its own column, once that is as wide as it gets.
    let column = described(option).filter(|column| column * 100 >= width * WRAPS);
    let column = column.unwrap_or(width);
    let above = &rows[at - 1][..column.min(rows[at - 1].len())];
    let above = above
        .iter()
        .rposition(|cell| *cell != " ")
        .map_or(0, |last| last + 1);
    let word = shown.split_whitespace().next().unwrap_or_default();
    above + 1 + word.width() + MARGIN < column
}

/// What the last of `lines` ask: a view's own, not the conversation's above.
pub(crate) fn question(lines: &[String]) -> Option<String> {
    let mut question: Vec<&str> = Vec::new();
    let mut gap = 0;
    for line in lines.iter().rev() {
        let text = line.trim_start();
        if text.is_empty() {
            gap += 1;
            continue;
        }
        let conversation = [
            '\u{26a0}', '\u{2022}', '\u{25a0}', '\u{2570}', '\u{256d}', '\u{2502}', '\u{2500}',
            '\u{203a}', '\u{25b8}', '\u{21b3}',
        ];
        if question.len() == QUESTION_LINES
            || (gap > 1 && !question.is_empty())
            || text.starts_with(conversation)
        {
            break;
        }
        gap = 0;
        question.push(line);
        if welcomes(line) {
            break;
        }
    }
    question.reverse();
    let question = text(&question);
    (!question.is_empty()).then_some(question)
}

fn welcomes(line: &str) -> bool {
    line.trim_start().starts_with(WELCOME)
}

/// The words of `line`, the same while it counts down or its field fills.
pub(crate) fn words(line: &str) -> String {
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let counting = COUNTS.iter().find_map(|(counts, then)| {
        let (before, _) = words.split_once(counts)?;
        Some(format!("{before}{then}"))
    });
    let words = counting.unwrap_or(words);
    let left = words.strip_suffix(LEFT).and_then(|said| said.rfind(" ("));
    match left {
        Some(at) => words[..at].to_owned(),
        None => words,
    }
}

/// Lines as a chat shows them: each line's words, the last of them where too long.
fn text(lines: &[&str]) -> String {
    let lines: Vec<String> = lines.iter().map(|line| words(line)).collect();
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
mod tests;
