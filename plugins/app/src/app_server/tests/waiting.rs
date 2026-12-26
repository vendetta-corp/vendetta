//! A message that waits for its agent over a restart of the plugin (issue 879):
//! the kit's engine, as every app runs it, over the endpoint, the router and a
//! stand-in worker, which runs on and still follows the prompt, or doesn't.

use super::plugin::*;
use super::sandbox::*;
use super::*;
use vendetta_app_wire::Receipt;
use vendetta_kit::chat::Chat;
use vendetta_kit::queued::{Action, CANCEL};

/// A device: its connection and the chat state it keeps over a restart.
struct Phone {
    socket: Client,
    token: String,
    chat: Chat,
    /// What the server told it in words, as errors and toasts.
    told: Vec<String>,
}

impl Phone {
    fn pair(fixture: &Fixture) -> Self {
        let (socket, token, snapshot) = pair(fixture);
        let mut chat = Chat::new();
        chat.apply(&snapshot);
        Self {
            socket,
            token,
            chat,
            told: Vec::new(),
        }
    }

    /// Connects again with what it holds, as an app does.
    fn reconnect(&mut self, fixture: &Fixture) {
        self.socket = connect(fixture);
        let state = &self.chat.state;
        let (epoch, cursor) = (state.epoch.clone(), state.seq.to_string());
        write(
            &mut self.socket,
            json!({"type": "hello", "token": self.token, "epoch": epoch, "cursor": cursor}),
        );
        let first = frame(&mut self.socket);
        assert_eq!(first["type"], "snapshot", "a new epoch: {first}");
        self.chat.apply(&first);
    }

    /// Applies frames until `done`.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(12);
        while !done(self) {
            assert!(Instant::now() < deadline, "no {what}: {:?}", self.told);
            let frame = next(&mut self.socket);
            assert_ne!(frame["type"], "closed", "closed waiting for {what}");
            for words in [&frame["message"], &frame["text"], &frame["message"]["text"]] {
                self.told.extend(words.as_str().map(str::to_owned));
            }
            self.chat.apply(&frame);
        }
    }

    fn topic(&self) -> Option<String> {
        let topics = self.chat.state.topics.values();
        let mut shopping = topics.filter(|topic| topic.title == "Shopping");
        shopping.next().map(|topic| topic.id.clone())
    }

    /// What the strip counts, each with its buttons.
    fn cards(&self) -> Vec<(String, Vec<Action>)> {
        let topic = self.topic();
        let queued = self.chat.queued(topic.as_deref(), true, false);
        let card = |card: vendetta_kit::queued::Card| (card.text, card.actions);
        queued.cards.into_iter().map(card).collect()
    }

    fn receipt(&self, text: &str) -> Option<Receipt> {
        let list = self.chat.list(&self.topic().unwrap());
        list.iter().find(|m| m.text == text).unwrap().receipt
    }

    fn cancel(&mut self, text: &str) {
        let topic = self.topic().unwrap();
        let list = self.chat.list(&topic);
        let id = list.iter().find(|m| m.text == text).unwrap().id.clone();
        write(
            &mut self.socket,
            json!({"type": "press", "topic": topic, "message": id, "data": CANCEL}),
        );
    }

    /// Told in words since `told` was cleared, or in the chat, which a snapshot brings.
    fn heard(&self, words: &str) -> bool {
        let chat = self.topic().map_or(&[][..], |topic| self.chat.list(&topic));
        let mut said = self.told.iter().chain(chat.iter().map(|m| &m.text));
        said.any(|said| said.contains(words))
    }
}

