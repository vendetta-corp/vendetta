//! The menu @ opens: a bar of projects over the chats of the one chosen, the
//! busy ones first, the older and ended ones behind one row, and what is typed
//! narrowing them by title, project, computer, manager and harness.
use crate::fold::fold;
use crate::models::AgentState;
use serde::{Deserialize, Serialize};

/// The bar's chip for every project.
pub const ALL: &str = "";
/// The bar's chip for the owner's open tasks.
pub const TASKS: &str = "tasks";
/// The project of a chat in none, as the list's section for them is called.
const UNGROUPED: &str = "ungrouped";
/// An idle chat stands with the recent ones for three days.
const RECENT_MS: i64 = 3 * 24 * 60 * 60 * 1000;

/// A chat @ can name.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MentionChat {
    pub topic: String,
    pub title: String,
    /// Its project's group; none for a chat in no project.
    pub project: Option<String>,
    pub project_title: String,
    /// Where it runs (`place::full`), empty when unnamed.
    pub computer: String,
    /// Its manager's name, empty without one.
    pub manager: String,
    /// Its harness as it is called.
    pub harness: String,
    /// The state's wire name.
    pub state: String,
    /// When it was last active.
    pub active_ms: i64,
}

/// An open task @ can name.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MentionTask {
    pub title: String,
    pub project: String,
}

/// What the menu is made from.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MentionMenuInput {
    /// The chat list's section IDs: the bar's order after the open chat's project.
    pub sections: Vec<String>,
    pub chats: Vec<MentionChat>,
    pub tasks: Vec<MentionTask>,
    /// What stands first whatever is chosen, by name: a shared chat's people,
    /// then the message's photos.
    pub first: Vec<String>,
    /// The chat written in, which is not listed.
    pub open: Option<String>,
    /// The chip the owner chose; none is where the menu starts.
    pub chosen: Option<String>,
    pub term: String,
    /// The older and ended chats are shown.
    pub older: bool,
    pub now_ms: i64,
}

/// A chip of the bar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MentionProject {
    pub id: String,
    pub title: String,
}

