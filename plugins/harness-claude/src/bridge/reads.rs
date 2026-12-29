//! Who reads the reply as it is written, and what of it the Mod sent for them, in memory alone.

use super::transport::respond_external;
use super::wire::ReplyText;
use serde_json::{Value, json};
use std::{
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};
use vendetta_harness::{
    live::{Answer, LINGER, Live, MAX_LIVE_WAIT_MS},
    wire::row_source,
};

/// Reads waiting at once: one more has the oldest answered as it stands.
const WAITING: usize = 8;

struct Read {
    stream: UnixStream,
    /// The usual fields of an answer.
    response: Value,
    after: Option<String>,
    deadline: Instant,
}

pub(super) struct Reads {
    live: Live,
    waiting: Vec<Read>,
    /// Until when someone counts as reading along.
    until: Option<Instant>,
}

impl Reads {
    pub(super) fn new(keeper: String) -> Self {
        Self {
            live: Live::new(keeper),
            waiting: Vec::new(),
            until: None,
        }
    }
    /// Whether anyone counts as reading along right now.
    pub(super) fn reading(&self) -> bool {
        self.until.is_some()
    }
    /// More of block `number`, or with `whole` all of it so far.
    pub(super) fn write(&mut self, number: u64, text: &str, whole: bool) {
        self.live.write(number, text, whole);
    }
    /// Block `number` is whole, and the transcript's record `source`.
    pub(super) fn stored(&mut self, number: u64, source: &str) {
        self.live.stored(number, source);
    }
    /// Block `number` is no part of the reply, stored or not.
    pub(super) fn take_back(&mut self, number: u64) {
        self.live.take_back(number);
    }
    pub(super) fn wait(
        &mut self,
        stream: UnixStream,
        response: Value,
        after: Option<String>,
        wait_ms: u64,
    ) {
        let deadline = Instant::now() + Duration::from_millis(wait_ms.min(MAX_LIVE_WAIT_MS));
        self.until = self.until.max(Some(deadline + LINGER));
        if self.waiting.len() == WAITING {
            let oldest = self.waiting.remove(0);
            let answer = self.live.read(oldest.after.as_deref());
            respond(oldest, answer);
        }
        self.waiting.push(Read {
            stream,
            response,
            after,
            deadline,
        });
    }
    pub(super) fn heard(&mut self, reply: ReplyText) {
        for piece in reply.pieces {
            if !piece.gone {
                self.live.write(piece.block, &piece.text, piece.whole);
            } else {
                self.live.take_back(piece.block);
            }
            if let Some(source) = piece.source {
                self.live.stored(piece.block, &row_source(&source, 0));
            }
        }
    }
    /// Answers whoever has something new to hear, or waited their time. Whether anyone reads along.
    pub(super) fn answer(&mut self, now: Instant) -> bool {
        for read in std::mem::take(&mut self.waiting) {
            let answer = self.live.read(read.after.as_deref());
            if answer.news() || now >= read.deadline {
                respond(read, answer);
            } else {
                self.waiting.push(read);
            }
        }
        if self.until.is_some_and(|until| now >= until) {
            self.until = None;
            self.live.clear();
        }
        self.until.is_some()
    }
    /// Another conversation: nothing of the one before is told on, and whoever waits for that one
    /// hears nothing of this.
    pub(super) fn clear(&mut self) {
        self.live.clear();
        for mut read in self.waiting.drain(..) {
            stale(&mut read.response);
            respond_external(&mut read.stream, &read.response);
        }
    }
    /// When [`Self::answer`] is next due, though nothing comes.
    pub(super) fn due(&self) -> Option<Instant> {
        (self.waiting.iter().map(|read| read.deadline).min()).or(self.until)
    }
}

/// Has `response` refuse a read of a conversation that is not this one.
pub(super) fn stale(response: &mut Value) {
    response["ok"] = json!(false);
    response["error"] = json!("stale_identity");
    response["rejected"] = json!(true);
}

fn respond(mut read: Read, answer: Answer) {
    read.response["supported"] = json!(true);
    read.response["cursor"] = json!(answer.cursor);
    read.response["reset"] = json!(answer.reset);
    read.response["blocks"] = json!(answer.blocks);
    respond_external(&mut read.stream, &read.response);
}
