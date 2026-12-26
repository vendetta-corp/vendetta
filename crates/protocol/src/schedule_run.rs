//! The line the scheduler puts before a plugin schedule's prompt, so the
//! turn it starts is known as that schedule's run (docs/protocol.md,
//! "Plugin schedules"). Only an input record carrying it counts, never an
//! agent's echo of it.

const PREFIX: &str = "[vendetta-schedule ";

/// Whether a schedule id can be carried: 1–256 bytes of ASCII letters,
/// digits, and `-_:.`.
pub fn carried(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
}

/// The prompt as submitted: the marker line, then the prompt. An id that
/// cannot be carried leaves the prompt alone.
pub fn mark(id: &str, prompt: &str) -> String {
    if carried(id) {
        format!("{PREFIX}{id}]\n{prompt}")
    } else {
        prompt.to_owned()
    }
}

/// The schedule id a text starts with, after a shared conversation's sender
/// line, and the text after its line.
pub fn parse(text: &str) -> Option<(&str, &str)> {
    let text = crate::sharing::read_sender(text).map_or(text, |(_, rest)| rest);
    let (id, rest) = text.strip_prefix(PREFIX)?.split_once(']')?;
    (carried(id) && (rest.is_empty() || rest.starts_with('\n')))
        .then(|| (id, rest.strip_prefix('\n').unwrap_or(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_round_trip_and_odd_ids_are_left_out() {
        let marked = mark("personal-hub-ab12", "Remind the owner");
        assert_eq!(
            marked,
            "[vendetta-schedule personal-hub-ab12]\nRemind the owner"
        );
        assert_eq!(
            parse(&marked),
            Some(("personal-hub-ab12", "Remind the owner"))
        );
        assert_eq!(parse("[vendetta-schedule x]"), Some(("x", "")));
        assert_eq!(
            parse("Vendetta: from \"Ana\".\n[vendetta-schedule x]\nGo"),
            Some(("x", "Go"))
        );
        assert_eq!(mark("has space", "p"), "p");
        assert_eq!(mark("", "p"), "p");
        for text in [
            "Quoted [vendetta-schedule x]\n",
            "[vendetta-schedule ]\n",
            "[vendetta-schedule a b]\n",
            "[vendetta-schedule x] trailing",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}