/// A row of the menu, by its place in what the menu was made from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum MentionRow {
    First {
        index: u32,
    },
    Chat {
        index: u32,
    },
    Task {
        index: u32,
    },
    /// So many older and ended chats: opens them in place.
    Older {
        count: u32,
    },
    /// So many matches outside the chosen project: chooses All.
    Elsewhere {
        count: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MentionMenu {
    /// The bar: All, the open chat's project, then the rest in the list's order.
    pub projects: Vec<MentionProject>,
    pub chosen: String,
    pub rows: Vec<MentionRow>,
    /// The @ is followed by a sentence that names nothing: no menu shows.
    pub over: bool,
}

/// How near the top a chat stands: at work or waiting for the owner, used
/// lately, idle for long, ended.
fn tier(chat: &MentionChat, now_ms: i64) -> u8 {
    match AgentState::parse(&chat.state) {
        AgentState::Approval
        | AgentState::Question
        | AgentState::Running
        | AgentState::Starting
        | AgentState::TeamWorking => 0,
        AgentState::Exited => 3,
        _ if now_ms - chat.active_ms < RECENT_MS => 1,
        _ => 2,
    }
}

fn project(chat: &MentionChat) -> &str {
    chat.project.as_deref().unwrap_or(UNGROUPED)
}

/// The words of what is typed, as a search compares them.
fn words(term: &str) -> Vec<String> {
    term.split_whitespace()
        .map(fold)
        .filter(|word| !word.is_empty())
        .collect()
}

/// Whether every word is in one of the fields.
fn matches(words: &[String], fields: &[&str]) -> bool {
    if words.is_empty() {
        return true;
    }
    let fields: Vec<String> = fields.iter().map(|field| fold(field)).collect();
    words
        .iter()
        .all(|word| fields.iter().any(|field| field.contains(word)))
}

/// The bar: every project with a chat to name has its chip.
fn bar(input: &MentionMenuInput, chats: &[&MentionChat], own: Option<&str>) -> Vec<MentionProject> {
    let sections = input.sections.iter().map(String::as_str);
    let unlisted = chats.iter().map(|chat| project(chat));
    let mut chips = vec![MentionProject {
        id: ALL.into(),
        title: "All".into(),
    }];
    for id in own.into_iter().chain(sections).chain(unlisted) {
        if chips.iter().any(|chip| chip.id == id) {
            continue;
        }
        if let Some(chat) = chats.iter().find(|chat| project(chat) == id) {
            chips.push(MentionProject {
                id: id.into(),
                title: chat.project_title.clone(),
            });
        }
    }
    if !input.tasks.is_empty() {
        chips.push(MentionProject {
            id: TASKS.into(),
            title: "Tasks".into(),
        });
    }
    chips
}

/// The menu as it shows now. No row is ever left out unsaid: what does not
/// show is counted by a row that opens it.
#[cfg_attr(feature = "ffi", uniffi::export(name = "mention_menu"))]
pub fn menu(input: &MentionMenuInput) -> MentionMenu {
    let open = input.open.as_deref();
    let own = input
        .chats
        .iter()
        .find(|chat| open == Some(chat.topic.as_str()))
        .and_then(|chat| chat.project.as_deref());
    let others: Vec<&MentionChat> = input
        .chats
        .iter()
        .filter(|chat| open != Some(chat.topic.as_str()))
        .collect();
    let projects = bar(input, &others, own);
    let has = |id: &str| projects.iter().any(|chip| chip.id == id);
    let chosen = input
        .chosen
        .as_deref()
        .filter(|id| has(id))
        .or(own.filter(|id| has(id)))
        .unwrap_or(ALL)
        .to_owned();

    let words = words(&input.term);
    let typed = !words.is_empty();
    let mut chats: Vec<(u8, i64, u32, &MentionChat)> = input
        .chats
        .iter()
        .enumerate()
        .filter(|(_, chat)| open != Some(chat.topic.as_str()))
        .filter(|(_, chat)| {
            let fields = [
                chat.title.as_str(),
                &chat.project_title,
                &chat.computer,
                &chat.manager,
                &chat.harness,
            ];
            matches(&words, &fields)
        })
        // By the minute: two chats at work don't trade places with every word they say.
        .map(|(index, chat)| {
            let minute = chat.active_ms.div_euclid(60_000);
            (tier(chat, input.now_ms), -minute, index as u32, chat)
        })
        .collect();
    chats.sort_by(|a, b| {
        (a.0, a.1, &a.3.title, &a.3.topic).cmp(&(b.0, b.1, &b.3.title, &b.3.topic))
    });
    let tasks: Vec<u32> = (0..)
        .zip(&input.tasks)
        .filter(|(_, task)| matches(&words, &[&task.title, &task.project]))
        .map(|(index, _)| index)
        .collect();
    let found = chats.len() + tasks.len();

    let mut rows: Vec<MentionRow> = (0..)
        .zip(&input.first)
        .filter(|(_, name)| matches(&words, &[name]))
        .map(|(index, _)| MentionRow::First { index })
        .collect();
    let first = rows.len();
    let mut older = 0;
    for &(tier, _, index, chat) in &chats {
        if chosen != ALL && project(chat) != chosen {
            continue;
        }
        if typed || input.older || tier < 2 {
            rows.push(MentionRow::Chat { index });
        } else {
            older += 1;
        }
    }
    if older > 0 {
        rows.push(MentionRow::Older { count: older });
    }
    if chosen == ALL || chosen == TASKS {
        rows.extend(tasks.iter().map(|&index| MentionRow::Task { index }));
    }
    if typed && found > rows.len() - first {
        let count = (found - (rows.len() - first)) as u32;
        rows.push(MentionRow::Elsewhere { count });
    }
    let over = rows.is_empty() && input.term.contains(char::is_whitespace);
    MentionMenu {
        projects,
        chosen,
        rows,
        over,
    }
}

/// Where a row's text has the typed words, as UTF-16 starts and ends in turn.
#[cfg_attr(feature = "ffi", uniffi::export(name = "mention_marks"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = mentionMarks))]
pub fn marks(text: &str, term: &str) -> Vec<u32> {
    let words = words(term);
    if words.is_empty() {
        return Vec::new();
    }
    // The folded text, and for each byte of it the character it came from.
    let (mut folded, mut from, mut at) = (String::new(), Vec::new(), 0);
    for c in text.chars() {
        let end = at + c.len_utf16() as u32;
        folded.push_str(&fold(c.encode_utf8(&mut [0; 4])));
        from.resize(folded.len(), (at, end));
        at = end;
    }
    let mut found: Vec<(u32, u32)> = words
        .iter()
        .flat_map(|word| folded.match_indices(word.as_str()))
        .map(|(start, word)| (from[start].0, from[start + word.len() - 1].1))
        .collect();
    found.sort_unstable();
    let mut marks: Vec<u32> = Vec::new();
    for (start, end) in found {
        match marks.last_mut() {
            Some(last) if start <= *last => *last = end.max(*last),
            _ => marks.extend([start, end]),
        }
    }
    marks
}
