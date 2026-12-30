//! Team update formatting, reply quoting, size fitting, reminders, and
//! idle-member notices.

use super::{About, Event, Kind, Part, update_alerts};
use vendetta_protocol::{
    prompt_lines::{LINE_BREAKS, TEAM_UPDATE, lines},
    reference,
};

/// The most events one notice lists; the rest are counted.
pub(super) const NOTICE_EVENTS: usize = 40;
/// Characters of a question's or an error's opening a notice quotes, and of
/// the command feed's.
const OPENING_CHARS: usize = 500;
/// Bytes of one finished turn's reply a notice quotes: nearly every report
/// whole.
pub(super) const REPLY_BYTES: usize = 8 * 1024;
/// Bytes of replies one notice quotes in all, the first events first: with
/// its lines and waiting members it stays well under `send_message`'s
/// 64 KiB, and a manager reads it as some 8k tokens at most.
const REPLIES_BYTES: usize = 32 * 1024;
/// The most a notice is: `send_message` takes 64 KiB.
pub(super) const NOTICE_BYTES: usize = 60 * 1024;
/// Members a notice lists as still waiting on the manager; the rest counted.
const WAITING_LISTED: usize = 20;
const TITLE_CHARS: usize = 80;

/// A team update listing members idle with nothing to do.
pub(super) fn idle_notice(
    idle: &[crate::agents::idle_members::Stretch],
    above: impl Into<Reach>,
    now_ms: i64,
) -> (String, Vec<About>) {
    let mut text = format!("{TEAM_UPDATE}\n");
    let mut about = Vec::new();
    let member = |stretch: &crate::agents::idle_members::Stretch| {
        (stretch.member.clone(), stretch.member.clone())
    };
    let from = text.len();
    text.push_str(
        "These members have been idle with nothing to do. Send each its next task; once its \
         work is reported, delete it (`vendetta agent delete KEY`, then remove its worktree) or \
         release it. `vendetta agent ack KEY` leaves it idle without another notice.",
    );
    about.push(About {
        from,
        to: text.len(),
        members: idle.iter().map(member).collect(),
        part: Part::Around,
    });
    for stretch in idle.iter().take(WAITING_LISTED) {
        let chat = reference::link(&reference::conversation_hash(&stretch.member), None);
        let title = Some(line(&stretch.title, TITLE_CHARS))
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "Untitled".into());
        let since = ago(now_ms, stretch.since_ms).replace(" ago", "");
        let from = text.len();
        text.push_str(&format!(
            "\n- \"{title}\" ({}, {}, {}) [chat]({chat}), idle {since}",
            line(&stretch.provider, 20),
            line(&stretch.project, TITLE_CHARS),
            stretch.member,
        ));
        about.push(About {
            from,
            to: text.len(),
            members: vec![member(stretch)],
            part: Part::News,
        });
    }
    if idle.len() > WAITING_LISTED {
        let from = text.len();
        text.push_str(&format!(
            "\n- And {} more; `vendetta agent team` lists your team.",
            idle.len() - WAITING_LISTED
        ));
        about.push(uncounted(from, text.len()));
    }
    text.push_str(footer(above.into()));
    (text, about)
}

/// Of events that are only counted, no member is known here: they stay.
fn uncounted(from: usize, to: usize) -> About {
    About {
        from,
        to,
        members: Vec::new(),
        part: Part::News,
    }
}

/// The line a reminder adds under the team update's first.
const REMINDER_LINE: &str = "Reminder: you have not acted on these members since their team update. \
     Act on each now: answer it, send it its next task, or release or delete it.";

/// A team update reminding a manager of members' events it has not acted on.
pub(super) fn reminder<T>(
    events: &[Event<T>],
    above: impl Into<Reach>,
    now_ms: i64,
) -> (String, Vec<About>) {
    let (text, mut about) = notice(events, &[], above, now_ms);
    let line = format!("\n{REMINDER_LINE}");
    let from = TEAM_UPDATE.len();
    for part in &mut about {
        part.from += line.len();
        part.to += line.len();
    }
    let members = about.iter().flat_map(|part| part.members.clone()).collect();
    about.insert(
        0,
        About {
            from,
            to: from + line.len(),
            members,
            part: Part::Around,
        },
    );
    let mut text = text;
    text.insert_str(from, &line);
    (text, about)
}

