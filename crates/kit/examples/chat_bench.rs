//! Times the chat engine over a large snapshot: `cargo run --release -p
//! muxscope-kit --example chat_bench -- SNAPSHOT.json`.
use muxscope_kit::chat::Chat;
use std::time::Instant;

fn main() {
    let path = std::env::args().nth(1).expect("a snapshot file");
    let text = std::fs::read_to_string(path).unwrap();
    for _ in 0..3 {
        let t = Instant::now();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let parsed = t.elapsed();
        let mut chat = Chat::new();
        let t = Instant::now();
        chat.apply(&value);
        let applied = t.elapsed();
        let t = Instant::now();
        let changes = chat.take_changes();
        let taken = t.elapsed();
        let t = Instant::now();
        let meta = chat.save_meta();
        let chats: Vec<String> = chat
            .state
            .messages
            .keys()
            .map(|k| chat.save_chat(k))
            .collect();
        let saved = t.elapsed();
        let t = Instant::now();
        let mut again = Chat::new();
        again.load_meta(&meta);
        for (k, json) in chat.state.messages.keys().zip(&chats) {
            again.load_chat(k, json);
        }
        let loaded = t.elapsed();
        println!(
            "parse {parsed:?} apply {applied:?} changes {taken:?} ({} chats) save {saved:?} load {loaded:?}",
            changes.messages.len()
        );
    }
}
