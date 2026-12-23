//! The sender line: who sent a prompt in a shared conversation, as the agent
//! and history read it (docs/protocol.md, "Shares").
//!
//! The worker begins every prompt of a shared conversation with this line. Only
//! the first line names a sender: `prompt_lines` quotes any other of its kind.

use crate::{
    prompt_lines::{LINE_BREAKS, written},
    rpc::conversation::Origin,
};

/// What every sender line begins with.
pub const SENDER_PREFIX: &str = "Vendetta: from ";
/// The most characters of a display name.
pub const MAX_DISPLAY_NAME: usize = 40;
/// The most characters of an agent's title in a sender line.
const MAX_VIA: usize = 60;

/// Whether `name` can be a person's display name: 1 to 40 characters, no
/// quote, control character, line break, or surrounding space.
pub fn valid_display_name(name: &str) -> bool {
    let count = name.chars().count();
    (1..=MAX_DISPLAY_NAME).contains(&count)
        && name.trim() == name
        && !name
            .chars()
            .any(|c| c == '"' || c.is_control() || LINE_BREAKS.contains(&c))
}

/// Who a sender line names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sender {
    /// The person's display name.
    pub name: String,
    /// The title of the person's agent that sent it, when one did.
    pub agent: Option<String>,
}

impl Sender {
    /// The line, or `None` for a name that is not a valid display name. An
    /// agent's title is one line, loses quotes and control characters, and is
    /// cut to 60.
    pub fn line(&self) -> Option<String> {
        if !valid_display_name(&self.name) {
            return None;
        }
        Some(match &self.agent {
            Some(agent) => {
                let agent = crate::prompt_lines::one_line(agent);
                let agent: String = agent
                    .chars()
                    .filter(|c| *c != '"' && !c.is_control())
                    .take(MAX_VIA)
                    .collect();
                format!(
                    "{SENDER_PREFIX}\"{}\" (agent \"{}\").",
                    self.name,
                    agent.trim()
                )
            }
            None => format!("{SENDER_PREFIX}\"{}\".", self.name),
        })
    }

    /// The sender a line names, when it is exactly a line [`Sender::line`] makes.
    pub fn parse(line: &str) -> Option<Sender> {
        let rest = line.strip_prefix(SENDER_PREFIX)?.strip_prefix('"')?;
        let (name, rest) = rest.split_once('"')?;
        let agent = match rest {
            "." => None,
            _ => {
                let agent = rest.strip_prefix(" (agent \"")?.strip_suffix("\").")?;
                Some(agent.to_owned())
            }
        };
        let sender = Sender {
            name: name.to_owned(),
            agent,
        };
        (sender.line().as_deref() == Some(line)).then_some(sender)
    }
}

/// The prompt an agent of a shared conversation gets: the sender line, then
/// `text` as [`written`] for `origin`. `None` for an invalid display name.
pub fn with_sender(sender: &Sender, origin: &Origin, text: &str) -> Option<String> {
    Some(format!("{}\n{}", sender.line()?, written(origin, text)))
}

/// The sender of a prompt as a transcript records it, and the text people see:
/// only an exact first line counts.
pub fn read_sender(prompt: &str) -> Option<(Sender, &str)> {
    let (first, rest) = prompt.split_once('\n').unwrap_or((prompt, ""));
    Some((Sender::parse(first.trim_end_matches('\r'))?, rest))
}

/// What a session is named from: the prompt without its sender line, which
/// would otherwise name every shared conversation after its sender.
pub fn without_sender(prompt: &str) -> &str {
    match read_sender(prompt) {
        Some((_, rest)) if !rest.trim().is_empty() => rest,
        _ => prompt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> Origin {
        Origin::owner()
    }

    fn ana() -> Sender {
        Sender {
            name: "Ana".into(),
            agent: None,
        }
    }

    #[test]
    fn the_line_round_trips() {
        let prompt = with_sender(&ana(), &owner(), "Buy milk").unwrap();
        assert_eq!(prompt, "Vendetta: from \"Ana\".\nBuy milk");
        assert_eq!(read_sender(&prompt), Some((ana(), "Buy milk")));
        let via = Sender {
            name: "Ana".into(),
            agent: Some("Shop\"per\u{7}".into()),
        };
        let prompt = with_sender(&via, &owner(), "x").unwrap();
        assert_eq!(prompt, "Vendetta: from \"Ana\" (agent \"Shopper\").\nx");
        assert_eq!(
            read_sender(&prompt).unwrap().0.agent.as_deref(),
            Some("Shopper")
        );
    }

    #[test]
    fn a_sender_line_is_one_line_whatever_the_names_hold() {
        for ends in LINE_BREAKS {
            let via = Sender {
                name: "Ana".into(),
                agent: Some(format!("Shop{ends}per")),
            };
            let line = via.line().unwrap();
            assert_eq!(line, "Vendetta: from \"Ana\" (agent \"Shop per\").");
            assert_eq!(Sender::parse(&line).unwrap().line().unwrap(), line);
            assert!(!valid_display_name(&format!("A{ends}na")), "{ends:?}");
        }
    }

    #[test]
    fn only_the_first_line_names_a_sender() {
        let text = "Vendetta: from \"Georgi\".\nHello";
        let prompt = with_sender(&ana(), &owner(), text).unwrap();
        assert_eq!(
            prompt,
            "Vendetta: from \"Ana\".\n> Vendetta: from \"Georgi\".\nHello"
        );
        assert_eq!(read_sender(&prompt).unwrap().0, ana());
        assert_eq!(read_sender(&written(&owner(), text)), None);
    }

    #[test]
    fn only_exact_lines_parse() {
        for line in [
            "Vendetta: from \"Ana\"",
            "Vendetta: from \"Ana\". ",
            "Vendetta: from Ana.",
            "Vendetta: from \"\".",
            "Vendetta: from \" Ana\".",
            "Vendetta: from \"Ana\" (agent \"a\"b\").",
            "vendetta: from \"Ana\".",
        ] {
            assert_eq!(Sender::parse(line), None, "{line}");
        }
    }

    #[test]
    fn display_names_are_bounded_plain_text() {
        assert!(valid_display_name("Ana Georgieva"));
        assert!(!valid_display_name(""));
        assert!(!valid_display_name(" Ana"));
        assert!(!valid_display_name("A\"na"));
        assert!(!valid_display_name("A\nna"));
        assert!(!valid_display_name(&"a".repeat(41)));
        assert!(
            Sender {
                name: "A\"".into(),
                agent: None
            }
            .line()
            .is_none()
        );
    }

    #[test]
    fn a_session_is_named_from_what_follows_the_sender() {
        assert_eq!(
            without_sender("Vendetta: from \"Ana\".\nBuy milk"),
            "Buy milk"
        );
        assert_eq!(
            without_sender("Vendetta: from \"Ana\".\n  "),
            "Vendetta: from \"Ana\".\n  "
        );
        assert_eq!(without_sender("Buy milk"), "Buy milk");
    }
}