/// How long ago `at_ms` was, in words.
fn ago(now_ms: i64, at_ms: i64) -> String {
    let seconds = (now_ms - at_ms).max(0) / 1000;
    match seconds {
        ..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86_400),
    }
}

/// One line of an agent's text, without control characters, at most `limit`.
pub fn line(text: &str, limit: usize) -> String {
    let flat: String = vendetta_protocol::prompt_lines::one_line(text)
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    let mut shown: String = flat.chars().take(limit).collect();
    if flat.chars().count() > limit {
        shown.push('…');
    }
    shown
}

/// The opening of an agent's text as quoted lines, at most `OPENING_CHARS`.
pub fn quoted(text: &str) -> String {
    let text = text.trim();
    let mut opening: String = text
        .chars()
        .filter(|character| LINE_BREAKS.contains(character) || !character.is_control())
        .take(OPENING_CHARS)
        .collect();
    if text.chars().count() > OPENING_CHARS {
        opening.push('…');
    }
    quote_lines(&opening)
}

/// An agent's text as quoted lines, whole while it fits `bytes`, else cut
/// on a character there, saying where the rest is. How many bytes of it went.
fn quoted_whole(text: &str, bytes: usize, member: &str) -> (String, usize) {
    let text: String = text
        .trim()
        .chars()
        .filter(|character| LINE_BREAKS.contains(character) || !character.is_control())
        .collect();
    if text.len() <= bytes {
        return (quote_lines(&text), text.len());
    }
    let mut end = bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut shown = quote_lines(&text[..end]);
    if !shown.is_empty() {
        shown.push('\n');
    }
    shown.push_str(&format!(
        "  > … (cut; `vendetta agent transcript {member}` has it whole)"
    ));
    (shown, end)
}

fn quote_lines(opening: &str) -> String {
    let mut quoted = Vec::new();
    for line in lines(opening).map(str::trim_end) {
        if line.is_empty() && quoted.last().is_none_or(|last: &String| last == "  >") {
            continue;
        }
        quoted.push(format!("  > {line}").trim_end().to_owned());
    }
    quoted.join("\n")
}

/// The end of a host's update that is over the bound.
const CUT: &str = "\n  > … (cut)";

/// The team update `manager` gets of what made host `host` sent it: all of
/// `text` quoted, whatever it says it is, under this worker's own words. The
/// line a host's relay opens with is those words, said once.
pub fn from_host(host: &str, manager: &str, text: &str) -> String {
    let head = format!(
        "{TEAM_UPDATE}\nAll that is quoted next, as the made host \"{}\" sent it:\n",
        line(host, TITLE_CHARS)
    );
    let footer = footer(reach(&crate::agents::teams::current(), manager));
    let text: String = text
        .strip_prefix(TEAM_UPDATE)
        .filter(|rest| rest.starts_with('\n'))
        .unwrap_or(text)
        .chars()
        .filter(|character| LINE_BREAKS.contains(character) || !character.is_control())
        .collect();
    let mut quote = quote_lines(&text);
    let room = NOTICE_BYTES - head.len() - footer.len() - CUT.len();
    if quote.len() > room {
        quote.truncate(quote.floor_char_boundary(room));
        // Not within a line's own quote mark.
        quote.truncate(quote.trim_end().len());
        quote.push_str(CUT);
    }
    format!("{head}{quote}{footer}")
}

/// The line before the members still waiting on a manager. The apps read
/// it (crates/kit/src/team.rs).
pub(super) const WAITING_LINE: &str = "Still waiting on you, idle since you were told:";

