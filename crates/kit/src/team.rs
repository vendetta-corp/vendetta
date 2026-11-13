//! A team update, the prompt the relay gives a manager about its muted
//! members (`src/relay.rs`, `notice`), as the apps show it: one line per
//! member with its name linking to its chat, the event in plain words, and
//! its reply's link, then the quote; no preamble, provider, project, or
//! conversation key. The manager gets the prompt unchanged.

const LEAD: &str = "Muxscope team update: ";
const CHAT: &str = ") [chat](";

/// The update as Markdown for the apps; none when the text is not one.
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
