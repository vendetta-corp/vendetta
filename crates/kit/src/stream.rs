//! The app link's deflate stream: once a hello asks for `deflate: "stream"`
//! and the first frame's `features.deflate_stream` agrees, every later binary
//! frame continues one raw deflate stream (RFC 1951), each ending at a sync
//! flush with its last four bytes (`00 00 ff ff`) left off, as WebSocket's
//! permessage-deflate does. Earlier frames can be referred back to, so a frame
//! much like one before costs a few bytes.
use flate2::{Decompress, FlushDecompress, Status};

/// What a sync flush ends with, which the server leaves off each frame.
const TAIL: [u8; 4] = [0, 0, 0xff, 0xff];

/// One connection's inflater: frames go in the order they arrived.
pub struct Inflater(Decompress);

impl Default for Inflater {
    fn default() -> Self {
        Self(Decompress::new(false))
    }
}

impl Inflater {
    /// A binary frame's JSON text. After a failure the stream is lost: the
    /// connection is ended, and the next starts a new inflater.
    pub fn frame(&mut self, bytes: &[u8]) -> Result<String, String> {
        let mut input = Vec::with_capacity(bytes.len() + TAIL.len());
        input.extend_from_slice(bytes);
        input.extend_from_slice(&TAIL);
        let mut out = Vec::with_capacity(bytes.len() * 4 + 64);
        let start = self.0.total_in();
        loop {
            let read = (self.0.total_in() - start) as usize;
            if out.len() == out.capacity() {
                out.reserve(out.capacity());
            }
            let status = self
                .0
                .decompress_vec(&input[read..], &mut out, FlushDecompress::Sync)
                .map_err(|error| format!("The link's deflate stream broke: {error}"))?;
            let read = (self.0.total_in() - start) as usize;
            if status == Status::StreamEnd {
                return Err("The link's deflate stream ended".into());
            }
            if read == input.len() && out.len() < out.capacity() {
                break;
            }
            if status == Status::BufError && out.len() < out.capacity() {
                return Err("The link's deflate stream broke off mid-frame".into());
            }
        }
        String::from_utf8(out).map_err(|_| "A frame of the link was not text".into())
    }
}

#[cfg(feature = "wasm")]
mod web {
    use wasm_bindgen::prelude::*;

    /// The web client's inflater for one connection.
    #[wasm_bindgen(js_name = Inflater)]
    #[derive(Default)]
    pub struct WebInflater(super::Inflater);

    #[wasm_bindgen(js_class = Inflater)]
    impl WebInflater {
        #[wasm_bindgen(constructor)]
        pub fn new() -> WebInflater {
            WebInflater::default()
        }

        /// A binary frame's JSON text; throws when the stream is broken.
        pub fn frame(&mut self, bytes: &[u8]) -> Result<String, JsError> {
            self.0.frame(bytes).map_err(|error| JsError::new(&error))
        }
    }
}

#[cfg(feature = "ffi")]
mod ios {
    use std::sync::{Arc, Mutex};

    /// The iOS kit's inflater for one connection.
    #[derive(uniffi::Object)]
    pub struct KitInflater(Mutex<super::Inflater>);

    #[uniffi::export]
    impl KitInflater {
        #[uniffi::constructor]
        pub fn new() -> Arc<KitInflater> {
            Arc::new(KitInflater(Mutex::new(super::Inflater::default())))
        }

        /// A binary frame's JSON text; nil when the stream is broken.
        pub fn frame(&self, bytes: Vec<u8>) -> Option<String> {
            let mut inflater = self.0.lock().unwrap_or_else(|e| e.into_inner());
            inflater.frame(&bytes).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, FlushCompress};

    /// One frame as the server writes it.
    fn deflate(compress: &mut Compress, text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len() + 64);
        let start = compress.total_in();
        loop {
            let read = (compress.total_in() - start) as usize;
            if out.len() == out.capacity() {
                out.reserve(out.capacity());
            }
            compress
                .compress_vec(&text.as_bytes()[read..], &mut out, FlushCompress::Sync)
                .unwrap();
            let read = (compress.total_in() - start) as usize;
            if read == text.len() && out.len() < out.capacity() {
                break;
            }
        }
        assert!(out.ends_with(&TAIL));
        out.truncate(out.len() - TAIL.len());
        out
    }

