//! Each chat's queue, "After this turn", as the message log of its agent's computer has it
//! (`LogChat.queue`). That computer gives it; here it is only shown.
use super::*;
use vendetta_protocol::rpc::chat_log::QueuedRow;

impl State {
    pub(crate) fn queue(&self, topic: &str) -> wire::Queue {
        let rows = self.queued_rows(topic);
        let is = |state: &'static str| move |row: &&QueuedRow| row.state == state;
        let items = rows.iter().filter(|row| row.state != "given");
        wire::Queue {
            topic: topic.to_owned(),
            items: items
                .map(|row| wire::QueueItem {
                    id: row.prompt.clone(),
                    text: row.text.clone(),
                    unconfirmed: is("may_have_arrived")(&row).then_some(true),
                })
                .collect(),
            sending: rows.iter().find(is("given")).map(|row| row.prompt.clone()),
            paused: rows.iter().any(|row| row.paused),
        }
    }

    /// The chats whose queue has something.
    pub(super) fn queues(&self) -> Vec<wire::Queue> {
        let topics = self.persisted.topics.keys();
        let topics = topics.filter(|topic| !self.queued_rows(topic).is_empty());
        topics.map(|topic| self.queue(topic)).collect()
    }

    /// The prompt that a call to the worker names a queued message by.
    pub(crate) fn queued_prompt(&self, topic: &str, id: &str) -> String {
        let kept = self.kept_with_queue(topic);
        match kept.map(|kept| kept.log.worker.as_str()) {
            Some(worker) if !worker.is_empty() && self.own_id() != Some(worker) => {
                vendetta_protocol::worker_prompt(worker, id)
            }
            _ => id.to_owned(),
        }
    }

    pub(super) fn queued_rows(&self, topic: &str) -> &[QueuedRow] {
        let kept = self.kept_with_queue(topic);
        kept.map_or(&[], |kept| kept.queue.as_slice())
    }
}
