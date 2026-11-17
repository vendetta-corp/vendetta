//! One paired device's session: its handshake, then events and requests
//! until it closes or goes quiet.
use super::*;

/// What a client's first frame asked for.
pub(super) struct Handshake {
    /// Where it resumes from.
    pub(super) epoch: String,
    pub(super) cursor: u64,
    /// Content keys of messages it holds, for a snapshot to leave out.
    pub(super) known: HashSet<String>,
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
    } = handshake;
    let cursor = *cursor;
    socket.get_ref().set_read_timeout(Some(SLICE))?;
    let (first, missed, copies, mut cursor) = {
        let state = shared.hub.lock();
        match state.events_after(epoch, cursor) {
            Some(events) => {
                let welcome = wire::Welcome {
                    epoch: state.epoch.clone(),
                    seq: state.seq,
                    device: device.to_owned(),
                    features: shared.features(),
                };
                let copies = state.copies(&events, true);
                (wire::frame("welcome", &welcome), events, copies, state.seq)
            }
            None => {
                let snapshot = state.snapshot(device, shared.features(), known);
                (
                    wire::frame("snapshot", &snapshot),
                    Vec::new(),
                    std::collections::HashMap::new(),
                    state.seq,
                )
            }
        }
    };
    send(socket, &first)?;
    send_events(socket, &missed, cursor, &copies)?;
    send(socket, &ui::frame(shared))?;
    let lanes = shared.hub.lock().lanes_frame();
    if let Some(lanes) = lanes {
        send(socket, &lanes)?;
    }
    let mut epoch = shared.hub.lock().epoch.clone();
    let mut last_frame = Instant::now();
    let mut last_ping = Instant::now();
    let mut last_check = Instant::now();
    // Each pass waits on bounded reads, writes, and synchronous handling; a
    // longer call runs on its own thread.
    let heartbeat = vendetta_protocol::Heartbeat::new("App connection", CONNECTION_WATCH);
    while !shared.stop.load(Ordering::Acquire) {
        heartbeat.beat();
        match read_incoming(socket) {
            Ok(Incoming::Json(value)) => {
                last_frame = Instant::now();
                let reply = handle(shared, connection, device, &value);
                if let Some(reply) = reply {
                    send(socket, &reply)?;
                }
            }
            // A pong to the ping below is the peer answering: it is not idle,
            // though it may have nothing to say, as a background tab or a
            // client waiting on the server.
            Ok(Incoming::Alive) => last_frame = Instant::now(),
            Ok(Incoming::Nothing) => {}
            Err(error) => {
                if error.to_string() == "closed" {
                    return Ok(());
                }
                // Malformed JSON is reported; transport errors end the session.
                if error.downcast_ref::<serde_json::Error>().is_some()
                    || error.to_string() == "Invalid app message"
                {
                    send(
                        socket,
                        &json!({"type":"error","code":"invalid","message":"Invalid message"}),
                    )?;
                    continue;
                }
                return Err(error);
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
                let _ = send(
                    socket,
                    &json!({"type":"error","code":"unauthorized","message":"This device was revoked"}),
                );
                return Ok(());
            }
        }
        let (events, copies, direct, resync) = {
            let mut state = shared.hub.lock();
            if state.epoch != epoch {
                epoch = state.epoch.clone();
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
            match state.events_after(&epoch, cursor) {
                Some(events) => {
                    cursor = state.seq;
                    let copies = state.copies(&events, false);
                    (events, copies, direct, None)
                }
                None => {
                    cursor = state.seq;
                    let snapshot = state.snapshot(device, shared.features(), known);
                    (
                        Vec::new(),
                        std::collections::HashMap::new(),
                        direct,
                        Some(wire::frame("snapshot", &snapshot)),
                    )
                }
            }
        };
        if let Some(snapshot) = resync {
            send(socket, &snapshot)?;
        }
        send_events(socket, &events, cursor, &copies)?;
        for payload in direct {
            send(socket, &payload)?;
        }
        socket.flush()?;
    }
    Ok(())
}
