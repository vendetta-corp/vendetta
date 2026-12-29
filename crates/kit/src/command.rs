//! Command mode as both apps run it: the words that always work, matched
//! on the device from a whole short utterance; a Master reply's agent lines,
//! shown as rows and skipped by speech; and the priority cards the command
//! feed covers, with what is said of each. The line's own state is
//! `command_line.rs`. Cases: `fixtures/kit/command.json`.
use crate::chat_row::{self, Call, uncapitalized};
use crate::models::{AgentState, Message, Sender, Topic};
use serde::Serialize;
use std::collections::BTreeMap;

// MARK: Words

/// A word that always works.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum CommandWord {
    Mute,
    Unmute,
    Repeat,
    Stop,
    End,
    Cancel,
    Allow,
    Deny,
}

/// A word, and for allow and deny the rest of what was said: the agent it names, if any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct HeardWord {
    pub word: CommandWord,
    pub rest: String,
}

/// Each word and what else may be said for it.
const FORMS: [(CommandWord, &[&str]); 8] = [
    (
        CommandWord::Unmute,
        &["unmute", "un mute", "unmute yourself", "unmute please"],
    ),
    (
        CommandWord::Mute,
        &["mute", "mute it", "mute please", "be quiet", "quiet"],
    ),
    (
        CommandWord::Repeat,
        &[
            "repeat",
            "repeat that",
            "say again",
            "say that again",
            "again",
            "come again",
        ],
    ),
    (
        CommandWord::Stop,
        &[
            "stop",
            "stop it",
            "stop that",
            "stop talking",
            "stop please",
            "skip",
        ],
    ),
    (
        CommandWord::End,
        &[
            "end",
            "end it",
            "end command mode",
            "hang up",
            "goodbye",
            "bye",
        ],
    ),
    (
        CommandWord::Cancel,
        &[
            "cancel",
            "cancel that",
            "cancel it",
            "don't",
            "do not",
            "wait",
            "no wait",
            "never mind",
            "nevermind",
        ],
    ),
    (
        CommandWord::Allow,
        &[
            "allow",
            "allow it",
            "allow once",
            "approve",
            "approve it",
            "yes allow",
            "allowed",
        ],
    ),
    (
        CommandWord::Deny,
        &["deny", "deny it", "refuse", "reject", "denied"],
    ),
];

/// The longest utterance a word may be, in words: longer ones are prompts for the Master.
pub const WORD_LIMIT: usize = 6;

/// What was said, lower case, without punctuation or fillers at its edges.
/// A filler goes only beside other words: "please" alone stays.
pub fn normalize(text: &str) -> String {
    let said: String = text
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '’' => '\'',
            c if c.is_alphanumeric() || c == '\'' => c,
            _ => ' ',
        })
        .collect();
    let mut words: Vec<&str> = said.split_whitespace().collect();
    const LEADING: [&str; 7] = ["ok", "okay", "um", "uh", "hey", "please", "so"];
    while words.len() > 1 && LEADING.contains(&words[0]) {
        words.remove(0);
    }
    loop {
        let n = words.len();
        if n > 1 && ["please", "thanks", "now"].contains(&words[n - 1]) {
            words.pop();
        } else if n > 2 && words[n - 2..] == ["thank", "you"] {
            words.truncate(n - 2);
        } else {
            break;
        }
    }
    words.join(" ")
}

/// A word that always works, when the whole utterance is one: "mute",
/// "stop please", "allow release notes". Anything else, "what's new"
/// included, is for the Master.
pub fn heard(text: &str) -> Option<HeardWord> {
    let said = normalize(text);
    let words: Vec<&str> = said.split(' ').collect();
    if said.is_empty() || words.len() > WORD_LIMIT {
        return None;
    }
    if let Some((word, _)) = FORMS
        .iter()
        .find(|(_, forms)| forms.contains(&said.as_str()))
    {
        return Some(HeardWord {
            word: *word,
            rest: String::new(),
        });
    }
    // "allow release notes", "deny for deploy staging": the agent named after the word.
    let verb = words[0];
    if !["allow", "approve", "deny", "refuse", "reject"].contains(&verb) || words.len() < 2 {
        return None;
    }
    let mut rest = &words[1..];
    if rest[0] == "it" && rest.len() > 1 {
        rest = &rest[1..];
    }
    if (rest[0] == "for" || rest[0] == "to") && rest.len() > 1 {
        rest = &rest[1..];
    }
    Some(HeardWord {
        word: if verb == "allow" || verb == "approve" {
            CommandWord::Allow
        } else {
            CommandWord::Deny
        },
        rest: rest.join(" "),
    })
}

