//! The action tags inside the model's spoken stream. Text outside tags is
//! spoken as it comes; text from a `<` is held until it is a known tag or
//! clearly not one. A tag acts when it closes; one left open at the end
//! never acts, and its words are never spoken.

/// The longest opening tag held before it is spoken as text.
const MAX_OPENING: usize = 48;
/// The longest content of a tag; past it the tag is dropped.
const MAX_CONTENT: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Send the focused agent this instruction.
    Send(String),
    /// Interrupt the focused agent's turn.
    Stop,
    /// Answer its open question.
    Answer(Reply),
    /// Move to the agent this names.
    Focus(String),
    /// End a floor turn unspoken.
    Skip,
    /// End the call once the words before it are spoken.
    Hangup,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    /// 1-based.
    Option(usize),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Piece {
    Text(String),
    Act(Action),
}

/// The tags that hold content until their closing tag.
const CONTENT: [&str; 3] = ["send", "answer", "focus"];
/// The tags that stand alone.
const ALONE: [&str; 4] = ["stop", "skip", "hangup", "answer"];

#[derive(Debug, Default)]
enum Mode {
    #[default]
    Text,
    /// From a `<`, until it is a tag or not.
    Opening(String),
    /// Inside a content tag, until its closing tag.
    Inside {
        name: &'static str,
        content: String,
        /// Past [`MAX_CONTENT`]: it closes without acting.
        overflow: bool,
    },
}

/// One turn's stream.
#[derive(Debug, Default)]
pub(crate) struct Parser {
    mode: Mode,
}

impl Parser {
    /// What `chunk` adds: text to speak and actions, in order.
    pub(crate) fn push(&mut self, chunk: &str) -> Vec<Piece> {
        let mut pieces = Vec::new();
        for character in chunk.chars() {
            self.step(character, &mut pieces);
        }
        merge(pieces)
    }

    /// The turn ended: a held `<` that never became a tag is spoken; an open
    /// tag is dropped.
    pub(crate) fn finish(&mut self) -> Vec<Piece> {
        match std::mem::take(&mut self.mode) {
            Mode::Opening(held) => vec![Piece::Text(held)],
            Mode::Text | Mode::Inside { .. } => Vec::new(),
        }
    }

    fn step(&mut self, character: char, pieces: &mut Vec<Piece>) {
        match &mut self.mode {
            Mode::Text => {
                if character == '<' {
                    self.mode = Mode::Opening("<".into());
                } else {
                    pieces.push(Piece::Text(character.into()));
                }
            }
            Mode::Opening(held) => {
                held.push(character);
                if character == '>' {
                    let held = std::mem::take(held);
                    self.mode = Mode::Text;
                    match opening(&held) {
                        Some(Opened::Alone(action)) => pieces.push(Piece::Act(action)),
                        Some(Opened::Content(name)) => {
                            self.mode = Mode::Inside {
                                name,
                                content: String::new(),
                                overflow: false,
                            }
                        }
                        // A stray closing tag is never spoken.
                        Some(Opened::Closing) => {}
                        None => pieces.push(Piece::Text(held)),
                    }
                } else if held.len() > MAX_OPENING || !could_open(held) {
                    let held = std::mem::take(held);
                    self.mode = Mode::Text;
                    // The character that broke it may start a tag itself.
                    let (text, last) = held.split_at(held.len() - character.len_utf8());
                    pieces.push(Piece::Text(text.into()));
                    self.step(last.chars().next().expect("one"), pieces);
                }
            }
            Mode::Inside {
                name,
                content,
                overflow,
            } => {
                content.push(character);
                let closing = format!("</{name}>");
                let tail = content.len().checked_sub(closing.len());
                if tail.is_some_and(|tail| {
                    content.is_char_boundary(tail) && content[tail..].eq_ignore_ascii_case(&closing)
                }) {
                    let body = content[..content.len() - closing.len()].trim().to_owned();
                    let (name, overflow) = (*name, *overflow);
                    self.mode = Mode::Text;
                    if !overflow && let Some(action) = closed(name, body) {
                        pieces.push(Piece::Act(action));
                    }
                } else if content.len() > MAX_CONTENT + closing.len() {
                    // Never acted on, and unspoken up to its closing tag:
                    // only the closing tag's length is kept to find it.
                    *overflow = true;
                    let keep = content.len() - closing.len();
                    let keep = (keep..content.len())
                        .find(|at| content.is_char_boundary(*at))
                        .unwrap_or(content.len());
                    content.drain(..keep);
                }
            }
        }
    }
}

