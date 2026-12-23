//! A link's local channel streams, read by one thread: each line one of them
//! writes goes to the peer as a frame of its channel, in order, and its end
//! closes the channel. The thread runs while any stream is open.

use super::{Line, Link};
use rustix::net::{RecvFlags, recv};
use std::{
    collections::HashMap,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, Weak},
};
use vendetta_protocol::Frame;
use vendetta_protocol_rt::poller::{Event, Events, PollMode, Poller};

/// Bytes read from one stream before the others get their turn.
const TURN: usize = 1 << 20;

/// Whose stream it is, as its end closes its channel.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    /// A channel the peer opened, which this end serves.
    Served { c: u32 },
    /// A channel this end opened as a stream ([`Link::open_stream`]).
    Opened { c: u32, generation: u64 },
}

struct Stream {
    kind: Kind,
    stream: UnixStream,
    /// Read but not yet a whole line.
    partial: Vec<u8>,
}

#[derive(Default)]
struct State {
    streams: HashMap<u64, Stream>,
    next: u64,
    /// The reading thread runs.
    running: bool,
}

pub(super) struct Forwards {
    poller: Poller,
    state: Mutex<State>,
}

impl Forwards {
    pub(super) fn new() -> std::io::Result<Self> {
        Ok(Self {
            poller: Poller::new()?,
            state: Mutex::default(),
        })
    }

    /// Reads `stream` for `link` until it ends.
    pub(super) fn add(
        &self,
        link: &Arc<Link>,
        kind: Kind,
        stream: UnixStream,
    ) -> std::io::Result<()> {
        let mut state = self.state.lock().unwrap();
        let key = state.next;
        state.next += 1;
        self.poller
            .add(&stream, Event::readable(key as usize), PollMode::Level)?;
        state.streams.insert(
            key,
            Stream {
                kind,
                stream,
                partial: Vec::new(),
            },
        );
        if !state.running {
            let link = Arc::downgrade(link);
            vendetta_instance::Builder::new()
                .name("link channels".into())
                .spawn(move || run(&link))
                .inspect_err(|_| {
                    if let Some(stream) = state.streams.remove(&key) {
                        self.poller.delete(&stream.stream);
                    }
                })?;
            state.running = true;
        }
        Ok(())
    }

    /// Wakes the reading thread, to see whether its link is gone.
    pub(super) fn poke(&self) {
        self.poller.wake();
    }
}

fn run(link: &Weak<Link>) {
    let mut events = Events::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let Some(forwards) = link.upgrade().map(|link| link.forwards.clone()) else {
            return;
        };
        forwards.poller.wait(&mut events, None);
        let Some(link) = link.upgrade() else {
            return;
        };
        for event in events.iter() {
            let key = event.key as u64;
            let taken = forwards.state.lock().unwrap().streams.remove(&key);
            let Some(mut stream) = taken else { continue };
            match read(&link, &mut stream, &mut chunk) {
                Ok(true) => {
                    forwards.state.lock().unwrap().streams.insert(key, stream);
                }
                ended => {
                    forwards.poller.delete(&stream.stream);
                    link.ended(stream.kind, ended.err());
                }
            }
        }
        let mut state = forwards.state.lock().unwrap();
        if state.streams.is_empty() {
            state.running = false;
            return;
        }
    }
}

/// Sends each whole line `stream` has written; false at its end, and the
/// error that ended it.
fn read(link: &Link, stream: &mut Stream, chunk: &mut [u8]) -> Result<bool, String> {
    let c = match stream.kind {
        Kind::Served { c } | Kind::Opened { c, .. } => c,
    };
    let mut taken = 0;
    while taken < TURN {
        let read = match recv(&stream.stream, &mut *chunk, RecvFlags::DONTWAIT) {
            Ok((read, _)) => read,
            Err(error) => match error.kind() {
                std::io::ErrorKind::WouldBlock => return Ok(true),
                std::io::ErrorKind::Interrupted => continue,
                _ => return Err(std::io::Error::from(error).to_string()),
            },
        };
        if read == 0 {
            if stream.partial.is_empty() {
                return Ok(false);
            }
            return Err("Link ended inside a line".into());
        }
        taken += read;
        let mut start = 0;
        let bytes = &chunk[..read];
        while let Some(at) = bytes[start..].iter().position(|byte| *byte == b'\n') {
            let end = start + at;
            let line = if stream.partial.is_empty() {
                &bytes[start..end]
            } else {
                stream.partial.extend_from_slice(&bytes[start..end]);
                &stream.partial[..]
            };
            if line.len() > vendetta_link::MAX_LINE - 1 {
                return Err("Link line is too large".into());
            }
            if matches!(stream.kind, Kind::Served { .. })
                && !link.tells_outcomes()
                && let Some(error) = unknown_outcome(line)
            {
                // A peer that cannot read the flag reads a channel that ends
                // before its answer as uncertain.
                return Err(error);
            }
            if link.send_bytes(vendetta_link::frame_line(c, line)).is_err() {
                return Ok(false);
            }
            stream.partial.clear();
            start = end + 1;
        }
        stream.partial.extend_from_slice(&bytes[start..]);
        if stream.partial.len() > vendetta_link::MAX_LINE {
            return Err("Link line is too large".into());
        }
    }
    Ok(true)
}

/// The error `line` answers with, when it says its outcome is unknown.
fn unknown_outcome(line: &[u8]) -> Option<String> {
    const FLAG: &[u8] = br#""uncertain":true"#;
    if !line.windows(FLAG.len()).any(|part| part == FLAG) {
        return None;
    }
    match serde_json::from_slice(line) {
        Ok(Frame::Response {
            error,
            uncertain: true,
            ..
        }) => Some(error.unwrap_or_default()),
        _ => None,
    }
}

impl Link {
    /// A local stream of channel `kind` ended: its channel closes.
    fn ended(&self, kind: Kind, error: Option<String>) {
        match kind {
            Kind::Served { c } => {
                {
                    let mut served = self.served.lock().unwrap();
                    served.remove(&c);
                    self.channels.ended(c);
                }
                let _ = self.send(&Line::Closed { c, error });
            }
            Kind::Opened { c, generation } => {
                // Still this stream's: this end ends it. Gone, or the number another
                // stream's since: the peer or the link ended it first.
                let mut streams = self.streams.lock().unwrap();
                if streams.get(&c).is_some_and(|(at, _)| *at == generation) {
                    streams.remove(&c);
                    drop(streams);
                    let _ = self.send(&Line::Close { c });
                }
            }
        }
    }
}
