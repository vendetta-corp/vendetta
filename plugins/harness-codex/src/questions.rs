//! What Codex asks the owner by its tools. One waits for the answer; one, since
//! 0.179, does not: it says the question beside its turn, and any message of
//! the owner's answers it, in an envelope from its terminal.

use serde_json::Value;

const ASKS: &str = "request_user_input";
/// What the tool that does not wait is called further.
const ASIDE: &str = "_async";
/// What words of the owner's own start with, beside the option they picked.
const NOTE: &str = "user_note: ";
/// What an answer given in the terminal is sent in.
const REPLY: (&str, &str) = (
    "<send_user_message_question_reply>",
    "</send_user_message_question_reply>",
);

/// Whether the call `name` of `input` waits for the owner's answer, itself or
/// from the code it runs.
pub(crate) fn waits(name: &str, input: &str) -> bool {
    let calls = |text: &str, what: &str| {
        let mut found = text.match_indices(what);
        found.any(|(at, _)| !text[at + what.len()..].starts_with(ASIDE))
    };
    calls(name, ASKS) || calls(input, &format!("functions.{ASKS}"))
}

/// Whether the call `name` is itself such a question.
pub(crate) fn asks(name: &str) -> bool {
    waits(name, "")
}

/// What such a call asks, in Markdown, as the owner reads it.
pub(crate) fn asked(input: &Value) -> Option<String> {
    let questions = input["questions"].as_array()?.iter();
    let asked = questions.filter_map(|question| {
        let mut asked = format!("**{}**", question["question"].as_str()?.trim());
        let options = question["options"].as_array().into_iter().flatten();
        for (at, option) in options.enumerate() {
            let break_ = if at == 0 { "\n\n" } else { "\n" };
            asked += &format!("{break_}- {}", option["label"].as_str()?);
            let more = option["description"].as_str().unwrap_or_default().trim();
            if !more.is_empty() {
                asked += &format!(": {more}");
            }
        }
        Some(asked)
    });
    let asked: Vec<String> = asked.collect();
    (!asked.is_empty()).then(|| asked.join("\n\n"))
}

/// What the call's result says of each question, by its id.
fn answers(result: &str) -> Option<Vec<(String, String)>> {
    let result: Value = serde_json::from_str(result).ok()?;
    let answers = result["answers"].as_object()?.iter();
    let answered = answers.filter_map(|(id, given)| {
        let given = given["answers"].as_array()?.iter();
        let given = given.filter_map(Value::as_str);
        let lines: Vec<_> = given
            .map(|line| line.strip_prefix(NOTE).unwrap_or(line))
            .collect();
        (!lines.is_empty()).then(|| (id.clone(), lines.join("\n")))
    });
    Some(answered.collect())
}

/// Whether a call's result is an answer to its questions, also an empty one.
pub(crate) fn holds_answers(result: &str) -> bool {
    answers(result).is_some()
}

/// What the owner answered; none where they did not. Several each follow the question's id: what
/// was asked is in the call alone.
pub(crate) fn answer(result: &str) -> Option<String> {
    let mut answers = answers(result)?;
    match answers.len() {
        0 => None,
        1 => Some(answers.remove(0).1),
        _ => {
            let lines = answers.iter().map(|(id, answer)| format!("{id}: {answer}"));
            Some(lines.collect::<Vec<_>>().join("\n"))
        }
    }
}

/// The message an event says to the owner beside its turn, a question or not:
/// its id and its text.
pub(crate) fn aside(event: &Value) -> Option<(&str, String)> {
    let item = &event["payload"]["item"];
    if event["type"] != "event_msg"
        || event["payload"]["type"] != "item_completed"
        || item["type"] != "AgentMessage"
        || item["delivery"] != "async"
    {
        return None;
    }
    let parts = item["content"].as_array()?.iter();
    let text = parts.filter_map(|part| part["text"].as_str()).collect();
    Some((item["id"].as_str()?, text))
}

/// What the owner answered in the terminal, where `prompt` is that envelope:
/// each question over its answer, as Codex shows it.
pub(crate) fn answered(prompt: &str) -> Option<String> {
    let reply = prompt.trim().strip_prefix(REPLY.0)?;
    let replies = match serde_json::from_str(reply.strip_suffix(REPLY.1)?).ok()? {
        Value::Array(replies) => replies,
        reply => vec![reply],
    };
    let shown = replies.iter().map(|reply| {
        let question = reply["question"].as_str()?.replace('\n', "\n> ");
        Some(format!("> {question}\n\n{}", reply["answer"].as_str()?))
    });
    let shown: Vec<String> = shown.collect::<Option<_>>()?;
    (!shown.is_empty()).then(|| shown.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_question_that_waits_holds_the_turn() {
        assert!(waits("request_user_input", "{}"));
        assert!(waits(
            "exec",
            "await functions.request_user_input_async(a); await functions.request_user_input(b)"
        ));
        assert!(!waits("request_user_input_async", "{}"));
        assert!(!waits("exec", "functions.request_user_input_async(a)"));
        assert!(!waits("exec", "grep request_user_input"));
    }

    #[test]
    fn what_was_answered_is_said_without_what_codex_wraps_it_in() {
        let answered =
            |answers: Value| answer(&serde_json::json!({"answers": answers}).to_string());
        let one = serde_json::json!({"way": {"answers": ["Left", "user_note: by noon"]}});
        assert_eq!(answered(one).unwrap(), "Left\nby noon");
        let two = serde_json::json!({"a": {"answers": ["Left"]}, "b": {"answers": ["Up"]}});
        assert_eq!(answered(two).unwrap(), "a: Left\nb: Up");
        assert_eq!(answered(serde_json::json!({})), None);
        assert_eq!(answered(serde_json::json!({"a": {"answers": []}})), None);
        assert_eq!(answer("The question was cancelled"), None);
    }

    #[test]
    fn an_answer_from_the_terminal_reads_as_its_question_and_answer() {
        let reply = r#"{"questionItemId":"a","question":"Which way?\nNow","answer":"Left"}"#;
        let sent = |body: &str| answered(&format!("{}{body}{}", REPLY.0, REPLY.1));
        assert_eq!(sent(reply).unwrap(), "> Which way?\n> Now\n\nLeft");
        assert_eq!(
            sent(&format!("[{reply},{reply}]"))
                .unwrap()
                .matches("Left")
                .count(),
            2
        );
        assert_eq!(sent("[]"), None);
        assert_eq!(answered("Left"), None);
    }
}
