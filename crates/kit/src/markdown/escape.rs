//! Which backslashes are marks. CommonMark takes one before any punctuation; here it goes only
//! where the character after it would be read as a mark, so `\d+\.\d+` and `C:\.config` stay.
use super::half_typed::GUARD;
use super::lines::{Fence, content};
use std::collections::HashMap;

/// How far around a character its other half is looked for, in bytes.
const NEAR: usize = 500;

/// Whether the character at `at`, after a backslash, would be a mark without it. `pairs`: the
/// text's [`Pairs`]; `cell`: it is in a table. Where that is not certain it is none: a backslash
/// kept does no harm, and one lost breaks a command.
pub(super) fn is_mark(text: &str, at: usize, pairs: &Pairs, cell: bool) -> bool {
    let Some(c) = text[at..].chars().next() else {
        return false;
    };
    // An escaped backslash: what it stands before decides.
    if c == '\\' {
        let next = text[at + 1..].chars().next();
        return next.is_some_and(|c| c.is_ascii_punctuation() && c != '\\')
            && is_mark(text, at + 1, pairs, cell);
    }
    if PAIRED.contains(&c) {
        return pairs.0.binary_search(&at).is_ok();
    }
    let back = text[..at].strip_suffix('\\').unwrap_or(&text[..at]);
    let before = &back[back.ceil_char_boundary(back.len().saturating_sub(NEAR))..];
    let before = before.rfind("\n\n").map_or(before, |end| &before[end..]);
    let after = &text[at + c.len_utf8()..];
    let after = &after[..after.floor_char_boundary(NEAR)];
    let after = after.find("\n\n").map_or(after, |end| &after[..end]);
    let previous = before.chars().rev().find(|c| *c != GUARD);
    // Whether an address a link would be made of is one that shows as a link.
    let led = |rest: &str| {
        rest.split_once(')').is_some_and(|(address, _)| {
            !address.contains(char::is_whitespace) && super::link_target(address).is_some()
        })
    };
    match c {
        '!' if !after.trim_start_matches(GUARD).trim_start_matches('\\').starts_with('[') => false,
        '[' | '!' => after.split_once("](").is_some_and(|(_, rest)| led(rest)),
        ']' => before.contains('[') && after.strip_prefix('(').is_some_and(led),
        '(' => previous == Some(']') && before.contains('[') && led(after),
        '<' => after.split_once('>').is_some_and(|(address, _)| {
            super::link_target(address).is_some() || super::inline::is_email(address)
        }),
        '&' => after.split_once(';').is_some_and(|(name, _)| {
            name.len() <= 32 && !name.contains(char::is_whitespace) && {
                let entity = format!("&{name};");
                !matches!(pulldown_cmark::Parser::new(&entity).nth(1),
                    Some(pulldown_cmark::Event::Text(text)) if text.starts_with('&') && name != "amp")
            }
        }),
        '|' => cell,
        '>' | '#' | '-' | '+' | '=' | '.' | ')' => {
            let line = before.rfind('\n').map_or(before, |end| &before[end + 1..]);
            // A list's marker is one only before a blank.
            let marked = line.is_empty() || line.ends_with([' ', '\t', '>', GUARD]);
            let from = if marked { content(line).0 } else { 0 };
            let lead = line[from..].trim_start_matches([' ', '\t', '>', GUARD]);
            let after = after.lines().next().unwrap_or_default();
            let rest = after.trim_start_matches(c);
            // An item or a heading of something, or a line of nothing else.
            let begins = |rest: &str| rest.starts_with([' ', '\t']) && !rest.trim().is_empty();
            let rule = after.len() - rest.len() >= 2 && rest.trim().is_empty();
            match c {
                '>' => lead.is_empty(),
                '#' => lead.is_empty() && begins(rest),
                '-' => lead.is_empty() && (begins(after) || rule),
                '=' => lead.is_empty() && rule,
                '+' => lead.is_empty() && begins(after),
                _ => {
                    (1..=9).contains(&lead.len())
                        && lead.bytes().all(|b| b.is_ascii_digit())
                        && begins(after)
                }
            }
        }
        _ => false,
    }
}

/// Marks that need another like them.
const PAIRED: [char; 4] = ['*', '_', '~', '`'];

