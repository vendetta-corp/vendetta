//! A question's card and resolved line, as the apps word them, and which
//! cards show their buttons to whom.
use serde_json::{Value, json};
use vendetta_app_wire::{Answerable, UnanswerableReason};
use vendetta_kit::models::Message;
use vendetta_kit::{question, rows, words};

fn message(value: Value) -> Message {
    Message::from_json(value).unwrap()
}

fn menu(id: &str, step: u32, steps: u32, prompt: &str, review: bool) -> Message {
    let mut page = json!({
        "review": review, "prompt": prompt, "multi": false, "freeform": false,
        "options": [{"number": 1, "label": "Yes", "recommended": true, "selected": false, "data": "q:1"}],
        "actions": [], "extras": [], "submits_on_pick": false, "resolved": true,
    });
    if !review {
        page["step"] = json!(step);
        page["steps"] = json!(steps);
    }
    message(json!({
        "id": id, "from": "agent", "ts": 1, "kind": "text", "text": prompt,
        "format": "question", "question": page,
    }))
}

fn reply(id: &str, text: &str) -> Message {
    message(
        json!({"id": id, "from": "owner", "ts": 2, "kind": "text", "text": text, "format": "plain", "history": true}),
    )
}

#[test]
fn buttons_show_to_whom_the_apps_let_answer() {
    let now = Answerable::NOW;
    let exited = Answerable::message(UnanswerableReason::Exited);
    // One's own chat: questions and approvals while they take an answer now.
    assert!(question::shows_buttons(true, None, None, false));
    assert!(question::shows_buttons(true, Some(&now), None, true));
    assert!(!question::shows_buttons(true, Some(&exited), None, false));
    assert!(!question::shows_buttons(false, Some(&now), None, false));
    // A shared chat: questions while the sharer answers; approvals never.
    assert!(question::shows_buttons(true, Some(&now), Some(true), false));
    assert!(!question::shows_buttons(
        true,
        Some(&now),
        Some(false),
        false
    ));
    assert!(!question::shows_buttons(true, Some(&now), Some(true), true));
}

#[test]
fn a_resolved_question_names_its_first_question_and_counts_them() {
    let run = vec![
        menu("1", 1, 2, "\nPick a colour\nmore", false),
        reply("2", "teal"),
        menu("3", 2, 2, "Pick a size", false),
        menu("4", 0, 0, "Review", true),
        reply("5", "looks good"),
    ];
    assert_eq!(question::title(&run), "Pick a colour");
    assert_eq!(question::count(&run), 2);
    let pages = question::asked_pages(&run);
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].page.prompt, "\nPick a colour\nmore");
    assert_eq!(pages[0].replies[0].text, "teal");
    // Replies on the review page go with the last question.
    assert_eq!(pages[1].replies[0].text, "looks good");
    let review = vec![menu("9", 0, 0, "Review", true)];
    assert_eq!(question::title(&review), "Review answers");
    assert_eq!(question::asked_pages(&review).len(), 1);
}

#[test]
fn headings_and_labels() {
    let page = menu("1", 2, 3, "Which?", false).question.unwrap();
    assert_eq!(
        question::heading(&page),
        ("Question".to_owned(), Some("2 of 3".to_owned()))
    );
    assert!(question::is_primary("Submit") && !question::is_primary("Cancel"));
    assert_eq!(rows::folded_label(1), "1 in-between response");
    assert_eq!(rows::folded_label(3), "3 in-between responses");
    assert_eq!(rows::Ending::Cancelled.name(), "cancelled");
    assert_eq!(words::file_size(512), "512 B");
    assert_eq!(words::file_size(1536), "1.5 KB");
    assert_eq!(words::file_size(3 * 1024 * 1024 + 300_000), "3.3 MB");
}