/// The plugin against a worker whose agent works and holds what it is sent,
/// `prompts`, what that worker says of each, and a device that shows the chat.
fn working() -> (Plugin, Arc<Worker>, Arc<Mutex<Vec<Value>>>, Phone) {
    let prompts = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sandbox = Arc::new(Mutex::new(Sandbox::default()));
    let working = sandbox.clone();
    let followed = prompts.clone();
    let (plugin, worker) = sandbox_plugin(
        sandbox,
        move |_, method, params| {
            let mut prompts = followed.lock().unwrap();
            match method {
                "send_message" => {
                    let id = format!("e1-{}", prompts.len() + 1);
                    prompts.push(json!({"prompt": id, "delivery": "waiting", "cancellable": true}));
                    Some(Reply::Ok(json!({"id": params["id"], "submitted": true,
                        "completed": false, "prompt": id, "delivery": "waiting"})))
                }
                "prompts" => Some(Reply::Ok(json!({ "prompts": *prompts }))),
                "cancel_prompt" => {
                    let held = prompts.iter_mut().find(|p| p["prompt"] == params["prompt"]);
                    let reply = match held {
                        Some(held) => {
                            *held = json!({"prompt": params["prompt"], "delivery": "cancelled"});
                            json!({"prompt": params["prompt"], "cancelled": true})
                        }
                        None => {
                            json!({"prompt": params["prompt"], "cancelled": false, "reason": "unknown"})
                        }
                    };
                    Some(Reply::Ok(reply))
                }
                _ => None,
            }
        },
        None,
    );
    let mut phone = Phone::pair(&plugin.fixture);
    phone.until("the chat", |phone| phone.topic().is_some());
    working.lock().unwrap().working = true;
    worker.emit("agents");
    (plugin, worker, prompts, phone)
}

/// Sends `text` while the agent works, and waits until it counts as queued with Cancel.
fn queue(phone: &mut Phone, text: &str) {
    let topic = phone.topic();
    write(
        &mut phone.socket,
        json!({"type": "send", "client_id": text, "topic": topic, "text": text}),
    );
    let card = (text.to_owned(), vec![Action::Remove]);
    phone.until("the queued card", |phone| phone.cards().contains(&card));
}

/// The worker still holds both: they stay queued over the restart, no more than
/// the two of them (issue 859), and Cancel takes one back.
#[test]
fn a_message_still_held_after_a_restart_stays_queued_and_can_be_cancelled() {
    let (plugin, worker, prompts, mut phone) = working();
    queue(&mut phone, "first");
    queue(&mut phone, "second");
    let plugin = plugin.restarted();
    phone.reconnect(&plugin.fixture);
    let both = [
        ("first".to_owned(), vec![Action::Remove]),
        ("second".to_owned(), vec![Action::Remove]),
    ];
    phone.until("both cards again", |phone| phone.cards() == both);
    phone.cancel("first");
    phone.until("the cancelled receipt", |phone| {
        phone.receipt("first") == Some(Receipt::Cancelled)
    });
    assert_eq!(phone.cards(), both[1..]);
    assert_eq!(worker.called("cancel_prompt"), [json!({"prompt": "e1-1"})]);
    // The agent takes the other: it is read, and counts no more.
    prompts.lock().unwrap()[1] = json!({"prompt": "e1-2", "delivery": "read"});
    worker.emit("prompts");
    phone.until("the read receipt", |phone| {
        phone.receipt("second") == Some(Receipt::Read)
    });
    assert!(phone.cards().is_empty());
    assert_eq!(worker.called("send_message").len(), 2, "nothing goes twice");
}

/// The worker forgot it too: it counts no more, is never shown as read, and the
/// chat says what is known.
#[test]
fn a_message_nobody_follows_after_a_restart_is_not_queued_and_the_chat_says_so() {
    let (plugin, worker, prompts, mut phone) = working();
    queue(&mut phone, "first");
    prompts.lock().unwrap().clear();
    let plugin = plugin.restarted();
    phone.reconnect(&plugin.fixture);
    phone.until("the word on it", |phone| {
        phone.cards().is_empty() && phone.heard("may still be delivered")
    });
    assert_eq!(phone.receipt("first"), None);
    assert!(
        !phone.heard("Vendetta restarted"),
        "a guess, not what is known"
    );
    // Cancel from a screen that still offers it says why it can't.
    phone.told.clear();
    phone.cancel("first");
    phone.until("why not", |phone| phone.heard("can't be cancelled"));
    assert!(!phone.heard("Vendetta restarted"));
    assert_eq!(worker.called("send_message").len(), 1, "never sent again");
}