/// Where the marks are that would have their other half if the text had no backslashes, in order.
#[derive(Default)]
pub(super) struct Pairs(Vec<usize>);

/// Marks of one kind side by side: where they are, and what they may do.
struct Run {
    mark: char,
    /// What it follows.
    before: Option<char>,
    places: Vec<usize>,
    opens: bool,
    closes: bool,
    /// What it opens is drawn as written.
    plain: bool,
    paired: bool,
}

impl Pairs {
    pub(super) fn of(text: &str) -> Self {
        let mut pairs = Self::default();
        if !text.contains('\\') {
            return pairs;
        }
        // Marks pair within a paragraph, an item's line, a heading, or a table's cell.
        let mut from = 0;
        let mut at = 0;
        let mut table = false;
        let mut fence: Option<Fence> = None;
        for line in text.split_inclusive('\n') {
            let start = at;
            at += line.len();
            let (lead, _) = content(line);
            let rest = &line[lead..];
            let heading = rest.starts_with('#')
                && rest
                    .trim_start_matches('#')
                    .starts_with(char::is_whitespace);
            let own = if let Some(open) = &fence {
                if open.closes(line) {
                    fence = None;
                }
                from = at;
                continue;
            } else {
                fence = Fence::opens(line);
                fence.is_some() || rest.trim().is_empty()
            };
            if own || heading || !line[..lead].trim_matches(['>', ' ', '\t']).is_empty() {
                pairs.read(text, from, start, table);
                from = if own { at } else { start };
                table = false;
            }
            table |= rest.contains('-') && rest.trim().chars().all(|c| "|-: ".contains(c));
            if heading {
                pairs.read(text, from, at, false);
                from = at;
            }
        }
        if fence.is_none() {
            pairs.read(text, from, text.len(), table);
        }
        pairs
    }