/// Adjacent text pieces joined.
fn merge(pieces: Vec<Piece>) -> Vec<Piece> {
    let mut merged: Vec<Piece> = Vec::new();
    for piece in pieces {
        match (merged.last_mut(), piece) {
            (Some(Piece::Text(text)), Piece::Text(more)) => text.push_str(&more),
            (_, Piece::Text(more)) if more.is_empty() => {}
            (_, piece) => merged.push(piece),
        }
    }
    merged
}

enum Opened {
    Alone(Action),
    Content(&'static str),
    Closing,
}

/// The name a held opening starts with, lowercased, and what follows it.
fn split(held: &str) -> (bool, String, &str) {
    let inner = &held[1..];
    let (closing, inner) = match inner.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, inner),
    };
    let end = inner
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(inner.len());
    (closing, inner[..end].to_ascii_lowercase(), &inner[end..])
}

/// Whether `held`, from its `<`, may still become a known tag.
fn could_open(held: &str) -> bool {
    let (closing, name, rest) = split(held);
    let names = CONTENT.iter().chain(&ALONE);
    if rest.is_empty() {
        return names.clone().any(|known| known.starts_with(&name));
    }
    if !names.clone().any(|known| *known == name) {
        return false;
    }
    if closing {
        return rest.is_empty();
    }
    let rest = rest.trim_start();
    if rest.is_empty() || rest == "/" {
        return true;
    }
    // Only `answer` takes an attribute: `option="N"`, then `/>`.
    name == "answer" && attribute_so_far(rest)
}

/// Whether `rest` may still become `option="N"`, spaces, and `/`.
fn attribute_so_far(rest: &str) -> bool {
    const NAME: &str = r#"option=""#;
    if rest.len() <= NAME.len() {
        return NAME.starts_with(rest);
    }
    let Some(after) = rest.strip_prefix(NAME) else {
        return false;
    };
    let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let after = &after[digits..];
    if after.is_empty() {
        return digits <= 4;
    }
    digits > 0
        && after
            .strip_prefix('"')
            .is_some_and(|after| matches!(after.trim_start(), "" | "/"))
}