// MARK: Agent lines

/// One agent line of a Master reply: as written, its link's own text if
/// labelled, and the conversation it names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct AgentLine {
    pub text: String,
    pub label: Option<String>,
    pub hash: String,
}

const CONVERSATION: &str = "vendetta://conversation/";

/// `vendetta://conversation/HASH` in any case: the hash, lowercased.
fn address(text: &str) -> Option<String> {
    let prefix = text.get(..CONVERSATION.len())?;
    let hash = &text[CONVERSATION.len()..];
    (prefix.eq_ignore_ascii_case(CONVERSATION)
        && hash.len() == 32
        && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| hash.to_ascii_lowercase())
}

/// `[label](vendetta://conversation/HASH)`: its label and hash.
fn labelled(text: &str) -> Option<(&str, String)> {
    let inner = text.strip_prefix('[')?.strip_suffix(')')?;
    let (label, link) = inner.split_once("](")?;
    if label.is_empty() || label.contains([']', '\n']) {
        return None;
    }
    Some((label, address(link)?))
}

/// The conversation a paragraph or list item names when its whole content
/// is one link to it, with no reply anchor.
pub fn agent_line(text: &str) -> Option<String> {
    let line = text.trim();
    address(line).or_else(|| labelled(line).map(|(_, hash)| hash))
}

/// An agent line's own link text, when it is `[text](vendetta://conversation/…)`.
pub fn agent_line_label(text: &str) -> Option<String> {
    labelled(text.trim())
        .map(|(label, _)| label.trim().to_owned())
        .filter(|label| !label.is_empty())
}

/// A list item's marker and its checkbox: `- `, `2. `, `* [x] `; its length.
fn item_marker(row: &str) -> Option<usize> {
    let digits = row.bytes().take_while(u8::is_ascii_digit).count();
    let after = if digits > 0 {
        row[digits..].strip_prefix(['.', ')'])?
    } else {
        row.strip_prefix(['-', '*', '+'])?
    };
    let body = after.trim_start();
    if body.len() == after.len() {
        return None;
    }
    let body = match body.as_bytes() {
        [b'[', b' ' | b'x' | b'X', b']', rest @ ..]
            if rest.first().is_some_and(u8::is_ascii_whitespace) =>
        {
            body[3..].trim_start()
        }
        _ => body,
    };
    Some(row.len() - body.len())
}

/// The agent lines of a reply's Markdown, as written: each paragraph or list item that is one.
pub fn agent_lines(markdown: &str) -> Vec<AgentLine> {
    let mut out = Vec::new();
    let mut add = |text: &str| {
        let text = text.trim();
        if let Some(hash) = agent_line(text) {
            out.push(AgentLine {
                text: text.to_owned(),
                label: agent_line_label(text),
                hash,
            });
        }
    };
    let text = markdown.replace('\u{2029}', "\n\n");
    let lines: Vec<&str> = text.split('\n').map(str::trim).collect();
    for paragraph in lines.split(|line| line.is_empty()) {
        match paragraph {
            [] => {}
            [one] if agent_line(one).is_some() => add(one),
            rows => {
                for row in rows {
                    if let Some(at) = item_marker(row) {
                        add(&row[at..]);
                    }
                }
            }
        }
    }
    out
}

/// How speech may read an agent line, as a sentence: a link as its text; a
/// bare address as itself or as "link".
fn spoken_forms(line: &AgentLine) -> Vec<String> {
    let texts = match &line.label {
        Some(label) => {
            let plain: String = label.chars().filter(|c| !"*_`~".contains(*c)).collect();
            vec![plain.split_whitespace().collect::<Vec<_>>().join(" ")]
        }
        None => vec![line.text.clone(), "link".to_owned()],
    };
    texts
        .into_iter()
        .map(|text| {
            if text.ends_with(['.', '!', '?', ':', ';', '…']) {
                text
            } else {
                format!("{text}.")
            }
        })
        .collect()
}

