//! Teams as every client words them: a member's tag naming its managers,
//! and a team update, the prompt the relay gives a manager about its muted
//! members (`src/relay.rs`, `notice`), as the apps show it: one line per
//! member with its name linking to its chat, the event in plain words, and
//! its reply's link, then the quote; no preamble, provider, project, or
//! conversation key. The manager gets the prompt unchanged.

/// How many characters of a manager's name a member's tag keeps.
pub const NAME_LIMIT: usize = 24;
/// How many managers' names a member's tag shows before counting the rest.
pub const NAMED: usize = 2;

/// `name` in at most `limit` characters, the last of them `…` when cut.
pub fn shortened(name: &str, limit: usize) -> String {
    let name = name.trim();
    if name.chars().count() <= limit || limit == 0 {
        return name.to_owned();
    }
    let mut short: String = name.chars().take(limit - 1).collect();
    short.truncate(short.trim_end().len());
    short.push('…');
    short
}

/// A manager's name as a member's tag shows it: without the status glyphs
/// a terminal title leads with, at most [`NAME_LIMIT`] characters; none
/// when nothing is left.
pub fn manager_name(title: &str) -> Option<String> {
    let name: String = title
        .chars()
        .filter(|ch| !ch.is_control())
        .skip_while(|ch| !ch.is_alphanumeric())
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| shortened(name, NAME_LIMIT))
}

/// What a member's tag reads after its glyph: `also ` where it is drawn
/// beneath another of its managers, the first [`NAMED`] managers' names in
/// at most `limit` characters each, then how many more, as `+2`.
pub fn member_names(names: &[String], also: bool, limit: usize) -> String {
    let shown: Vec<String> = names
        .iter()
        .take(NAMED)
        .map(|name| shortened(name, limit))
        .collect();
    let more = names.len().saturating_sub(NAMED);
    format!(
        "{}{}{}",
        if also { "also " } else { "" },
        shown.join(", "),
        if more > 0 {
            format!(" +{more}")
        } else {
            String::new()
        }
    )
}

/// What a member's tag says aloud: every manager's name in full.
pub fn member_spoken(names: &[String], also: bool) -> String {
    let names = match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!(
        "{} {names}",
        if also {
            "Also managed by"
        } else {
            "Managed by"
        }
    )
}

const LEAD: &str = "Vendetta team update: ";
const CHAT: &str = ") [chat](";
/// The line before the members still waiting on the manager
/// (src/agents/relay.rs `WAITING_LINE`).
const WAITING: &str = "Still waiting on you, idle since you were told:";

/// The update as Markdown for the apps; none when the text is not one.
#[cfg_attr(feature = "ffi", uniffi::export(name = "team_shown"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = teamShown))]
pub fn shown(text: &str) -> Option<String> {
    let (lead, rest) = text.split_once('\n')?;
    if !lead.starts_with(LEAD) {
        return None;
    }
    // What the manager is told to do with it comes after the events.
    let events = rest
        .rsplit_once("\n\nYour reply to this update ")
        .map_or(rest, |(events, _)| events);
    let mut shown: Vec<String> = Vec::new();
    for line in events.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(quote) = line.strip_prefix("  >") {
            let event = shown.last_mut()?;
            event.push_str("\n>");
            event.push_str(quote);
        } else if line == WAITING {
            shown.push(line.to_owned());
        } else if let Some(more) = line.strip_prefix("- And ") {
            let (count, _) = more.split_once(" more events")?;
            shown.push(format!("And {count} more events."));
        } else {
            shown.push(member(line.strip_prefix("- \"")?)?);
        }
    }
    (!shown.is_empty()).then(|| shown.join("\n\n"))
}

/// `TITLE" (provider, project, key) [chat](LINK) EVENT` as one line.
fn member(line: &str) -> Option<String> {
    let chat_at = line.find(CHAT)?;
    let title = &line[..line[..chat_at].rfind("\" (")?];
    let rest = &line[chat_at + CHAT.len()..];
    let (chat, event) = rest.split_once(')')?;
    let event = event.trim();
    let words = if let Some(reply) = event.strip_prefix("finished its turn: [reply](") {
        format!("finished its turn: [reply]({}", reply.trim_end())
    } else if let Some(change) = event.strip_prefix("finished its turn. Change: [") {
        format!("finished its turn. Change: [{}", change.trim_end())
    } else {
        match event {
            "finished its turn." => "finished its turn".into(),
            "waits on a permission dialog only the owner can answer." => "needs approval".into(),
            "reported an error." => "reported an error".into(),
            "exited." => "exited".into(),
            _ if event.starts_with("asks a question") => "asks a question".into(),
            _ => return None,
        }
    };
    // A title's brackets would end the link early.
    let title: String = title
        .chars()
        .map(|c| match c {
            '[' => '(',
            ']' => ')',
            c => c,
        })
        .collect();
    Some(format!("[{title}]({chat}) {words}"))
}

#[cfg(test)]
mod tags {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_member_tag_names_two_managers_then_counts_the_rest() {
        assert_eq!(member_names(&names(&["Lead"]), false, NAME_LIMIT), "Lead");
        assert_eq!(
            member_names(&names(&["Lead", "Docs"]), true, NAME_LIMIT),
            "also Lead, Docs"
        );
        assert_eq!(
            member_names(&names(&["Lead", "Docs", "Ops", "QA"]), false, NAME_LIMIT),
            "Lead, Docs +2"
        );
        assert_eq!(
            member_names(&names(&["A very long manager name indeed"]), false, 10),
            "A very lo…"
        );
        assert_eq!(member_spoken(&names(&["Lead"]), false), "Managed by Lead");
        assert_eq!(
            member_spoken(&names(&["Lead", "Docs", "Ops"]), true),
            "Also managed by Lead, Docs and Ops"
        );
    }

    #[test]
    fn a_managers_name_loses_its_status_glyphs_and_is_shortened() {
        assert_eq!(manager_name("✳ Lead").as_deref(), Some("Lead"));
        assert_eq!(manager_name("⠂ ").as_deref(), None);
        let long = "Refactor the whole payment pipeline today";
        let name = manager_name(long).unwrap();
        assert_eq!(name.chars().count(), NAME_LIMIT);
        assert!(name.ends_with('…'));
        assert_eq!(shortened("Docs lead ", 4), "Doc…");
    }
}
