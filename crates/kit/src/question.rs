//! A question's card and a resolved question's line as the apps show them:
//! which buttons show and to whom, how an action is weighted, what a
//! resolved question names, how many it asked, and its pages as last shown.
use crate::models::{Message, Sender};
use vendetta_app_wire::{AnswerBy, Answerable, Question};

/// Whether a question's or approval's buttons show: it has some, its agent's
/// live session takes an answer from here now, and this person may give it.
/// `shared` is the chat's share, `Some(linked)` for another person's chat:
/// they answer questions while the sharer answers; approvals stay the owner's.
pub fn shows_buttons(
    has_buttons: bool,
    answerable: Option<&Answerable>,
    shared: Option<bool>,
    approval: bool,
) -> bool {
    let now = answerable.is_none_or(|answerable| answerable.by == AnswerBy::Now);
    let action = if approval { "approve" } else { "answer" };
    has_buttons && now && crate::sharing::allows(shared, action)
}

/// An action that ends the card's page, drawn as its main button: Submit or Done.
pub fn is_primary(action: &str) -> bool {
    matches!(action, "Submit" | "Done")
}

/// The card's header: "Question", "Review answers", with "2 of 3" when it has pages.
pub fn heading(question: &Question) -> (String, Option<String>) {
    let label = if question.review {
        "Review answers"
    } else {
        "Question"
    };
    let step = match (question.step, question.steps) {
        (Some(step), Some(steps)) if steps > 1 => Some(format!("{step} of {steps}")),
        _ => None,
    };
    (label.to_owned(), step)
}

/// The hint under a multi-select's prompt.
pub const MULTI_HINT: &str = "Choose any, then Done.";

/// What a resolved question's line names: its first question's first line,
/// or "Review answers" when only the review page is there.
pub fn title(run: &[Message]) -> String {
    let Some(page) = run
        .iter()
        .filter_map(|message| message.question.as_ref())
        .find(|question| !question.review)
    else {
        return "Review answers".to_owned();
    };
    page.prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Question")
        .to_owned()
}

/// How many questions the menus asked together.
pub fn count(run: &[Message]) -> u32 {
    run.iter()
        .map(|message| message.question.as_ref().and_then(|q| q.steps).unwrap_or(1))
        .max()
        .unwrap_or(1)
        .max(1)
}

/// One page of a resolved question as it was last shown, with the owner's
/// typed replies while it showed.
#[derive(Clone, Debug, PartialEq)]
pub struct AskedPage {
    pub page: Question,
    pub replies: Vec<Message>,
}

/// The pages of a resolved question, one per question in order, each as
/// last shown, with the owner's replies made while it showed. The review
/// page shows only when it is all there is; replies made on it go with the
/// last question.
pub fn asked_pages(run: &[Message]) -> Vec<AskedPage> {
    let mut pages: Vec<(String, AskedPage)> = Vec::new();
    let mut current: Option<String> = None;
    for message in run {
        if let Some(card) = &message.question {
            let key = if card.review {
                "review".to_owned()
            } else {
                card.step
                    .map_or_else(|| card.prompt.clone(), |step| step.to_string())
            };
            let replies = pages
                .iter()
                .position(|(k, _)| *k == key)
                .map(|at| pages.remove(at).1.replies)
                .unwrap_or_default();
            pages.push((
                key.clone(),
                AskedPage {
                    page: card.clone(),
                    replies,
                },
            ));
            current = Some(key);
        } else if message.from == Sender::Owner
            && let Some(key) = &current
            && let Some((_, page)) = pages.iter_mut().find(|(k, _)| k == key)
        {
            page.replies.push(message.clone());
        }
    }
    let mut asked: Vec<AskedPage> = pages.into_iter().map(|(_, page)| page).collect();
    asked.sort_by_key(|page| page.page.step.unwrap_or(u32::MAX));
    if !asked.iter().any(|page| !page.page.review) {
        return asked;
    }
    let review: Vec<Message> = asked
        .iter()
        .filter(|page| page.page.review)
        .flat_map(|page| page.replies.clone())
        .collect();
    let mut questions: Vec<AskedPage> = asked.into_iter().filter(|p| !p.page.review).collect();
    if let Some(last) = questions.last_mut() {
        last.replies.extend(review);
    }
    questions
}