/// What of a reply is read aloud, or shown large: its speakable text without
/// the agent lines that show as rows (all of them, or those `only` names).
pub fn without_agent_lines(markdown: &str, spoken: &str, only: Option<&[String]>) -> String {
    let mut out = format!(" {spoken} ");
    for line in agent_lines(markdown) {
        if only.is_some_and(|only| !only.contains(&line.hash)) {
            continue;
        }
        for form in spoken_forms(&line) {
            let sentence = format!(" {form} ");
            if let Some(at) = out.find(&sentence) {
                out.replace_range(at..at + sentence.len(), " ");
                break;
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A message's Markdown: its text, or a running turn's responses.
pub fn markdown_of(message: &Message) -> String {
    match &message.responses {
        Some(responses) if !responses.is_empty() => responses.join("\n\n"),
        _ => message.text.clone(),
    }
}

// MARK: Priority cards

/// What a priority card asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum CardKind {
    Question,
    Approval,
}

/// A button a card presses: as the message holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct CardButton {
    pub text: String,
    pub data: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

/// A question or approval the command feed covers, as command mode's card shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct PriorityCard {
    pub kind: CardKind,
    /// The agent's chat.
    pub topic: String,
    /// The message holding the question's or the dialog's buttons.
    pub message: String,
    pub ts: i64,
    /// The agent's title.
    pub title: String,
    /// What it asks: "Wants to run a command" over an approval's `call`.
    pub text: String,
    /// The same with the agent's name before it.
    pub headline: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// An approval's call, as its chat's card shows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<crate::approval::ApprovalCard>,
    /// Its arguments in one line, their line breaks marked, as an answer by voice reads them back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// An approval's Allow once and Deny buttons; Allow only where `call` shows all of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow: Option<CardButton>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deny: Option<CardButton>,
    /// A question's options when one press answers it.
    pub options: Vec<CardButton>,
    /// What is said when the card arrives.
    pub announcement: String,
    /// All of an approval's call is said then, so it can be allowed by who only heard it.
    pub said: bool,
    /// Who asks, in a sentence: its title, "subagent “Link check” of Release notes".
    pub who: String,
    /// Another approval of the same chat waits: no name or key tells the two apart, so each is
    /// answered on its card alone.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub beside: bool,
}

/// How much of a call is said aloud: whole where it is shorter.
const SAID: usize = 80;
/// How much an answer by voice reads back of a call that stands on screen.
const READ_BACK: usize = 32;

/// The feed's rule, as the worker's: questions of agents with no manager
/// and of managers, and every agent's approvals; never the Master's.
pub fn covered(topic: &Topic, kind: CardKind) -> bool {
    if topic.master || topic.state == AgentState::Exited {
        return false;
    }
    kind == CardKind::Approval || topic.managers.is_empty() || topic.manager
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `limit` characters, cut at a word, with an ellipsis.
pub fn clip(text: &str, limit: usize) -> String {
    let line = one_line(text);
    if line.chars().count() <= limit {
        return line;
    }
    let cut: String = line.chars().take(limit).collect();
    let mut kept = match cut.rfind(' ') {
        Some(space) if cut[..space].chars().count() > limit / 2 => cut[..space].to_owned(),
        _ => cut,
    };
    while kept.ends_with([' ', ',', '.', ';', ':']) {
        kept.pop();
    }
    kept + "…"
}

fn button(choice: &crate::models::Choice) -> CardButton {
    CardButton {
        text: choice.text.clone(),
        data: choice.data.clone(),
        role: choice.role.as_ref().and_then(|role| {
            serde_json::to_value(role)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
        }),
    }
}

fn approval_card(topic: &Topic, message: &Message, beside: bool) -> Option<PriorityCard> {
    let approval = message
        .approval
        .as_ref()
        .filter(|_| message.is_open_approval())?;
    let buttons: Vec<_> = message.buttons.iter().flatten().collect();
    let deny = buttons.iter().position(|b| {
        matches!(
            b.role,
            Some(
                vendetta_app_wire::ButtonRole::Destructive | vendetta_app_wire::ButtonRole::Cancel
            )
        ) || b.text.to_lowercase().starts_with("deny")
    });
    let others = || (0..buttons.len()).filter(|at| Some(*at) != deny);
    // A plan is approved, or rejected with words, where it is read: in its chat.
    let deny = deny.filter(|_| !approval.plan);
    let allow = others()
        .find(|at| buttons[*at].text.to_lowercase().contains("allow"))
        .or_else(|| others().next())
        .filter(|_| !approval.partial && !approval.plan);
    let call = chat_row::held(approval);
    let code = call.detail.as_deref().map(chat_row::on_one_line);
    // Its arguments stand beneath what it wants; without one, all that is known of it.
    let text = match &code {
        Some(_) => chat_row::wants_over(&call),
        None => chat_row::request(approval).unwrap_or_else(|| chat_row::wants_over(&call)),
    };
    let (said, whole) = match &code {
        Some(code) => {
            let heard = clip(code, SAID);
            let whole = heard == one_line(code);
            let call = Call {
                detail: Some(heard),
                ..call.clone()
            };
            (chat_row::wants(&call), whole)
        }
        None => (clip(&text, 120), true),
    };
    let said_all = whole && chat_row::says_all(approval);
    let ends = match (&allow, said_all) {
        _ if approval.plan => "Open its chat to answer it",
        (None, _) if approval.partial => "Open its chat to allow it",
        (_, true) if beside => "Answer it on its card",
        (_, true) => "Say allow or deny",
        (_, false) => "The rest is on screen",
    };
    let subagent = chat_row::subagent(approval).map(|name| uncapitalized(&name));
    let (asker, who) = match subagent {
        Some(name) => (
            format!("{}: {name}", topic.title),
            format!("{name} of {}", topic.title),
        ),
        None => (topic.title.clone(), topic.title.clone()),
    };
    Some(PriorityCard {
        kind: CardKind::Approval,
        topic: topic.id.clone(),
        message: message.id.clone(),
        ts: message.ts,
        title: topic.title.clone(),
        headline: format!("{} {}", topic.title, uncapitalized(&text)),
        announcement: format!(
            "{asker} {}. {ends}.",
            uncapitalized(&chat_row::said_on_one_line(&said))
        ),
        text,
        tool: Some(call.name).filter(|tool| !tool.is_empty()),
        call: (!approval.plan).then(|| crate::approval::card(approval, None, false)),
        code,
        allow: allow.map(|at| button(buttons[at])),
        deny: deny.map(|at| button(buttons[at])),
        options: Vec::new(),
        said: said_all,
        who,
        beside,
    })
}

fn question_card(topic: &Topic, message: &Message) -> Option<PriorityCard> {
    let question = message
        .question
        .as_ref()
        .filter(|_| message.is_open_question())?;
    let text = one_line(&question.prompt);
    let options = if question.submits_on_pick {
        question
            .options
            .iter()
            .map(|option| CardButton {
                text: option.label.clone(),
                data: option.data.clone(),
                role: None,
            })
            .collect()
    } else {
        Vec::new()
    };
    Some(PriorityCard {
        kind: CardKind::Question,
        topic: topic.id.clone(),
        message: message.id.clone(),
        ts: message.ts,
        title: topic.title.clone(),
        headline: format!("{} asks: {text}", topic.title),
        announcement: format!("{} asks: {}", topic.title, clip(&text, 220)),
        text,
        tool: None,
        call: None,
        code: None,
        allow: None,
        deny: None,
        options,
        said: false,
        who: topic.title.clone(),
        beside: false,
    })
}

/// Every open question and approval the feed covers that can be answered from here, newest first
/// (ties by message, highest first): one question per agent, its newest. `away`: the hosts out of
/// reach, whose agents hear no answer.
pub fn priority_cards(
    topics: &BTreeMap<String, Topic>,
    messages: &BTreeMap<String, Vec<Message>>,
    away: &[String],
) -> Vec<PriorityCard> {
    cards(topics, messages, away, covered)
}

/// The same for every agent, a team's members too: what the owner can answer where it shows.
pub fn open_cards(
    topics: &BTreeMap<String, Topic>,
    messages: &BTreeMap<String, Vec<Message>>,
    away: &[String],
) -> Vec<PriorityCard> {
    cards(topics, messages, away, |topic, _| {
        !topic.master && topic.state != AgentState::Exited
    })
}

fn cards(
    topics: &BTreeMap<String, Topic>,
    messages: &BTreeMap<String, Vec<Message>>,
    away: &[String],
    covered: impl Fn(&Topic, CardKind) -> bool,
) -> Vec<PriorityCard> {
    let mut out = Vec::new();
    for topic in topics.values().filter(|topic| topic.in_reach(away)) {
        let Some(list) = messages.get(&topic.id) else {
            continue;
        };
        let answered_here = |message| crate::question::takes_answer(message, topic.linked());
        let open = list.iter().filter(|m| m.is_open_approval());
        let beside = open.filter(|m| answered_here(m)).count() > 1;
        let mut asked = false;
        for message in list.iter().rev().filter(|m| m.from == Sender::Agent) {
            if message.approval.is_some() {
                if covered(topic, CardKind::Approval) && answered_here(message) {
                    out.extend(approval_card(topic, message, beside));
                }
            } else if !asked && message.is_open_question() {
                // An older one never stands in for the one its agent waits on.
                asked = true;
                if covered(topic, CardKind::Question) && answered_here(message) {
                    out.extend(question_card(topic, message));
                }
            }
        }
    }
    out.sort_by(|a, b| (b.ts, &b.message).cmp(&(a.ts, &a.message)));
    out
}

/// What an answer by voice reads back before it goes: "Allowing Bash: git
/// push… for Release notes. Say cancel to stop." Its call in a few words where
/// it stands on screen (`seen`), else as much as its announcement says.
pub fn read_back(card: &PriorityCard, allow: bool, seen: bool) -> String {
    let tool = card.tool.as_deref().unwrap_or("it");
    let room = if seen { READ_BACK } else { SAID };
    let what = match &card.code {
        Some(code) => format!("{tool}: {}", chat_row::said_on_one_line(&clip(code, room))),
        None => tool.to_owned(),
    };
    let verb = if allow { "Allowing" } else { "Denying" };
    format!("{verb} {what} for {}. Say cancel to stop.", card.who)
}

/// Which approval "allow" or "deny" answers, as indexes into the cards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "cards", rename_all = "lowercase")]
pub enum Subject {
    None,
    One(usize),
    Ambiguous(Vec<usize>),
}

/// One the owner named by its agent's title; else the open agent's; else
/// the only one. With several and none of those, it is ambiguous: nothing
/// is answered. Each card is (its chat, its agent's title), newest first.
pub fn subject(cards: &[(&str, &str)], looking_at: Option<&str>, named: &str) -> Subject {
    if cards.is_empty() {
        return Subject::None;
    }
    let all = || (0..cards.len()).collect::<Vec<_>>();
    let name = normalize(named);
    if !name.is_empty() {
        let matches: Vec<usize> = (0..cards.len())
            .filter(|at| {
                let title = normalize(cards[*at].1);
                title == name || title.contains(&name) || name.contains(&title)
            })
            .collect();
        return match matches.as_slice() {
            [one] => Subject::One(*one),
            [] => Subject::Ambiguous(all()),
            _ => Subject::Ambiguous(matches),
        };
    }
    let looking: Vec<usize> = (0..cards.len())
        .filter(|at| Some(cards[*at].0) == looking_at)
        .collect();
    match (looking.as_slice(), cards.len()) {
        ([one], _) => Subject::One(*one),
        ([], 1) => Subject::One(0),
        ([], _) => Subject::Ambiguous(all()),
        _ => Subject::Ambiguous(looking),
    }
}

/// What is said when "allow" or "deny" has no single subject: each agent once, with how many
/// of its own wait. No name tells one agent's apart.
pub fn ambiguous_text(titles: &[&str]) -> String {
    let mut agents: Vec<(&str, usize)> = Vec::new();
    for title in titles {
        match agents.iter_mut().find(|(known, _)| known == title) {
            Some((_, waiting)) => *waiting += 1,
            None => agents.push((title, 1)),
        }
    }
    if let [(title, waiting @ 2..)] = agents[..] {
        return format!("{title} has {waiting} approvals open. Answer them on their cards.");
    }
    let named: Vec<String> = agents
        .iter()
        .map(|(title, waiting)| match waiting {
            1 => (*title).to_owned(),
            _ => format!("{title} with {waiting}"),
        })
        .collect();
    let list = match named.as_slice() {
        [others @ .., last] if named.len() > 2 => format!("{}, and {last}", others.join(", ")),
        _ => named.join(" and "),
    };
    format!(
        "{} approvals wait: {list}. Say allow or deny with the agent's name, or open its chat.",
        titles.len()
    )
}

/// What is said when "allow" or "deny" finds no single approval to answer:
/// none waits, or which do. None when it found one.
pub fn unanswered_text(cards: &[PriorityCard], subject: &Subject) -> Option<String> {
    match subject {
        Subject::None => Some("No approval waits.".to_owned()),
        Subject::One(_) => None,
        Subject::Ambiguous(found) => Some(ambiguous_text(
            &found
                .iter()
                .map(|at| cards[*at].title.as_str())
                .collect::<Vec<_>>(),
        )),
    }
}
