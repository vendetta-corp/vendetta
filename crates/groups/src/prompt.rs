//! What a turn's prompt carries: the messages it asks, and what else was said since the member last
//! read. Written from the log each time it is sent, for as long as it has not arrived.

use crate::{
    Failed, Host,
    call::Asking,
    group::{AskState, Group, Member, No, OWNER, Turn},
    row::Row,
};
use std::cmp::Reverse;
use vendetta_protocol::group_prompt::{
    self, Entry, From, MAX_ASKED, MAX_PROMPT, MAX_READ, Prompt, ReplyTo, cut_to, quoted_len,
};

/// The most messages a member reads beside what it is asked, and the most bytes of them.
const READS: usize = 20;
const READ_BYTES: usize = 32 * 1024;
/// How far back those are looked for, and how many rows at once.
const BACK: i64 = 500;
const PAGE: i64 = 50;
/// Kept free of a prompt for what its messages don't take: counts, and a longer title.
const SPARE: usize = 4 * 1024;

/// Who is in the group, for a prompt to `no`.
fn head(group: &Group, member: &Member, names: &[(No, String)]) -> Prompt {
    let is_person = |no: No| group.person(no).is_some();
    let named = |people: bool| names.iter().filter(move |(no, _)| is_person(*no) == people);
    let name = |(_, name): &(No, String)| name.clone();
    Prompt {
        harness: member.harness.clone(),
        title: group.title.clone(),
        turn: "0".repeat(16),
        members: named(false).map(name).collect(),
        you: (named(false).position(|(no, _)| *no == member.no)).unwrap_or_default(),
        people: named(true).map(name).collect(),
        ..Prompt::default()
    }
}

/// One message as a prompt carries it.
fn entry(
    host: &mut impl Host,
    group: &Group,
    names: &[(No, String)],
    row: &Row,
    to_you: bool,
) -> Result<Entry, Failed> {
    let from = row.data.from.unwrap_or(OWNER);
    let (text, cut) = cut_to(&row.text.0, if to_you { MAX_ASKED } else { MAX_READ });
    let quoted = match row.data.re {
        Some(re) => host.rows(re - 1, re)?.pop(),
        None => None,
    };
    let line = quoted.as_ref().and_then(|row| {
        let mut lines = row.text.0.lines();
        lines.find(|line| !line.trim().is_empty())
    });
    Ok(Entry {
        from: if from == OWNER {
            From::Owner
        } else {
            let then = names.iter().find(|(no, _)| *no == from);
            let then = then.map(|(_, name)| name.as_str());
            let name = then.or_else(|| group.name_of(from));
            let name = name.unwrap_or_default().to_owned();
            match group.person(from) {
                Some(_) => From::Person(name),
                None => From::Agent(name),
            }
        },
        to_you,
        at: host.time(row.at_ms),
        reply_to: line.map(|line| ReplyTo::Line(line.to_owned())),
        attached: row.data.files,
        files: Vec::new(),
        cut: cut || row.data.cut,
        text,
    })
}

/// The bytes `entry` takes of a prompt that starts so.
fn takes(head: &Prompt, entry: &Entry) -> usize {
    let mut one = head.clone();
    let empty = group_prompt::write(&one).len();
    one.entries.push(entry.clone());
    group_prompt::write(&one).len() - empty
}

/// A message's row, unless it is a notice.
fn is_said(row: &Row) -> bool {
    row.data.what.is_none() && row.data.from.is_some()
}

/// What a turn of a member would ask now.
pub(crate) struct Chosen {
    /// The rows it asks, in order.
    pub rows: Vec<i64>,
    /// Rows that ask it and are gone.
    pub lost: Vec<i64>,
}