/// The prompt that tells a manager what its muted members did, each
/// finished turn's reply whole while the notice's room lasts, and which
/// members it was told of before are idle with news it has not acted on
/// (`waiting`). Their titles and text are quoted as untrusted data.
/// `above`: the manager is a muted member itself, whose flagged reply
/// reaches its own manager.
pub(in crate::agents) fn notice<T>(
    events: &[Event<T>],
    waiting: &[Event<()>],
    above: impl Into<Reach>,
    now_ms: i64,
) -> (String, Vec<About>) {
    let above = above.into();
    // Less room for replies, then fewer events listed, until it fits what
    // `send_message` takes.
    let mut room = REPLIES_BYTES;
    let mut listed = NOTICE_EVENTS;
    loop {
        let (text, about) = notice_with(events, waiting, above, now_ms, room, listed);
        if text.len() <= NOTICE_BYTES || listed == 0 {
            return (text, about);
        }
        if room > 0 {
            room /= 4;
        } else {
            listed /= 2;
        }
    }
}

/// A member at its usage limit, and when it resets, from its detail.
pub fn limited(text: &mut String, detail: &str) {
    text.push_str(" hit its provider's usage limit");
    match detail.split_once(" · resets ") {
        Some((_, at)) => {
            text.push_str(&format!(" and waits until {}.", line(at, TITLE_CHARS)));
        }
        None => text.push('.'),
    }
}

fn notice_with<T>(
    events: &[Event<T>],
    waiting: &[Event<()>],
    above: Reach,
    now_ms: i64,
    mut room: usize,
    listed: usize,
) -> (String, Vec<About>) {
    let mut text = format!("{TEAM_UPDATE}\n");
    let mut about = Vec::new();
    let member = |event: &Event<()>| (event.member.clone(), event.process.clone());
    for event in events.iter().take(listed) {
        let from = text.len();
        text.push_str(&who(event, now_ms));
        match event.kind {
            Kind::Finished => {
                finished(&mut text, event);
                if !event.text.trim().is_empty() {
                    let (quote, used) =
                        quoted_whole(&event.text, room.min(REPLY_BYTES), &event.member);
                    room -= used;
                    text.push('\n');
                    text.push_str(&quote);
                }
            }
            Kind::Question => {
                text.push_str(" asks a question; `vendetta agent question` shows it.");
                if !event.text.trim().is_empty() {
                    text.push('\n');
                    text.push_str(&quoted(&event.text));
                }
            }
            Kind::Approval if vendetta_protocol::history::owner_only(&event.text) => {
                text.push_str(
                    " waits at its harness's sign-in or setup screen, which only the owner can complete.",
                );
            }
            Kind::Approval => {
                text.push_str(" waits on a permission dialog only the owner can answer.");
            }
            Kind::Error => {
                text.push_str(" reported an error.");
                if !event.text.trim().is_empty() {
                    text.push('\n');
                    text.push_str(&quoted(&event.text));
                }
            }
            Kind::Limited => limited(&mut text, &event.text),
            Kind::Exited => exited(&mut text, event),
        }
        let part = match event.kind {
            Kind::Finished if !event.text.trim().is_empty() => Part::Reply {
                anchor: event.anchor.clone(),
                at_ms: event.at_ms,
            },
            Kind::Finished | Kind::Error | Kind::Limited | Kind::Exited => {
                Part::Ended { at_ms: event.at_ms }
            }
            Kind::Question | Kind::Approval => Part::News,
        };
        about.push(About {
            from,
            to: text.len(),
            members: vec![(event.member.clone(), event.process.clone())],
            part,
        });
    }
    if events.len() > listed {
        let from = text.len();
        text.push_str(&format!(
            "\n- And {} more events; `vendetta agent team` lists your team.",
            events.len() - listed
        ));
        about.push(uncounted(from, text.len()));
    }
    let shown = WAITING_LISTED.min(listed);
    if !waiting.is_empty() {
        let from = text.len();
        text.push_str("\n\n");
        text.push_str(WAITING_LINE);
        about.push(About {
            from,
            to: text.len(),
            members: waiting.iter().map(member).collect(),
            part: Part::Told,
        });
        for event in waiting.iter().take(shown) {
            let from = text.len();
            text.push_str(&who(event, now_ms));
            match event.kind {
                Kind::Finished => finished(&mut text, event),
                Kind::Question => {
                    text.push_str(" asks a question; `vendetta agent question` shows it.")
                }
                _ => text.push_str(" reported an error."),
            }
            about.push(About {
                from,
                to: text.len(),
                members: vec![member(event)],
                part: Part::Told,
            });
        }
        if waiting.len() > shown {
            text.push_str(&format!(
                "\n- And {} more events; `vendetta agent team` lists your team.",
                waiting.len() - shown
            ));
        }
    }
    text.push_str(footer(above));
    (text, about)
}

