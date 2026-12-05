//! Where a turn the provider bounds ends: near its bound only whole sentences
//! go, and the turn ends at the last of them, so its rest, spoken on a
//! `continue` floor, joins where a pause belongs.

use std::time::{Duration, Instant};

/// From this long before the bound only whole sentences are sent.
const SENTENCES_BEFORE: Duration = Duration::from_secs(5);
/// The turn ends this long before the bound: time for its last `say`.
const END_BEFORE: Duration = Duration::from_secs(1);

/// When a turn's words must be whole sentences, and when it ends.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bound {
    sentences: Instant,
    end: Instant,
}

impl Bound {
    /// A turn begun at `start` whose words the provider takes for `max`.
    pub(crate) fn new(start: Instant, max: Duration) -> Self {
        Self {
            sentences: start + max - SENTENCES_BEFORE.min(max / 2),
            end: start + max - END_BEFORE.min(max / 4),
        }
    }
}

/// What of a turn's unsent words goes now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// The first this many bytes; the turn goes on.
    Send(usize),
    /// The first this many bytes, as the turn's last; the rest is cut.
    End(usize),
    /// Nothing until more is written, or until then.
    Hold(Instant),
}

/// What of `pending` goes at `now`: all of it until the sentences start,
/// then up to its last sentence end; at the end, the turn ends there. Without
/// one it ends where the words sent did (`whole`: at a sentence end), or, in
/// the middle of a sentence, at the last word.
pub(crate) fn next(bound: Option<Bound>, pending: &str, whole: bool, now: Instant) -> Next {
    let Some(bound) = bound.filter(|bound| now >= bound.sentences) else {
        return Next::Send(pending.len());
    };
    if now >= bound.end {
        let word = || (!whole).then(|| word_end(pending)).flatten();
        return Next::End(sentence_end(pending).or_else(word).unwrap_or(0));
    }
    match sentence_end(pending) {
        Some(end) => Next::Send(end),
        None => Next::Hold(bound.end),
    }
}

/// Where the last whole sentence in `text` ends: after `.`, `!`, `?`, or `…`
/// and any closing quote or bracket, followed by a space; or at a line break.
fn sentence_end(text: &str) -> Option<usize> {
    let mut end = None;
    let mut after_stop = None;
    for (at, ch) in text.char_indices() {
        if ch == '\n' {
            end = Some(at);
        } else if ch.is_whitespace() {
            if let Some(stop) = after_stop {
                end = Some(stop);
            }
        } else if matches!(ch, '.' | '!' | '?' | '…')
            || (after_stop.is_some() && matches!(ch, '"' | '\'' | '”' | '’' | ')' | ']'))
        {
            after_stop = Some(at + ch.len_utf8());
            continue;
        }
        after_stop = None;
    }
    end.filter(|&end| text[..end].chars().any(char::is_alphanumeric))
}

/// Whether words sent ending with `text` end a sentence.
pub(crate) fn ends_sentence(text: &str) -> bool {
    let text = text.trim_end_matches([' ', '\t']);
    text.ends_with('\n')
        || text
            .trim_end_matches(['"', '\'', '”', '’', ')', ']'])
            .ends_with(['.', '!', '?', '…'])
}

/// Where the last whole word in `text` ends: at its last space.
fn word_end(text: &str) -> Option<usize> {
    text.trim_end()
        .rfind(char::is_whitespace)
        .filter(|&end| text[..end].chars().any(char::is_alphanumeric))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: Duration = Duration::from_secs(40);

    #[test]
    fn sentences_end_at_a_stop_and_a_space_or_a_line_break() {
        assert_eq!(sentence_end("One. Two"), Some(4));
        assert_eq!(sentence_end("One. Two! Three"), Some(9));
        assert_eq!(sentence_end("It said \"no.\" Then"), Some(13));
        assert_eq!(sentence_end("Pi is 3.14 and"), None);
        assert_eq!(sentence_end("No end yet."), None);
        assert_eq!(sentence_end("A list:\nfirst"), Some(7));
        assert_eq!(sentence_end("¿Qué? Sí… claro"), Some(14));
        assert_eq!(sentence_end(". leading"), None);
        assert_eq!(word_end("half a sente"), Some(6));
        assert_eq!(word_end("word"), None);
        assert!(
            ends_sentence("Done.") && ends_sentence("He said \"no.\" ") && ends_sentence("A:\n")
        );
        assert!(!ends_sentence("half a") && !ends_sentence("list:"));
    }

    #[test]
    fn far_from_the_bound_everything_goes() {
        let start = Instant::now();
        let bound = Bound::new(start, MAX);
        assert_eq!(next(None, "half a sen", false, start + MAX), Next::Send(10));
        let early = start + Duration::from_secs(34);
        assert_eq!(
            next(Some(bound), "half a sen", false, early),
            Next::Send(10)
        );
    }

    #[test]
    fn near_the_bound_only_whole_sentences_go_and_the_turn_ends_at_the_last() {
        let start = Instant::now();
        let bound = Bound::new(start, MAX);
        let near = start + Duration::from_secs(36);
        assert_eq!(
            next(Some(bound), "Done. And then", false, near),
            Next::Send(5)
        );
        assert_eq!(
            next(Some(bound), "and then", false, near),
            Next::Hold(start + Duration::from_secs(39))
        );
        let end = start + Duration::from_secs(39);
        assert_eq!(
            next(Some(bound), "Done. And then", false, end),
            Next::End(5)
        );
        // Without a sentence, where the words sent ended a sentence...
        assert_eq!(next(Some(bound), " And then the", true, end), Next::End(0));
        // ...or, in the middle of one, at a word; without words, nothing.
        assert_eq!(next(Some(bound), "and then the", false, end), Next::End(8));
        assert_eq!(next(Some(bound), "", false, end), Next::End(0));
    }

    #[test]
    fn a_short_bound_keeps_its_proportions() {
        let start = Instant::now();
        let bound = Bound::new(start, Duration::from_secs(2));
        let at = |millis| start + Duration::from_millis(millis);
        assert_eq!(next(Some(bound), "a b", false, at(900)), Next::Send(3));
        assert_eq!(
            next(Some(bound), "a b", false, at(1000)),
            Next::Hold(at(1500))
        );
        assert_eq!(next(Some(bound), "a b", false, at(1500)), Next::End(1));
    }
}