/// Of all that waits for `member` or is in its turn `made`, which was not given yet, what goes into
/// one prompt: the owner's first, then the oldest, as many as fit.
pub(crate) fn choose(
    host: &mut impl Host,
    group: &Group,
    member: &Member,
    names: &[(No, String)],
    made: Option<&Turn>,
) -> Result<Chosen, Failed> {
    let of_made = |turn: &Option<String>| made.is_some_and(|made| turn.as_ref() == Some(&made.id));
    let mut asks: Vec<_> = (group.asks.iter())
        .filter(|ask| ask.member == member.no && !ask.dropped)
        .filter(|ask| match ask.state {
            AskState::Waiting => true,
            AskState::InTurn => of_made(&ask.turn),
            AskState::Held | AskState::Cancelled(_) => false,
        })
        .collect();
    asks.sort_by_key(|ask| (ask.from != OWNER, ask.row));
    let head = head(group, member, names);
    let mut room = (MAX_PROMPT - SPARE).saturating_sub(group_prompt::write(&head).len());
    let mut chosen = Chosen {
        rows: Vec::new(),
        lost: Vec::new(),
    };
    for ask in asks {
        let Some(row) = host.rows(ask.row - 1, ask.row)?.pop() else {
            chosen.lost.push(ask.row);
            continue;
        };
        let takes = takes(&head, &entry(host, group, names, &row, true)?);
        if takes > room && !chosen.rows.is_empty() {
            break;
        }
        room = room.saturating_sub(takes);
        chosen.rows.push(ask.row);
    }
    chosen.rows.sort_unstable();
    Ok(chosen)
}

/// The prompt of `turn`, but for where its files are.
pub(crate) fn write(
    host: &mut impl Host,
    group: &Group,
    member: &Member,
    turn: &Turn,
) -> Result<Asking, Failed> {
    let mut prompt = Prompt {
        turn: turn.id.clone(),
        ..head(group, member, &turn.names)
    };
    let mut room = (MAX_PROMPT - SPARE).saturating_sub(group_prompt::write(&prompt).len());
    // With their rows, to be put in order.
    let mut entries: Vec<(i64, Option<i64>, Entry)> = Vec::new();
    for ask in group.asks_in(&turn.id) {
        let Some(row) = host.rows(ask.row - 1, ask.row)?.pop() else {
            prompt.unreadable += 1;
            continue;
        };
        let entry = entry(host, group, &turn.names, &row, true)?;
        room = room.saturating_sub(takes(&prompt, &entry));
        entries.push((row.n, row.data.re, entry));
    }
    // Asked in this one, or still to be asked in a later one.
    let comes = |row: i64| {
        let ask = group.ask(row, member.no);
        ask.is_some_and(|ask| match ask.state {
            AskState::InTurn => ask.turn.as_ref() == Some(&turn.id),
            state => state == AskState::Waiting,
        })
    };
    let unread = |row: &Row| {
        let own = row.data.from == Some(member.no) && row.n > member.cleared_n;
        is_said(row) && !own && !comes(row.n)
    };
    let (mut reads, mut bytes) = (Some(READS), READ_BYTES);
    let back = member.read_n.max(turn.upto - BACK);
    let mut upto = turn.upto;
    while upto > back {
        let after = back.max(upto - PAGE);
        let mut rows = host.rows(after, upto)?;
        upto = after;
        rows.sort_by_key(|row| Reverse(row.n));
        for row in rows.iter().filter(|row| unread(row)) {
            // Once one doesn't fit, none before it is told either.
            if let Some(left) = reads.filter(|left| *left > 0) {
                let entry = entry(host, group, &turn.names, row, false)?;
                let (size, takes) = (quoted_len(&entry.text), takes(&prompt, &entry));
                if size <= bytes && takes <= room {
                    (reads, bytes, room) = (Some(left - 1), bytes - size, room - takes);
                    entries.push((row.n, row.data.re, entry));
                    continue;
                }
                reads = None;
            }
            prompt.left_out += 1;
        }
    }
    // Further back each row counts as a message.
    prompt.left_out += usize::try_from(back - member.read_n).unwrap_or_default();
    entries.sort_by_key(|(row, ..)| *row);
    let places: Vec<i64> = entries.iter().map(|(row, ..)| *row).collect();
    let mut files = Vec::new();
    for (row, re, mut entry) in entries {
        if let Some(at) = re.and_then(|re| places.iter().position(|row| *row == re)) {
            entry.reply_to = Some(ReplyTo::Entry(at));
        }
        if entry.to_you && entry.attached > 0 {
            files.push((prompt.entries.len(), row));
        }
        prompt.entries.push(entry);
    }
    Ok(Asking { prompt, files })
}
