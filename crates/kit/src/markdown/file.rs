//! Links to files. No client can open one, and agents write them in most replies: the path shows
//! as text, alone where the label says no more than it does. What may be code stays as written.
use super::half_typed::GUARD;
use super::inline::unescaped;
use crate::link::percent_decoded;
use std::ops::Range;

pub(super) enum File {
    /// The path alone, with its line: the label is the path or its end.
    Alone(String),
    /// After the label, in parentheses.
    Named,
}

/// How the inline link at `range` shows, if its `address` is plainly a file's path.
pub(super) fn file(text: &str, range: &Range<usize>, address: &str) -> Option<File> {
    let joined = |c: char| c.is_alphanumeric() || "_)]".contains(c);
    let mut before = text[..range.start].chars().rev().filter(|c| *c != GUARD);
    let mut after = text[range.end..].chars().filter(|c| *c != GUARD);
    if before.next().is_some_and(joined)
        || after
            .next()
            .is_some_and(|c| c.is_alphanumeric() || "([".contains(c))
    {
        return None;
    }
    let (path, line) = placed(address)?;
    if !is_path(path) {
        return None;
    }
    // With a title or in other brackets it is more than a label and an address.
    let label = text[range.clone()]
        .strip_suffix(')')?
        .strip_suffix(address)?
        .strip_suffix("](")?
        .strip_prefix('[')?;
    if label.trim().is_empty() {
        return None;
    }
    let bare = label.strip_prefix('`').and_then(|l| l.strip_suffix('`'));
    let bare = bare.map_or_else(|| unescaped(label), str::to_owned);
    let Some((name, named)) = placed(&bare) else {
        return Some(File::Named);
    };
    let ends = path.strip_suffix(name);
    if name.is_empty() || !ends.is_some_and(|rest| rest.is_empty() || rest.ends_with('/')) {
        return Some(File::Named);
    }
    if line.is_empty() {
        // The label's own line, if it has one.
        return Some(File::Alone(format!("{path}{}", &bare[name.len()..])));
    }
    let same = line
        .strip_prefix(named.as_str())
        .is_some_and(|rest| named.is_empty() || rest.is_empty() || rest.starts_with([':', '-']));
    same.then(|| File::Alone(address.to_owned()))
}

/// The file's name, if a picture's `address` is one an agent's reply is sent with, as a message of
/// its own: of `vendetta_media::image_reference_path`, those outside its session.
pub(super) fn picture(address: &str) -> Option<String> {
    let path = address.strip_prefix("file://").unwrap_or(address);
    let local = path.starts_with('/') && !path.starts_with("//") && !address.contains(['?', '#']);
    if !local || path.len() == address.len() && path.contains(':') || address.len() > 4096 {
        return None;
    }
    let path = percent_decoded(path);
    let name = path.rsplit('/').next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    let sent = ["jpg", "jpeg", "png", "webp"];
    let sent = sent.iter().any(|one| extension.eq_ignore_ascii_case(one));
    (sent && !stem.is_empty() && !path.contains(char::is_control)).then(|| name.to_owned())
}

/// A path and its line, `12`, `12:3` or `12-20`, empty without one; none where what follows the
/// path is no line.
fn placed(place: &str) -> Option<(&str, String)> {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if let Some((path, lines)) = place.split_once('#') {
        let lines = lines.strip_prefix('L')?;
        let (from, to) = lines.split_once("-L").unwrap_or((lines, "0"));
        return (number(from) && number(to)).then(|| (path, lines.replace('L', "")));
    }
    let Some((path, line)) = place.split_once(':') else {
        return Some((place, String::new()));
    };
    let (from, column) = line.split_once(':').unwrap_or((line, "0"));
    (number(from) && number(column)).then(|| (path, line.to_owned()))
}

/// Whether an address with no scheme is plainly a path: it has a folder or ends in an extension,
/// and nothing in it is an operator's, a pattern's or a web address's.
fn is_path(path: &str) -> bool {
    let named = |c: char| c.is_alphanumeric() || "._-/~+@%()[]".contains(c);
    let extension = path.rsplit_once('.').is_some_and(|(name, extension)| {
        !name.is_empty()
            && !name.contains('@')
            && (1..=5).contains(&extension.len())
            && extension.bytes().all(|b| b.is_ascii_alphanumeric())
            && extension.bytes().any(|b| b.is_ascii_alphabetic())
    });
    path.chars().all(named)
        && path.contains(char::is_alphabetic)
        && !path.starts_with("//")
        && (path.contains('/') || extension)
}
