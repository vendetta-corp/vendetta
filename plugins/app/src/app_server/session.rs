//! One paired device's session: its handshake, then events and requests
//! until it closes or goes quiet.
use super::*;

/// What a client's first frame asked for.
pub(super) struct Handshake {
    /// Where it resumes from.
    pub(super) epoch: String,
    pub(super) cursor: u64,
    /// The messages it holds: transcript history among them is not sent again.
    pub(super) known: crate::app::Known,
    /// Frames after the first continue one deflate stream.
    pub(super) stream: bool,
}

pub(super) fn session(
    socket: &mut WebSocket<TcpStream>,
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    handshake: &Handshake,
) -> Result<()> {
    let Handshake {
        epoch,
        cursor,
        known,
        stream,
    } = handshake;
    let features = || wire::Features {
        deflate_stream: *stream,
        ..shared.features()
    };
    // The first frame goes as every client reads it; it says whether the stream follows.
    let mut out = Sender::new(false);
    let cursor = *cursor;
    socket.get_ref().set_read_timeout(Some(SLICE))?;
    let waker = shared.hub.lock().wakers.register(connection)?;
    let _registered = Registered(shared, connection);
    let (first, missed, copies, mut cursor, mut epoch) = {
        let mut state = shared.hub.lock();
        state.flush_list();
        match state.events_after(epoch, cursor) {
            Some(events) => {
                let events = state.without_known(events, known);
                let welcome = wire::Welcome {
                    epoch: state.epoch.clone(),
                    seq: state.seq,
                    device: device.to_owned(),
                    features: features(),
                    harnesses: state.harnesses.clone(),
                    workers: state.workers.clone(),
                    self_worker: state.worker_id.clone(),
                    coordinator_web: state.coordinator_web.clone(),
                    list: state.chat_list().clone(),
                };
                let copies = state.copies(&events, true);
                (
                    wire::frame("welcome", &welcome).to_string(),
                    events,
                    copies,
                    state.seq,
                    state.epoch.clone(),
                )
            }
            None => {
                let snapshot = state.snapshot_text(device, features(), known);
                (
                    snapshot,
                    Vec::new(),
                    std::collections::HashMap::new(),
                    state.seq,
                    state.epoch.clone(),
                )
            }
        }
    };
    out.1 = shared.hub.lock().live_diffs(connection);
    out.text(socket, first)?;
    if *stream {
        let diffs = out.1;
        out = Sender::new(true);
        out.1 = diffs;
    }
    out.events(socket, &missed, cursor, &copies)?;
    out.send(socket, &ui::frame(shared))?;
    // The device's sends lost in a restart, told once per time some were found.
    let mut lost_told = None;
    let mut last_frame = Instant::now();
    let mut last_ping = Instant::now();
    let mut last_check = Instant::now();
    // Each pass waits on bounded reads, writes, and synchronous handling; a
    // longer call runs on its own thread.
    let heartbeat = vendetta_protocol_rt::Heartbeat::new("App connection", CONNECTION_WATCH);
    // The handshake may have left frames read and not yet taken.
    let mut readable = true;
    while !shared.stop.load(Ordering::Acquire) {
        heartbeat.beat();
        // Every frame that has arrived, until a read finds none.
        while readable {
            match read_incoming(socket) {
                Ok(Incoming::Json(value)) => {
                    last_frame = Instant::now();
                    // One of many read at once, each asking the worker for itself.
                    heartbeat.beat();
                    let reply =
                        vendetta_protocol_rt::deadline::by(last_frame + frame_time(), || {
                            handle(shared, connection, device, &value)
                        });
                    // A reply to the same burst follows what the frame just set.
                    out.1 = shared.hub.lock().live_diffs(connection);
                    if let Some(reply) = reply {
                        out.send(socket, &reply)?;
                    }
                }
                // A pong to the ping below is the peer answering: it is not idle,
                // though it may have nothing to say, as a background tab or a
                // client waiting on the server.
                Ok(Incoming::Alive) => last_frame = Instant::now(),
                Ok(Incoming::Nothing) => readable = false,
                Err(error) => {
                    if error.to_string() == "closed" {
                        return Ok(());
                    }
                    // Malformed JSON is reported; transport errors end the session.
                    if error.downcast_ref::<serde_json::Error>().is_some()
                        || error.to_string() == "Invalid app message"
                    {
                        out.send(
                            socket,
                            &refusal(wire::ErrorCode::Invalid, "Invalid message"),
                        )?;
                        continue;
                    }
                    return Err(error);
                }
            }
        }
        if last_frame.elapsed() > shared.idle {
            bail!("Idle app connection");
        }
        if last_ping.elapsed() > PING {
            socket.send(Message::Ping(Vec::new().into()))?;
            last_ping = Instant::now();
        }
        if last_check.elapsed() > REVALIDATE {
            last_check = Instant::now();
            if !shared
                .store
                .read()?
                .devices
                .iter()
                .any(|record| record.id == device)
            {
                let _ = out.send(
                    socket,
                    &refusal(wire::ErrorCode::Unauthorized, "This device was revoked"),
                );
                return Ok(());
            }
        }
        let (events, copies, direct, resync) = {
            let mut state = shared.hub.lock();
            state.flush_list();
            if state.epoch != epoch {
                // The chats it may show changed: it takes them all anew.
                epoch = state.epoch.clone();
                cursor = u64::MAX;
            }
            let direct: Vec<Value> = {
                let mut mine = Vec::new();
                state.direct.retain(|item| {
                    if item.connection == connection {
                        mine.push(item.payload.clone());
                        false
                    } else {
                        true
                    }
                });
                mine
            };
            let direct: Vec<Value> = direct
                .into_iter()
                .flat_map(|payload| super::handle::when_sent(&mut state, connection, payload))
                .collect();
            let direct = direct.into_iter();
            let direct: Vec<Value> = direct
                .map(|payload| state.page_without_known(payload, known))
                .collect();
            out.1 = state.live_diffs(connection);
            match state.events_after(&epoch, cursor) {
                Some(mut events) => {
                    cursor = state.seq;
                    events = state.without_known(events, known);
                    let copies = state.copies(&events, false);
                    // In command mode, other chats' alerts play no sound here.
                    if state.in_command(connection) {
                        for event in &mut events {
                            if let Some(quiet) =
                                crate::app::without_alert(event, |topic| state.master_chat(topic))
                            {
                                *event = Arc::new(quiet);
                            }
                        }
                    }
                    (events, copies, direct, None)
                }
                None => {
                    cursor = state.seq;
                    let snapshot = state.snapshot_text(device, features(), known);
                    (
                        Vec::new(),
                        std::collections::HashMap::new(),
                        direct,
                        Some(snapshot),
                    )
                }
            }
        };
        if let Some(snapshot) = resync {
            out.text(socket, snapshot)?;
        }
        out.events(socket, &events, cursor, &copies)?;
        for payload in direct {
            out.send(socket, &payload)?;
        }
        let lost = {
            let state = shared.hub.lock();
            (lost_told != Some(state.lost_sends))
                .then(|| {
                    lost_told = Some(state.lost_sends);
                    state.lost_frame(device)
                })
                .flatten()
        };
        if let Some(lost) = lost {
            out.send(socket, &lost)?;
        }
        socket.flush()?;
        let (input, output) = wait(socket.get_ref(), &waker, WAIT)?;
        readable = input;
        if output {
            crate::app::drain_waker(&waker);
            // Events come in bursts, a turn's progress or a listing's
            // changes: a moment's wait sends them as one deflated frame.
            // A reply goes at once, also one queued while it waits: an event
            // a call emits just before its reply (list_projects' `projects`)
            // would otherwise hold the reply for the whole wait.
            let replying = || {
                shared
                    .hub
                    .lock()
                    .direct
                    .iter()
                    .any(|item| item.connection == connection)
            };
            let until = Instant::now() + COALESCE;
            while !replying() {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                let (input, more) = wait(socket.get_ref(), &waker, left)?;
                if more {
                    crate::app::drain_waker(&waker);
                }
                if input {
                    readable = true;
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Takes a session's waker away when it ends.
struct Registered<'a>(&'a Shared, u64);

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        self.0.hub.lock().wakers.remove(self.1);
    }
}

/// Waits until the device sent something or the hub has output, at most
/// `limit`: whether the socket and the waker are ready.
fn wait(socket: &TcpStream, waker: &std::os::fd::OwnedFd, limit: Duration) -> Result<(bool, bool)> {
    use std::os::fd::AsRawFd;
    let mut fds = [
        libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: waker.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // Rounded up: a wait of under a millisecond still waits.
    let millis = i32::try_from(limit.as_micros().div_ceil(1000)).unwrap_or(i32::MAX);
    // SAFETY: two initialized pollfds that live across the call.
    let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, millis) };
    if ready < 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::Interrupted {
            return Ok((false, false));
        }
        return Err(error.into());
    }
    Ok((fds[0].revents != 0, fds[1].revents != 0))
}