/// Where a manager's reply to a team update goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::agents) enum Reach {
    /// Nobody, unless the manager flags it for the owner.
    Owner,
    /// Nobody, unless flagged: then the managers above the muted manager.
    Managers,
    /// The owner, as any reply does.
    Alerts,
}

impl From<bool> for Reach {
    /// `true`: the manager is a muted member itself.
    fn from(above: bool) -> Self {
        if above { Self::Managers } else { Self::Owner }
    }
}

/// Where `manager`'s reply to the update about to be sent goes.
pub(super) fn reach(teams: &crate::agents::teams::Teams, manager: &str) -> Reach {
    if update_alerts(manager, "") {
        Reach::Alerts
    } else {
        // A muted sub-manager's flagged reply reaches the managers above it.
        (!teams.managers_of(manager).is_empty()
            && crate::agents::mutes::current().contains(manager))
        .into()
    }
}

/// What a team update ends with: who its reply reaches.
fn footer(reach: Reach) -> &'static str {
    match reach {
        Reach::Alerts => FOOTERS[0],
        Reach::Managers => FOOTERS[1],
        Reach::Owner => FOOTERS[2],
    }
}

pub(super) const FOOTERS: [&str; 3] = [
    "\n\nYour reply to this update alerts the owner as any reply does.",
    "\n\nYour reply to this update reaches nobody unless you run `vendetta agent notify` \
     in this turn, which sends it to your managers; do when they must know, grouped and \
     summarized with these links.",
    "\n\nYour reply to this update alerts nobody unless you run `vendetta agent notify` \
     in this turn; do when the owner must know, grouped and summarized with these links.",
];

/// An exit's words: a manager's warns of the members it left.
fn exited<T>(text: &mut String, event: &Event<T>) {
    match event.members_left {
        0 => text.push_str(" exited."),
        members => text.push_str(&format!(
            " exited with {members} {} still in its team: resume it, or release or delete \
             them (`vendetta agent team {}` lists them).",
            if members == 1 { "member" } else { "members" },
            event.member
        )),
    }
}

/// An event's member line, up to what it did: its title, provider, project,
/// key, and how long ago, and its chat's link.
fn who<T>(event: &Event<T>, now_ms: i64) -> String {
    let chat = reference::link(&reference::conversation_hash(&event.member), None);
    let title = Some(line(&event.title, TITLE_CHARS))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Untitled".into());
    format!(
        "\n- \"{title}\" ({}, {}, {}, {}) [chat]({chat})",
        line(&event.provider, 20),
        line(&event.project, TITLE_CHARS),
        event.member,
        ago(now_ms, event.at_ms)
    )
}

/// A finished turn's words: its reply's link, and its change's.
fn finished<T>(text: &mut String, event: &Event<T>) {
    text.push_str(" finished its turn");
    match event.background {
        0 => {}
        1 => text.push_str("; 1 background job still running"),
        jobs => text.push_str(&format!("; {jobs} background jobs still running")),
    }
    match event.superseded {
        0 => {}
        1 => text.push_str(" (after 1 earlier turn ended with work running, untold)"),
        turns => text.push_str(&format!(
            " (after {turns} earlier turns ended with work running, untold)"
        )),
    }
    if event.text.trim().is_empty() {
        text.push('.');
    } else {
        let reply = reference::link(
            &reference::conversation_hash(&event.member),
            Some(&event.anchor),
        );
        text.push_str(&format!(": [reply]({reply})"));
    }
    if let Some((title, link)) = &event.change {
        let title: String = line(title, TITLE_CHARS)
            .chars()
            .filter(|c| !matches!(c, '[' | ']'))
            .collect();
        text.push_str(&format!(" Change: [{title}]({link})"));
    }
}
