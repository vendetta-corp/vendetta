//! wasm exports of the message log's book (`log.rs`), JSON in and out.
use crate::log::LogBook;
use wasm_bindgen::prelude::*;

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The chats read from the message log (`log::LogBook`).
#[wasm_bindgen]
#[derive(Default)]
pub struct KitLogBook(LogBook);

#[wasm_bindgen]
impl KitLogBook {
    /// `saved`: what `saved` gave before, else empty.
    #[wasm_bindgen(constructor)]
    pub fn new(saved: &str) -> KitLogBook {
        KitLogBook(LogBook::restored(saved))
    }

    pub fn saved(&self) -> String {
        self.0.saved()
    }

    /// A connection opened.
    pub fn connected(&mut self) {
        self.0.connected();
    }

    /// The `log` event, with its `worker`.
    pub fn told(&mut self, worker: Option<String>) {
        self.0.told(worker.as_deref());
    }

    /// Computers came or went.
    pub fn refresh(&mut self) {
        self.0.refresh();
    }

    /// `again_ms` after a refusal: what was refused goes again.
    pub fn again(&mut self) {
        self.0.again();
    }

    pub fn open(&mut self, worker: &str, chat: &str) {
        self.0.open(worker, chat);
    }

    pub fn close(&mut self, worker: &str, chat: &str) {
        self.0.close(worker, chat);
    }

    /// The top of a chat's rows was reached.
    pub fn older(&mut self, worker: &str, chat: &str) {
        self.0.older(worker, chat);
    }

    #[wasm_bindgen(js_name = deleteChat)]
    pub fn delete_chat(&mut self, worker: &str, chat: &str) {
        self.0.delete(worker, chat);
    }

    /// The `log` requests to send now, as JSON: `[{id, action, args}]`.
    pub fn asks(&mut self) -> String {
        json(&self.0.asks())
    }

    /// Takes a `log_result`'s `value`; what changed, as JSON: `{list, chats: [[worker, chat]],
    /// again_ms?, undeleted?}`, `undeleted` the `[worker, chat]` that was to be deleted and stays.
    pub fn answered(&mut self, id: &str, value: &str) -> String {
        json(&self.0.answered(id, value))
    }

    /// A request was refused or lost; what changed, as JSON.
    pub fn failed(&mut self, id: &str) -> String {
        json(&self.0.failed(id))
    }

    /// Every kept chat, the last active first, as JSON.
    pub fn kept(&self) -> String {
        json(&self.0.kept())
    }

    /// A chat's rows in order, as JSON wire `LogRow`s.
    pub fn rows(&self, worker: &str, chat: &str) -> String {
        json(&self.0.rows(worker, chat))
    }

    /// `{read, more, catching_up, as_of?, failed, gone, jumped}`, as JSON.
    pub fn stand(&self, worker: &str, chat: &str) -> String {
        json(&self.0.stand(worker, chat))
    }
}
