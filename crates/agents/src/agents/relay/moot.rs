//! What each part of a team update is about. One that waits for its manager takes the updates after
//! it, and leaves out what is over by the time it goes: the news of a member that is no longer in
//! the team, and a reply its manager read meanwhile.

use super::notice::{FOOTERS, NOTICE_BYTES};
use serde::{Deserialize, Serialize};
use vendetta_protocol::prompt_lines::TEAM_UPDATE;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// A finished turn's reply, by its anchor, and when the turn ended.
    Reply { anchor: String, at_ms: i64 },
    /// Anything else that happened to a member.
    News,
    /// What only stands around those: a heading, or members told of before.
    Around,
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
    // Where the reply goes is said once, at the end.
    let text = FOOTERS
        .iter()
        .find_map(|footer| text.strip_suffix(footer))
        .unwrap_or(text);
    let news = later.strip_prefix(TEAM_UPDATE)?;
    let mut joined = format!("{text}\n");
    let start = joined.len();
    joined.push_str(news);
    if joined.len() > NOTICE_BYTES {
        return None;
    }
    let mut about = about.to_vec();
    about.extend(its.iter().map(|part| About {
        from: part.from - TEAM_UPDATE.len() + start,
        to: part.to - TEAM_UPDATE.len() + start,
        ..part.clone()
    }));
    Some((joined, about))
}

/// What of an update that waited is still to be told to `manager`.
pub fn left(manager: &str, text: &str, about: &[About]) -> Left {
    let teams = crate::agents::teams::current();
    left_by(text, about, |(member, process), part| {
        let read = |anchor: &str, at_ms| {
            [member, process]
                .iter()
                .any(|key| super::already_read(manager, key, anchor, at_ms))
        };
        match part {
            // Unread, it is told also when its member is gone: nobody else tells it.
            Part::Reply { anchor, at_ms } => !read(anchor, *at_ms) && !read(LET_GO, *at_ms),
            Part::News | Part::Around => {
                teams.manages(manager, member) || teams.manages(manager, process)
            }
        }
    })
}

fn left_by(text: &str, about: &[About], stands: impl Fn(&(String, String), &Part) -> bool) -> Left {
    let stays = |part: &&About| {
        part.members.is_empty() || part.members.iter().any(|member| stands(member, &part.part))
    };
    let kept: Vec<&About> = about.iter().filter(stays).collect();
    if kept.len() == about.len() {
        return Left::All;
    }
    if kept.iter().all(|part| part.part == Part::Around) {
        return Left::Nothing;
    }
    let (mut shown, mut parts, mut at) = (String::new(), Vec::new(), 0);
    for part in about {
        let (Some(before), Some(words)) = (text.get(at..part.from), text.get(part.from..part.to))
        else {
            return Left::All;
        };
        shown.push_str(before);
        at = part.to;
        if stays(&part) {
            let from = shown.len();
            shown.push_str(words);
            parts.push(About {
                from,
                to: shown.len(),
                ..part.clone()
            });
        }
    }
    shown.push_str(&text[at..]);
    Left::Some(shown, parts)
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
        let (text, about) = update(&[("a", Part::News), ("told before", Part::Around)]);
        let left = left_by(&text, &about, |(member, _), _| member != "a");
        assert_eq!(left, Left::Nothing);
        // One that says nothing of its parts is never cut.
        assert_eq!(left_by(&text, &[], |_, _| false), Left::All);
    }

    #[test]
    fn one_too_long_for_a_message_stays_two() {
        let long = format!("{TEAM_UPDATE}\n{}", "x".repeat(NOTICE_BYTES / 2));
        assert!(joined((&long, &[]), (&long, &[])).is_none());
    }
}
