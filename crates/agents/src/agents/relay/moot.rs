//! What each part of a team update is about. One that waits for its manager takes the updates after
//! it, and leaves out what is over by the time it goes: what a member no longer in the team
//! asked, and a reply its manager read meanwhile.

use super::SAME_EVENT_MS;
use super::notice::{FOOTERS, NOTICE_BYTES};
use serde::{Deserialize, Serialize};
use vendetta_protocol::prompt_lines::TEAM_UPDATE;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// A finished turn's reply, by its anchor, and when the turn ended.
    Reply { anchor: String, at_ms: i64 },
    /// A turn that ended without one, by an error or a usage limit too, or an exit, and when: its
    /// manager goes on waiting for the member until it hears of it.
    Ended { at_ms: i64 },
    /// What only a member still there is waiting with: a question, an approval, that it is idle.
    News,
    /// The heading of those.
    Around,
    /// A member that still waits since it was told of before, and the heading of these.
    Told,
}

impl Part {
    fn is_news(&self) -> bool {
        matches!(self, Self::Reply { .. } | Self::Ended { .. } | Self::News)
    }
}

/// One part of an update's text, by its bytes there, and the members it is about: the conversation
/// and the process of each. One about no member always stays.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct About {
    pub from: usize,
    pub to: usize,
    pub members: Vec<(String, String)>,
    pub part: Part,
}

/// What is left of an update as it is about to go.
#[derive(Debug, PartialEq, Eq)]
pub enum Left {
    All,
    Some(String, Vec<About>),
    Nothing,
}

/// The update `later` added to the end of `text`; none when both are too long for one message.
pub fn joined(
    (text, about): (&str, &[About]),
    (later, its): (&str, &[About]),
) -> Option<(String, Vec<About>)> {
    // Who still waits is said once, by the last, and only of those with no news here.
    let (text, about) = cut(text, about, |part| part.part != Part::Told)?;
    let news = |member: &(String, String)| {
        let news = about.iter().filter(|part| part.part.is_news());
        news.flat_map(|part| &part.members)
            .any(|other| other.0 == member.0)
    };
    let (later, its) = cut(later, its, |part| {
        part.part != Part::Told || !part.members.iter().all(news)
    })?;
    // Where the reply goes is said once too, at the end.
    let text = FOOTERS
        .iter()
        .find_map(|footer| text.strip_suffix(footer))
        .unwrap_or(&text);
    let news = later.strip_prefix(TEAM_UPDATE)?;
    let mut joined = format!("{text}\n");
    let start = joined.len();
    joined.push_str(news);
    if joined.len() > NOTICE_BYTES {
        return None;
    }
    let mut about = about;
    about.extend(its.iter().map(|part| About {
        from: part.from - TEAM_UPDATE.len() + start,
        to: part.to - TEAM_UPDATE.len() + start,
        ..part.clone()
    }));
    Some((joined, about))
}

/// What of an update that waited is still to be told to `manager`: all of it while the teams can't
/// be read, or this worker may have an old copy of them.
pub fn left(manager: &str, text: &str, about: &[About]) -> Left {
    use crate::agents::{shared, teams};
    if teams::checked().is_err() || !shared::is_current(shared::TEAMS) {
        return Left::All;
    }
    let teams = teams::current();
    left_by(text, about, |(member, process), part| {
        let read = |anchor: &str, at_ms| {
            [member, process]
                .iter()
                .any(|key| super::already_read(manager, key, anchor, at_ms))
        };
        match part {
            // Unread, it is told also when its member is gone: nobody else tells it.
            Part::Reply { anchor, at_ms } => !read(anchor, *at_ms) && !read(LET_GO, *at_ms),
            Part::Ended { at_ms } => !read(LET_GO, *at_ms),
            Part::News | Part::Around | Part::Told => {
                teams.manages(manager, member) || teams.manages(manager, process)
            }
        }
    })
}

/// What of an update no other told: a worker that ended before it noted what its managers were told
/// has the next one tell them again. `told` are the updates a manager has or is to get. A reminder
/// repeats what it does on purpose.
pub(in crate::agents) fn untold(text: &str, about: &[About], told: &[Vec<About>]) -> Left {
    if about.iter().any(|part| part.part == Part::Around) {
        return Left::All;
    }
    let told: Vec<&About> = told.iter().flatten().collect();
    left_by(text, about, |(member, _), part| {
        let Part::Reply { anchor, at_ms } = part else {
            return true;
        };
        anchor.is_empty()
            || !told.iter().any(|other| {
                // The same words again are another turn's.
                matches!(&other.part, Part::Reply { anchor: its, at_ms: told }
                    if its == anchor && told.abs_diff(*at_ms) < SAME_EVENT_MS)
                    && other.members.iter().any(|its| its.0 == *member)
            })
    })
}

fn left_by(text: &str, about: &[About], stands: impl Fn(&(String, String), &Part) -> bool) -> Left {
    let stays = |part: &About| {
        part.members.is_empty() || part.members.iter().any(|member| stands(member, &part.part))
    };
    if about.iter().all(stays) {
        return Left::All;
    }
    let news = |part: &About| part.part.is_news() && stays(part);
    if !about.iter().any(news) {
        return Left::Nothing;
    }
    cut(text, about, stays).map_or(Left::All, |(text, about)| Left::Some(text, about))
}

