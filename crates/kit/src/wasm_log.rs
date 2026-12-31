//! wasm exports of the message log's book (`log.rs`), JSON in and out.
use crate::{log::LogBook, log_view, rows, transcript::ViewMode, wasm_chat::rows_json};
use wasm_bindgen::prelude::*;

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The chats read from the message log (`log::LogBook`).
#[wasm_bindgen]
#[derive(Default)]
pub struct KitLogBook(pub(crate) LogBook);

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

    /// The connection ended.
    pub fn disconnected(&mut self) {
        self.0.disconnected();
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
    /// gone: [[worker, chat]], again_ms?}`.
    pub fn answered(&mut self, id: &str, value: &str) -> String {
        json(&self.0.answered(id, value))
    }

    /// A request was refused or lost: `why`, none where the connection ended; what changed, as
    /// JSON.
    pub fn failed(&mut self, id: &str, why: Option<String>) -> String {
        json(&self.0.failed(id, why.as_deref()))
    }

    /// The chats `query` finds, all for an empty one, and what is said of them: a
    /// `log_says::List` as JSON.
    pub fn list(&self, query: &str, online: bool) -> String {
        json(&self.0.list(query, online))
    }

    /// What a chat says beside its messages, as JSON (`log_says::Says`); `empty`: it draws none.
    /// `moment`: its `as_of`, as the app writes a time.
    pub fn says(
        &self,
        worker: &str,
        chat: &str,
        online: bool,
        empty: bool,
        moment: &str,
    ) -> String {
        json(&self.0.says(worker, chat, online, empty, moment))
    }

    /// When a chat's oldest and newest rows here were said; empty without any.
    pub fn span(&self, worker: &str, chat: &str) -> Vec<f64> {
        let span = self.0.span(worker, chat);
        span.map_or_else(Vec::new, |(from, to)| vec![from as f64, to as f64])
    }

    /// What a chat draws, as JSON: `{drawn, lines}`, `drawn` as `ChatEngine.rows` gives it, over
    /// all its rows here, and the `log_view::LogLine`s between them.
    pub fn draw(
        &self,
        worker: &str,
        chat: &str,
        show_thinking: bool,
        show_tool_calls: bool,
        mode: &str,
        day_starts: Vec<f64>,
    ) -> String {
        let options = rows::RowsOptions {
            rows: usize::MAX,
            show_thinking,
            show_tool_calls,
            show_live_diffs: true,
            running: false,
            mode: ViewMode::parse(mode),
        };
        let rows = self.0.rows(worker, chat);
        let (list, drawn, lines) = log_view::draw(worker, &rows, &options);
        let lines = json(&lines);
        let starts: Vec<i64> = day_starts.into_iter().map(|start| start as i64).collect();
        let drawn = rows_json(&list, &starts, &drawn, &[], None);
        format!(r#"{{"drawn":{drawn},"lines":{lines}}}"#)
    }

    /// `{read, more, catching_up, as_of?, failed, gone, jumped}`, as JSON.
    pub fn stand(&self, worker: &str, chat: &str) -> String {
        json(&self.0.stand(worker, chat))
    }
}

/// The computer, chat, hash and type of the stored file an attachment ID names; empty for any other's.
#[wasm_bindgen(js_name = logFileOf)]
pub fn log_file_of(blob: &str) -> Vec<String> {
    let named = log_view::file_of(blob);
    named.map_or_else(Vec::new, |named| named.map(str::to_owned).to_vec())
}

/// What the attachment IDs of a chat's files start with: a deleted one's go by it.
#[wasm_bindgen(js_name = logBlobsOf)]
pub fn log_blobs_of(worker: &str, chat: &str) -> String {
    log_view::blobs_of(worker, chat)
}

/// Whether a person shares what `worker` names: nothing of it is kept on the device.
#[wasm_bindgen(js_name = logIsShared)]
pub fn log_is_shared(worker: &str) -> bool {
    vendetta_app_wire::shared_by(worker).is_some()
}