    #[test]
    fn frames_continue_one_stream_and_repeats_cost_little() {
        let mut compress = Compress::new(Compression::default(), false);
        let mut inflater = Inflater::default();
        let topic = r#"{"type":"topic","topic":{"id":"t1","title":"Build the deltas","state":"working","stale_ms":0}}"#;
        let first = deflate(&mut compress, topic);
        assert_eq!(inflater.frame(&first).unwrap(), topic);
        let again = deflate(&mut compress, topic);
        assert!(
            again.len() * 4 < first.len(),
            "{} vs {}",
            again.len(),
            first.len()
        );
        assert_eq!(inflater.frame(&again).unwrap(), topic);
        // A frame far longer than its deflated form, and an empty one.
        let long = "x".repeat(200_000);
        let bytes = deflate(&mut compress, &long);
        assert!(bytes.len() < 2_000);
        assert_eq!(inflater.frame(&bytes).unwrap(), long);
        assert_eq!(inflater.frame(&deflate(&mut compress, "")).unwrap(), "");
    }

    /// Three busy minutes for one device, as the live link carried them on
    /// 2026-12-09: topic changes, plugin UI pages, event batches with prose,
    /// and listing replies, many much like one before.
    fn busy_minutes() -> Vec<String> {
        let prose = |seed: usize, words: usize| -> String {
            const WORDS: [&str; 12] = [
                "the", "worker", "reads", "each", "record", "again", "after", "a", "change", "of",
                "state", "listing",
            ];
            (0..words)
                .map(|i| WORDS[(seed * 7 + i * 5 + i / 3) % WORDS.len()])
                .collect::<Vec<_>>()
                .join(" ")
        };
        let history: String = (0..120)
            .map(|i| {
                format!(
                    r#"{{"id":"h{i}","title":"{}","provider":"claude","project":"vendetta","state":"exited","updated_ms":{},"conversation_key":"k{i:032}","muted":false,"kept":false,"ephemeral":false}}"#,
                    prose(i, 5),
                    1_800_000_000_000u64 + i as u64 * 1000
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let mut frames = Vec::new();
        for tick in 0..180usize {
            let state = if tick % 6 < 3 { "running" } else { "idle" };
            frames.push(format!(
                r#"{{"type":"topic","seq":{tick},"topic":{{"id":"t{}","title":"Build the deltas","state":"{state}","group":"g1","master":false,"manager":false,"read":"{}","created_ms":1800000000000,"muted":false,"kept":false,"ephemeral":false,"reload_pending":false,"turn_started_ms":{},"tools":{tick},"detail":"{}"}}}}"#,
                tick % 4,
                tick * 3,
                1_800_000_000_000u64 + tick as u64 * 1000,
                prose(tick, 6)
            ));
            if tick % 6 == 0 {
                frames.push(format!(
                    r#"{{"type":"ui","contributions":[{{"plugin":"resources","slot":"nav","id":"resources","title":"Resources","status":{{"text":"{}%","tone":"normal"}}}},{{"plugin":"forges","slot":"nav","id":"changes","title":"Changes","status":{{"text":"3"}}}}]}}"#,
                    20 + tick % 50
                ));
            }
            if tick % 10 == 0 {
                frames.push(format!(
                    r#"{{"type":"events","seq":{tick},"events":[{{"type":"message","message":{{"id":"m{tick}","topic":"t1","from":"agent","ts":{},"kind":"text","text":"{}"}}}}]}}"#,
                    1_800_000_000_000u64 + tick as u64 * 1000,
                    prose(tick, 120)
                ));
            }
            if tick % 45 == 0 {
                frames.push(format!(
                    r#"{{"type":"agents_result","request":"h{tick}","action":"history","ok":true,"value":{{"entries":[{history}]}}}}"#
                ));
            }
        }
        frames
    }

    /// What the stream costs a phone and the server against a deflate per
    /// frame: `cargo test -p vendetta-kit --release stream::tests::cost --
    /// --ignored --nocapture`, for tests/perf/nightly.py.
    #[test]
    #[ignore = "a benchmark"]
    fn cost() {
        use std::io::Write;
        use std::time::Instant;
        let frames = busy_minutes();
        let json: usize = frames.iter().map(String::len).sum();
        const RUNS: u32 = 20;
        let started = Instant::now();
        let mut streamed = Vec::new();
        for _ in 0..RUNS {
            let mut compress = Compress::new(Compression::default(), false);
            streamed = frames
                .iter()
                .map(|text| deflate(&mut compress, text))
                .collect::<Vec<_>>();
        }
        let deflate_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(RUNS);
        let started = Instant::now();
        for _ in 0..RUNS {
            let mut inflater = Inflater::default();
            for bytes in &streamed {
                inflater.frame(bytes).unwrap();
            }
        }
        let inflate_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(RUNS);
        let started = Instant::now();
        let mut single = Vec::new();
        for _ in 0..RUNS {
            single = frames
                .iter()
                .map(|text| {
                    let mut encoder =
                        flate2::write::DeflateEncoder::new(Vec::new(), Compression::default());
                    encoder.write_all(text.as_bytes()).unwrap();
                    encoder.finish().unwrap()
                })
                .collect::<Vec<_>>();
        }
        let single_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(RUNS);
        let started = Instant::now();
        for _ in 0..RUNS {
            for bytes in &single {
                let mut text = String::new();
                std::io::Read::read_to_string(
                    &mut flate2::read::DeflateDecoder::new(&bytes[..]),
                    &mut text,
                )
                .unwrap();
            }
        }
        let single_inflate_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(RUNS);
        let stream_bytes: usize = streamed.iter().map(Vec::len).sum();
        let single_bytes: usize = single.iter().map(Vec::len).sum();
        println!(
            "stream: {} frames, json {json} B, per-frame deflate {single_bytes} B, stream {stream_bytes} B",
            frames.len()
        );
        println!("benchmark stream deflate, 3 busy minutes: {deflate_ms:.3} ms");
        println!("benchmark stream inflate, 3 busy minutes: {inflate_ms:.3} ms");
        println!("benchmark per-frame deflate, 3 busy minutes: {single_ms:.3} ms");
        println!("benchmark per-frame inflate, 3 busy minutes: {single_inflate_ms:.3} ms");
        assert!(stream_bytes * 2 < single_bytes);
    }

    /// Writes fixtures/kit/stream.json, the busy minutes as the server sends
    /// them both ways, for the iOS kit's benchmark to inflate on a phone:
    /// `cargo test -p vendetta-kit stream::tests::write_fixture -- --ignored`.
    #[test]
    #[ignore = "writes a fixture"]
    fn write_fixture() {
        use std::io::Write;
        fn base64(bytes: &[u8]) -> String {
            const ABC: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
            for chunk in bytes.chunks(3) {
                let n = (u32::from(chunk[0]) << 16)
                    | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
                    | u32::from(*chunk.get(2).unwrap_or(&0));
                for i in 0..4 {
                    out.push(if i <= chunk.len() {
                        ABC[(n >> (18 - 6 * i)) as usize & 63] as char
                    } else {
                        '='
                    });
                }
            }
            out
        }
        let mut compress = Compress::new(Compression::default(), false);
        let frames: Vec<serde_json::Value> = busy_minutes()
            .iter()
            .map(|text| {
                let mut encoder =
                    flate2::write::DeflateEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(text.as_bytes()).unwrap();
                serde_json::json!({
                    "length": text.len(),
                    "stream": base64(&deflate(&mut compress, text)),
                    "alone": base64(&encoder.finish().unwrap()),
                })
            })
            .collect();
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/kit/stream.json"
        );
        let text = serde_json::to_string(&serde_json::json!({
            "about": "Three busy minutes of one device's app link, written by crates/kit/src/stream.rs (write_fixture): each frame deflated as the stream continues it, and alone.",
            "frames": frames,
        }))
        .unwrap();
        std::fs::write(path, text + "\n").unwrap();
    }

    #[test]
    fn a_broken_stream_fails() {
        let mut inflater = Inflater::default();
        assert!(inflater.frame(&[0xff, 0xff, 0xff, 0xff]).is_err());
    }
}
