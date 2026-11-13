//! What an agent made of a message sent from a page, as the page's viewer
//! shows it below what was sent. As the iOS kit read it.
use crate::models::Format;

/// What the viewer reads of one agent message after the sent one.
pub struct ReplyFacts<'a> {
    /// An alert, a timer, a blank message, or a question that takes no more
    /// answers: none of them is the agent's answer.
    pub skip: bool,
    pub format: Format,
    pub responses: &'a [String],
    pub thinking: &'a [u32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageReply {
    /// Nothing yet.
    Waiting,
    /// The turn is running; its newest line, when it has said more than thinking.
    Working(Option<String>),
    /// A question waiting for the owner, by its index among the replies.
    Question(usize),
    /// The final reply, or a notice such as a refusal, by its index.
    Reply(usize),
}

/// From the agent's messages after the sent one, oldest first.
pub fn page_reply(replies: &[ReplyFacts]) -> PageReply {
    let Some(index) = replies.iter().rposition(|r| !r.skip) else {
        return PageReply::Waiting;
    };
    let last = &replies[index];
    match last.format {
        Format::Progress => {
            let said = last
                .responses
                .iter()
                .enumerate()
                .filter(|(i, _)| !last.thinking.contains(&(*i as u32)))
                .map(|(_, text)| text.as_str())
                .rfind(|text| !text.trim().is_empty());
            PageReply::Working(said.map(line))
        }
        Format::Question => PageReply::Question(index),
        _ => PageReply::Reply(index),
    }
}

/// The newest line of a response, as plain text.
fn line(text: &str) -> String {
    let mut lines = text
        .split([
            '\n', '\r', '\u{0B}', '\u{0C}', '\u{85}', '\u{2028}', '\u{2029}',
        ])
        .filter(|line| !line.is_empty())
        .map(|line| line.trim_start_matches(['>', ' ']));
    lines
        .rfind(|line| !line.is_empty())
        .unwrap_or("")
        .replace("**", "")
        .replace('`', "")
        .trim_matches(|c: char| {
            c == '\t'
                || (c.is_whitespace()
                    && !matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}'))
        })
        .to_owned()
}

/// What the viewer says while the agent has said nothing: how the send went.
pub fn waiting_text(delivery: Option<&str>, reason: Option<&str>) -> String {
    match delivery {
        Some("sending") => "Sending…".to_owned(),
        Some("failed") => "Not sent".to_owned(),
        Some("rejected") => reason.unwrap_or("The agent didn't take it").to_owned(),
        _ => "Waiting for the agent…".to_owned(),
    }
}

/// What the viewer says of a turn that ended with no reply.
pub const NO_REPLY: &str = "The agent finished without a reply";
/// What the viewer says of a question waiting for the owner.
pub const ASKED: &str = "The agent asked you a question";