/// `text` with only the parts that stay; none when they are not its own.
fn cut(
    text: &str,
    about: &[About],
    stays: impl Fn(&About) -> bool,
) -> Option<(String, Vec<About>)> {
    let (mut shown, mut parts, mut at) = (String::new(), Vec::new(), 0);
    for part in about {
        shown.push_str(text.get(at..part.from)?);
        let words = text.get(part.from..part.to)?;
        at = part.to;
        if stays(part) {
            let from = shown.len();
            shown.push_str(words);
            parts.push(About {
                from,
                to: shown.len(),
                ..part.clone()
            });
        }
    }
    shown.push_str(text.get(at..)?);
    Some((shown, parts))
}

/// In place of an anchor: all a member ever said.
const LET_GO: &str = "*";

/// `manager` deleted or released these members itself: it is done with what they said.
pub fn let_go(manager: &str, members: &[String]) {
    for member in members {
        super::read(manager, member, [LET_GO.to_owned()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(lines: &[(&str, Part)]) -> (String, Vec<About>) {
        let mut text = format!("{TEAM_UPDATE}\n");
        let mut about = Vec::new();
        for (member, part) in lines {
            let from = text.len();
            text.push_str(&format!("\n- {member}"));
            about.push(About {
                from,
                to: text.len(),
                members: vec![((*member).into(), format!("p-{member}"))],
                part: part.clone(),
            });
        }
        text.push_str(FOOTERS[0]);
        (text, about)
    }

    #[test]
    fn updates_that_wait_are_one_and_only_what_stands_is_left() {
        let (one, about) = update(&[("a", Part::News), ("b", Part::News)]);
        let (two, its) = update(&[("c", Part::News)]);
        let (text, about) = joined((&one, &about), (&two, &its)).unwrap();
        assert_eq!(text.matches(TEAM_UPDATE).count(), 1, "{text}");
        assert_eq!(text.matches(FOOTERS[0]).count(), 1, "{text}");
        for (part, words) in about.iter().zip(["\n- a", "\n- b", "\n- c"]) {
            assert_eq!(&text[part.from..part.to], words);
        }
        let Left::Some(text, about) = left_by(&text, &about, |(member, _), _| member != "b") else {
            panic!("b is left out");
        };
        assert!(text.contains("- a") && text.contains("- c") && !text.contains("- b"));
        for (part, words) in about.iter().zip(["\n- a", "\n- c"]) {
            assert_eq!(&text[part.from..part.to], words);
        }
        // Cut once more, from where it was cut.
        let left = left_by(&text, &about, |(member, _), _| member != "a");
        assert!(matches!(left, Left::Some(text, _) if !text.contains("- a")));
        assert_eq!(left_by(&text, &about, |_, _| true), Left::All);
        assert_eq!(left_by(&text, &about, |_, _| false), Left::Nothing);
    }

    #[test]
    fn what_stands_around_the_news_goes_with_it() {
        let (text, about) = update(&[("a", Part::News), ("told before", Part::Told)]);
        let left = left_by(&text, &about, |(member, _), _| member != "a");
        assert_eq!(left, Left::Nothing);
        // One that says nothing of its parts is never cut.
        assert_eq!(left_by(&text, &[], |_, _| false), Left::All);
    }

    #[test]
    fn who_still_waits_is_said_once_and_not_of_one_with_news() {
        let told = |member: &str| (member.to_owned(), Part::Told);
        let of = |parts: &[(String, Part)]| {
            let parts: Vec<_> = parts
                .iter()
                .map(|(member, part)| (member.as_str(), part.clone()))
                .collect();
            update(&parts)
        };
        let (one, about) = of(&[("a".into(), Part::News), told("old")]);
        let (two, its) = of(&[("b".into(), Part::News), told("a"), told("old")]);
        let (text, about) = joined((&one, &about), (&two, &its)).unwrap();
        for member in ["a", "b", "old"] {
            assert_eq!(text.matches(&format!("- {member}")).count(), 1, "{text}");
        }
        assert_eq!(about.len(), 3);
    }

    #[test]
    fn a_reply_told_before_is_not_told_again() {
        let reply = |anchor: &str| Part::Reply {
            anchor: anchor.into(),
            at_ms: 1,
        };
        let (_, before) = update(&[("a", reply("1"))]);
        let (text, about) = update(&[("a", reply("1")), ("a", reply("2")), ("b", reply("1"))]);
        let Left::Some(_, left) = untold(&text, &about, std::slice::from_ref(&before)) else {
            panic!("one was told before");
        };
        assert_eq!(left.len(), 2);
        let (text, about) = update(&[("a", reply("1"))]);
        assert_eq!(
            untold(&text, &about, std::slice::from_ref(&before)),
            Left::Nothing
        );
        let (text, about) = update(&[("a", Part::Around), ("a", reply("1"))]);
        assert_eq!(untold(&text, &about, &[before]), Left::All);
    }

    #[test]
    fn the_same_words_of_a_later_turn_are_told_too() {
        let done = |at_ms| Part::Reply {
            anchor: "done".into(),
            at_ms,
        };
        let (_, before) = update(&[("a", done(10_000))]);
        for (at_ms, left) in [(10_500, Left::Nothing), (60_000, Left::All)] {
            let (text, about) = update(&[("a", done(at_ms))]);
            assert_eq!(untold(&text, &about, std::slice::from_ref(&before)), left);
        }
    }

    #[test]
    fn one_too_long_for_a_message_stays_two() {
        let long = format!("{TEAM_UPDATE}\n{}", "x".repeat(NOTICE_BYTES / 2));
        assert!(joined((&long, &[]), (&long, &[])).is_none());
    }
}
