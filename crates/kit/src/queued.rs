//! The messages an owner sent while the agent works, as the cards in its
//! message box: what waits for the turn's end (the chat's queue) and what the agent
//! has not read yet, each with the actions the worker and harness take.
use crate::models::{Message, Sender};
use serde::Serialize;
use vendetta_app_wire as wire;

/// `press` data that sends a waiting message now (stops the turn).
pub const SEND_NOW: &str = "n:now";
/// `press` data that takes a waiting message back.
pub const CANCEL: &str = "n:cancel";

/// Where a card's message waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Waits {
    /// In the chat's queue (`queue` requests): it goes after the turn, and is the owner's to edit or remove.
    Queue,
    /// On this device, as its server never had it (`Message::is_held`): Cancel discards it here.
    Device,
    /// With the agent's harness, which has it already (`press` on the message): Send now and Cancel where its harness allows.
    Harness,
}

/// What a card's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Stop the turn so it goes next: `press` with [`SEND_NOW`] on a `Harness` card.
    SendNow,
    /// Change its text: `queue {action: "edit", id, text}` on a `Queue` card.
    Edit,
    /// Queue it once more, as nobody knows whether it arrived: `queue {action: "again", id}` on a `Queue` card.
    Again,
    /// Take it back, never sent: `queue {action: "remove", id}` on a `Queue` card, `press` with [`CANCEL`] on a `Harness` card.
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    /// The queue item's ID, or the waiting message's.
    pub id: String,
    /// As the owner typed it, without the references block.
    pub text: String,
    pub waits: Waits,
    /// A queue item handed to the agent, whose turn is still going.
    pub sending: bool,
    /// What it waits for, or that nobody knows whether it arrived, in place of "Queued", where Vendetta knows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Queued {
    pub cards: Vec<Card>,
    /// Stop, a refusal, or a message not confirmed paused the queue: Resume (`queue {action: "resume"}`) goes on.
    pub paused: bool,
}

/// What waits in the queue, in words.
pub fn summary(items: u32, paused: bool) -> String {
    match items {
        0 if !paused => "Sending the last queued message".to_owned(),
        _ if paused => format!("Queue paused, {items}"),
        _ => format!("{items} queued"),
    }
}

/// The cards of a chat: its waiting messages, oldest first, then its queue in order.
/// `running`: its agent is mid-turn; `delivers_now`: its harness takes Send now.
pub fn cards(
    queue: Option<&wire::Queue>,
    messages: &[Message],
    running: bool,
    delivers_now: bool,
) -> Queued {
    let mut cards: Vec<Card> = messages
        .iter()
        .filter(|m| m.from == Sender::Owner && m.receipt == Some(wire::Receipt::Waiting))
        .map(|m| {
            let mut actions = Vec::new();
            // One that waits on this device has no agent yet.
            if running && delivers_now && !m.is_held() {
                actions.push(Action::SendNow);
            }
            if m.cancellable {
                actions.push(Action::Remove);
            }
            Card {
                id: m.id.clone(),
                text: shown_text(&m.text),
                waits: if m.is_held() {
                    Waits::Device
                } else {
                    Waits::Harness
                },
                sending: false,
                reason: m.reason.clone(),
                actions,
            }
        })
        .collect();
    let mut paused = false;
    if let Some(queue) = queue {
        paused = queue.paused;
        cards.extend(queue.items.iter().map(|item| {
            let sending = queue.sending.as_deref() == Some(item.id.as_str());
            let unconfirmed = item.unconfirmed == Some(true);
            Card {
                id: item.id.clone(),
                text: shown_text(&item.text),
                waits: Waits::Queue,
                sending,
                reason: unconfirmed.then(|| "Not confirmed".to_owned()),
                // The agent has the one it is sending.
                actions: match (sending, unconfirmed) {
                    (true, _) => Vec::new(),
                    (_, true) => vec![Action::Again, Action::Remove],
                    _ => vec![Action::Edit, Action::Remove],
                },
            }
        }));
    }
    Queued { cards, paused }
}

fn shown_text(text: &str) -> String {
    crate::mentions::shown(text).map_or_else(|| text.to_owned(), |(shown, _)| shown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn waiting(id: &str, cancellable: bool) -> Message {
        Message::from_json(json!({
            "id": id, "from": "owner", "ts": 1, "kind": "text", "format": "plain", "text": format!("text {id}"),
            "receipt": "waiting", "cancellable": cancellable, "rev": 1,
        }))
        .unwrap()
    }

    fn queue() -> wire::Queue {
        wire::Queue {
            topic: "t".into(),
            items: vec![
                wire::QueueItem {
                    id: "q1".into(),
                    text: "one".into(),
                    unconfirmed: None,
                },
                wire::QueueItem {
                    id: "q2".into(),
                    text: "two".into(),
                    unconfirmed: None,
                },
                wire::QueueItem {
                    id: "q3".into(),
                    text: "three".into(),
                    unconfirmed: Some(true),
                },
            ],
            sending: Some("q1".into()),
            paused: true,
        }
    }

    #[test]
    fn what_waits_is_said_in_words() {
        assert_eq!(summary(2, false), "2 queued");
        assert_eq!(summary(2, true), "Queue paused, 2");
        assert_eq!(summary(0, false), "Sending the last queued message");
    }

    #[test]
    fn a_waiting_message_offers_what_its_harness_takes() {
        let messages = [waiting("1", true), waiting("2", false)];
        let queued = cards(None, &messages, true, true);
        assert_eq!(
            queued.cards[0].actions,
            vec![Action::SendNow, Action::Remove]
        );
        assert_eq!(queued.cards[1].actions, vec![Action::SendNow]);
        // An idle agent, or a harness taking it at its next step: no Send now.
        assert_eq!(
            cards(None, &messages, false, true).cards[0].actions,
            vec![Action::Remove]
        );
        assert_eq!(cards(None, &messages, true, false).cards[1].actions, vec![]);
    }

    /// Only while it waits: a later receipt drops what it waited for.
    #[test]
    fn a_waiting_message_says_what_it_waits_for() {
        let with = |receipt: &str| {
            Message::from_json(json!({
                "id": "1", "from": "owner", "ts": 1, "kind": "text", "format": "plain", "text": "hi",
                "receipt": receipt, "reason": "Waiting: Claude is between two steps", "rev": 1,
            }))
            .unwrap()
        };
        let queued = cards(None, &[with("waiting")], false, false);
        let why = Some("Waiting: Claude is between two steps");
        assert_eq!(queued.cards[0].reason.as_deref(), why);
        assert_eq!(with("read").reason, None);
    }

    #[test]
    fn the_queue_follows_with_edit_and_remove_but_for_the_one_sending() {
        let messages = [waiting("1", false)];
        let queued = cards(Some(&queue()), &messages, true, false);
        let ids: Vec<_> = queued
            .cards
            .iter()
            .map(|c| (c.id.as_str(), c.waits))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("1", Waits::Harness),
                ("q1", Waits::Queue),
                ("q2", Waits::Queue),
                ("q3", Waits::Queue)
            ]
        );
        assert!(queued.cards[1].sending && queued.cards[1].actions.is_empty());
        assert_eq!(queued.cards[2].actions, vec![Action::Edit, Action::Remove]);
        assert_eq!(queued.cards[3].actions, vec![Action::Again, Action::Remove]);
        assert_eq!(queued.cards[3].reason.as_deref(), Some("Not confirmed"));
        assert!(queued.paused);
    }
}