    fn read(&mut self, text: &str, from: usize, to: usize, table: bool) {
        let mut runs: Vec<Run> = Vec::new();
        let mut before = None;
        // The last run still goes on.
        let mut open = false;
        let mut chars = text[from..to].char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            let next = chars.peek().map(|(_, c)| *c);
            if c == GUARD || c == '\\' && next.is_some_and(|c| c.is_ascii_punctuation()) {
                if c == '\\' && next == Some('|') {
                    // No cell ends here.
                    chars.next();
                    end(&mut runs, &mut open, Some('|'));
                    before = Some('|');
                }
                continue;
            }
            if open && runs.last().is_some_and(|run| run.mark == c) {
                runs.last_mut()
                    .into_iter()
                    .for_each(|run| run.places.push(from + at));
                continue;
            }
            let cell = table && matches!(c, '|' | '\n');
            end(&mut runs, &mut open, (!cell).then_some(c));
            if cell {
                self.pair(&mut runs);
                before = None;
                continue;
            }
            if PAIRED.contains(&c) {
                runs.push(Run {
                    mark: c,
                    before,
                    places: vec![from + at],
                    opens: false,
                    closes: false,
                    plain: false,
                    paired: false,
                });
                open = true;
            }
            // A link holds its label's marks to itself.
            if matches!(c, '[' | ']' | ')' | '>')
                || c == '<' && next.is_some_and(|c| c.is_alphabetic() || "/!?".contains(c))
            {
                runs.push(Run {
                    mark: c,
                    before,
                    places: Vec::new(),
                    opens: false,
                    closes: c == ']' && next == Some('('),
                    plain: true,
                    paired: false,
                });
            }
            before = Some(c);
        }
        end(&mut runs, &mut open, None);
        self.pair(&mut runs);
    }

    /// Takes the runs of one stretch, and keeps the places of those with another half.
    fn pair(&mut self, runs: &mut Vec<Run>) {
        // Code first: nothing in it is a mark.
        let mut later = HashMap::new();
        let mut ends = vec![None; runs.len()];
        for (index, run) in runs
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, run)| run.mark == '`')
        {
            ends[index] = later.insert(run.places.len(), index);
        }
        let mut index = 0;
        let (mut address, mut tag) = (false, false);
        while index < runs.len() {
            match runs[index].mark {
                ']' if runs[index].closes => address = true,
                ')' => address = false,
                '<' => tag = true,
                '>' => tag = false,
                // An address or a tag may hold the sign or not: nothing after it is certain.
                mark if tag && PAIRED.contains(&mark) || address && mark == '`' => {
                    runs.truncate(index);
                    break;
                }
                _ => {}
            }
            if let Some(end) = ends[index] {
                runs[index].paired = true;
                runs[end].paired = true;
                for run in &mut runs[index + 1..end] {
                    (run.opens, run.closes) = (false, false);
                }
                index = end;
            }
            index += 1;
        }
        let mut brackets = Vec::new();
        let mut address = false;
        for index in 0..runs.len() {
            match runs[index].mark {
                '[' => brackets.push(index),
                ']' => {
                    let start = brackets.pop().filter(|_| runs[index].closes);
                    runs[index].closes = start.is_some();
                    if let Some(start) = start {
                        runs[start].opens = true;
                        address = true;
                    }
                }
                ')' => address = false,
                _ if address => (runs[index].opens, runs[index].closes) = (false, false),
                _ => {}
            }
        }
        // Then each that closes takes the last of its mark that is open, and all between are text.
        // Where their lengths differ, what pairs from there on is not certain.
        let mut open: Vec<usize> = Vec::new();
        let mut waiting: HashMap<char, usize> = HashMap::new();
        let mut around = Vec::new();
        'runs: for index in 0..runs.len() {
            match (runs[index].mark, runs[index].opens, runs[index].closes) {
                ('[', true, _) => around.push((open.len(), std::mem::take(&mut waiting))),
                (']', _, true) => {
                    if let Some((length, outside)) = around.pop() {
                        open.truncate(length);
                        waiting = outside;
                    }
                }
                _ => {}
            }
            if !PAIRED.contains(&runs[index].mark) {
                continue;
            }
            let mark = runs[index].mark;
            if runs[index].closes && waiting.get(&mark).is_some_and(|count| *count > 0) {
                while let Some(from) = open.pop() {
                    *waiting.entry(runs[from].mark).or_default() -= 1;
                    if runs[from].mark != mark {
                        continue;
                    }
                    if runs[from].places.len() != runs[index].places.len() {
                        break 'runs;
                    }
                    let drawn = !runs[from].plain;
                    runs[from].paired = drawn;
                    runs[index].paired = drawn;
                    break;
                }
            } else if runs[index].opens {
                open.push(index);
                *waiting.entry(mark).or_default() += 1;
            }
        }
        for run in runs.drain(..).filter(|run| run.paired) {
            self.0.extend(run.places);
        }
    }
}

/// Neither a letter, a digit nor blank.
fn is_sign(c: char) -> bool {
    !c.is_alphanumeric() && !c.is_whitespace()
}

/// A run ends before `next`: whether it opens and closes, as the parser has it.
fn end(runs: &mut [Run], open: &mut bool, next: Option<char>) {
    if !std::mem::take(open) {
        return;
    }
    let Some(run) = runs.last_mut() else { return };
    let before = run.before;
    let after_blank = before.is_none_or(char::is_whitespace);
    let after_sign = before.is_some_and(is_sign);
    let blank = next.is_none_or(char::is_whitespace);
    let sign = next.is_some_and(is_sign);
    let word = !blank && !sign;
    // Stars and two tildes may open and close in a word.
    let length = run.places.len();
    let inner = run.mark == '*' || run.mark == '~' && length == 2;
    run.opens = !blank && (after_blank || after_sign || inner && word);
    run.closes = !after_blank && (blank || sign || inner && !after_sign);
    // The kit draws no single tilde, and no star that opens in a word: `2*3*4` is a sum.
    run.plain = match (run.mark, length) {
        ('*', 1) => before.is_some_and(|c| c.is_alphanumeric() && c < '\u{2E80}'),
        ('*', 2) => [before, next]
            .iter()
            .all(|c| c.is_some_and(|c| c.is_ascii_digit())),
        ('~', length) => length != 2,
        (_, length) => length > 2,
    };
    // What one kind right beside another does is not certain.
    run.plain |= [before, next].iter().flatten().any(|c| PAIRED.contains(c));
    if run.mark == '~' && length > 2 {
        (run.opens, run.closes) = (false, false);
    }
}