/// What a whole opening tag, `<…>`, is.
fn opening(held: &str) -> Option<Opened> {
    let body = &held[..held.len() - 1];
    let (closing, name, rest) = split(body);
    let name = CONTENT.iter().chain(&ALONE).find(|known| **known == name)?;
    if closing {
        return rest.is_empty().then_some(Opened::Closing);
    }
    let rest = rest.trim();
    if let Some(attributes) = rest.strip_suffix('/') {
        let attributes = attributes.trim();
        return match (*name, attributes) {
            ("stop", "") => Some(Opened::Alone(Action::Stop)),
            ("skip", "") => Some(Opened::Alone(Action::Skip)),
            ("hangup", "") => Some(Opened::Alone(Action::Hangup)),
            ("answer", attributes) => {
                let number = attributes
                    .strip_prefix(r#"option=""#)?
                    .strip_suffix('"')?
                    .parse::<usize>()
                    .ok()
                    .filter(|number| *number > 0)?;
                Some(Opened::Alone(Action::Answer(Reply::Option(number))))
            }
            _ => None,
        };
    }
    if !rest.is_empty() {
        return None;
    }
    match *name {
        "stop" => Some(Opened::Alone(Action::Stop)),
        "skip" => Some(Opened::Alone(Action::Skip)),
        "hangup" => Some(Opened::Alone(Action::Hangup)),
        name => Some(Opened::Content(name)),
    }
}

/// The action a content tag closes with, unless it is empty.
fn closed(name: &str, body: String) -> Option<Action> {
    if body.is_empty() || body.len() > MAX_CONTENT {
        return None;
    }
    Some(match name {
        "send" => Action::Send(body),
        "focus" => Action::Focus(body),
        _ => Action::Answer(match body.parse::<usize>() {
            Ok(number) if number > 0 => Reply::Option(number),
            _ => Reply::Text(body),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Piece {
        Piece::Text(text.into())
    }

    /// The whole stream fed in pieces of `size` characters.
    fn parse(stream: &str, size: usize) -> Vec<Piece> {
        let mut parser = Parser::default();
        let characters: Vec<char> = stream.chars().collect();
        let mut pieces = Vec::new();
        for chunk in characters.chunks(size) {
            pieces.extend(parser.push(&chunk.iter().collect::<String>()));
        }
        pieces.extend(parser.finish());
        merge(pieces)
    }

    #[test]
    fn every_tag_acts_however_the_stream_is_split() {
        let stream = concat!(
            "Sending that now. <send>Add a test for\nlogout.</send> Done. ",
            "<stop/><answer option=\"2\"/><answer>Use two minutes</answer>",
            "<focus>Master</focus><skip/><hangup/>Bye."
        );
        let expected = vec![
            text("Sending that now. "),
            Piece::Act(Action::Send("Add a test for\nlogout.".into())),
            text(" Done. "),
            Piece::Act(Action::Stop),
            Piece::Act(Action::Answer(Reply::Option(2))),
            Piece::Act(Action::Answer(Reply::Text("Use two minutes".into()))),
            Piece::Act(Action::Focus("Master".into())),
            Piece::Act(Action::Skip),
            Piece::Act(Action::Hangup),
            text("Bye."),
        ];
        for size in [1, 2, 3, 5, 7, 64, 4096] {
            assert_eq!(parse(stream, size), expected, "split every {size}");
        }
    }

    #[test]
    fn text_is_held_from_a_less_than_only_until_it_cannot_be_a_tag() {
        let mut parser = Parser::default();
        assert_eq!(parser.push("Is a <"), vec![text("Is a ")]);
        assert_eq!(parser.push("s"), vec![]);
        assert_eq!(parser.push("x"), vec![text("<sx")]);
        assert_eq!(parser.push(" b? <st"), vec![text(" b? ")]);
        assert_eq!(parser.push("op />"), vec![Piece::Act(Action::Stop)]);
        // A number after a less-than is spoken at once.
        assert_eq!(parser.push("x <3"), vec![text("x <3")]);
        // A less-than right after one that broke may start a tag itself.
        assert_eq!(
            parser.push("<<skip/>"),
            vec![text("<"), Piece::Act(Action::Skip)]
        );
    }

    #[test]
    fn unknown_or_malformed_tags_are_spoken_and_stray_closings_are_not() {
        assert_eq!(parse("a <b>bold</b>", 3), vec![text("a <b>bold</b>")]);
        assert_eq!(parse("<sendx>", 1), vec![text("<sendx>")]);
        assert_eq!(parse("<stop now/>", 2), vec![text("<stop now/>")]);
        assert_eq!(
            parse("<answer option=\"x\"/>", 1),
            vec![text("<answer option=\"x\"/>")]
        );
        assert_eq!(parse("ok</send> fine", 2), vec![text("ok fine")]);
        assert_eq!(parse("<STOP/>", 1), vec![Piece::Act(Action::Stop)]);
    }

    #[test]
    fn a_tag_left_open_never_acts_and_a_held_less_than_is_spoken_at_the_end() {
        assert_eq!(parse("Sure. <send>Do the th", 4), vec![text("Sure. ")]);
        assert_eq!(parse("Wait <", 1), vec![text("Wait <")]);
        assert_eq!(parse("Wait <hang", 1), vec![text("Wait <hang")]);
        // Empty content acts on nothing.
        assert_eq!(parse("<send> </send>ok", 2), vec![text("ok")]);
        assert_eq!(
            parse("<answer option=\"0\"/>", 2),
            vec![text("<answer option=\"0\"/>")]
        );
    }

    #[test]
    fn a_runaway_tag_neither_acts_nor_speaks() {
        let long = "x".repeat(MAX_CONTENT + 10);
        assert_eq!(
            parse(&format!("<send>{long}</send>after"), 512),
            vec![text("after")]
        );
    }
}
