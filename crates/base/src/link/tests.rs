//! Tests for [`super::Link`], [`super::Calls`], channels, streams, and resumable pipes.

use super::*;
use crate::park::Pool;
use serde_json::json;
use std::{
    io::{BufReader, Read},
    time::Instant,
};

/// Two ends joined in memory: what one queues, the other receives.
fn pump(lines: Lines, to: Arc<Link>) {
    vendetta_instance::spawn(move || {
        while let Some(line) = lines.recv() {
            let line = Line::parse(&line).unwrap();
            let _ = to.received(line);
        }
    });
}

/// Channels served in-process, as the coordinator serves them.
fn calls() -> Arc<Calls> {
    capped_calls(16)
}

/// [`calls`], answering `most` calls at once.
fn capped_calls(most: usize) -> Arc<Calls> {
    let pool = |name, most| {
        Pool::new(
            name,
            Duration::from_secs(1),
            0,
            4,
            Duration::from_millis(2),
            most,
            false,
        )
    };
    Calls::start(
        "test calls",
        pool("test reading", usize::MAX),
        pool("test answering", most),
    )
    .unwrap()
}

fn end(side: Side, name: &'static str, events: SyncSender<Event>) -> (Arc<Link>, Lines) {
    let calls = calls();
    let handle: Arc<Handler> = Arc::new(move |method: &str, params| {
        Ok(json!({"answered_by": name, "method": method, "params": params}))
    });
    Link::new(
        side,
        Box::new(move || {
            let (near, far) = UnixStream::pair()?;
            calls.serve(far, handle.clone())?;
            Ok(near)
        }),
        Box::new(move |event| {
            let _ = events.send(event);
        }),
    )
}

/// This process's threads named `name`.
fn threads_named(name: &str) -> usize {
    std::fs::read_dir("/proc/self/task")
        .unwrap()
        .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
        .filter(|comm| comm.trim_end() == name)
        .count()
}

/// A request frame, as a channel's peer writes it.
fn request(id: u64, method: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let request = Frame::Request {
        id,
        method: method.into(),
        params: json!({}),
    };
    vendetta_protocol::write_frame(&mut bytes, &request).unwrap();
    bytes
}

/// The next answer on `stream`: its id and the method it answered.
fn answer(stream: &mut BufReader<UnixStream>) -> (u64, Value) {
    match vendetta_protocol::read_frame(stream).unwrap() {
        Some(Frame::Response { id, result, .. }) => {
            let result = result.unwrap();
            (id, result.get("method").cloned().unwrap_or(result))
        }
        other => panic!("unexpected {other:?}"),
    }
}

/// A channel to `calls`, whose reads give up after 10 s.
fn channel(calls: &Calls, handle: &Arc<Handler>) -> BufReader<UnixStream> {
    let (near, far) = UnixStream::pair().unwrap();
    near.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    calls.serve(far, handle.clone()).unwrap();
    BufReader::new(near)
}

/// A handler whose `slow` calls wait to be released (10 s at most).
fn held() -> (Arc<Handler>, mpsc::Sender<()>) {
    let (release, released) = mpsc::channel::<()>();
    let released = Arc::new(Mutex::new(released));
    let handle: Arc<Handler> = Arc::new(move |method: &str, _| {
        if method == "slow" {
            let waited = released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10));
            anyhow::ensure!(waited.is_ok(), "never released");
        }
        Ok(json!({"method": method}))
    });
    (handle, release)
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "counts this process's threads in /proc"
)]
fn idle_channels_hold_no_thread_and_a_slow_call_holds_up_none_behind_it() {
    let calls = calls();
    let (handle, release) = held();
    let mut channels: Vec<_> = (0..50).map(|_| channel(&calls, &handle)).collect();
    for channel in &mut channels {
        channel.get_mut().write_all(&request(1, "quick")).unwrap();
        assert_eq!(answer(channel), (1, json!("quick")));
    }
    // Two slow calls, one on a channel that asks again behind it, in
    // one write: the quick ones are answered while they wait.
    let both = [request(2, "slow"), request(3, "quick")].concat();
    channels[0].get_mut().write_all(&both).unwrap();
    channels[1]
        .get_mut()
        .write_all(&request(2, "slow"))
        .unwrap();
    assert_eq!(answer(&mut channels[0]), (3, json!("quick")));
    channels[2]
        .get_mut()
        .write_all(&request(2, "quick"))
        .unwrap();
    assert_eq!(answer(&mut channels[2]), (2, json!("quick")));
    release.send(()).unwrap();
    release.send(()).unwrap();
    assert_eq!(answer(&mut channels[0]), (2, json!("slow")));
    assert_eq!(answer(&mut channels[1]), (2, json!("slow")));
    // 50 idle channels: the poller and a few threads, never one each.
    let threads = threads_named("test answering") + threads_named("test reading");
    assert!(threads <= 8, "{threads} threads for 50 idle channels");
    assert_eq!(calls.len(), 50);
    drop(channels);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !calls.is_empty() {
        assert!(Instant::now() < deadline, "the channels never ended");
        std::thread::sleep(Duration::from_millis(10));
    }
    calls.close();
}

#[test]
fn a_full_calls_pool_still_reads_every_channel_and_answers_hello() {
    let calls = capped_calls(2);
    let (handle, release) = held();
    let mut channels: Vec<_> = (0..3).map(|_| channel(&calls, &handle)).collect();
    // Two slow calls fill the pool; a third call waits for one.
    for channel in &mut channels[..2] {
        channel.get_mut().write_all(&request(1, "slow")).unwrap();
    }
    channels[2]
        .get_mut()
        .write_all(&request(1, "quick"))
        .unwrap();
    // Another channel's hello is read and answered all the same.
    let mut late = channel(&calls, &handle);
    late.get_mut().write_all(&request(1, "hello")).unwrap();
    let (id, hello) = answer(&mut late);
    assert_eq!(
        (id, &hello["protocol"]),
        (1, &json!(vendetta_protocol::PROTOCOL))
    );
    release.send(()).unwrap();
    release.send(()).unwrap();
    assert_eq!(answer(&mut channels[2]), (1, json!("quick")));
    for channel in &mut channels[..2] {
        assert_eq!(answer(channel), (1, json!("slow")));
    }
    calls.close();
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "counts this process's threads in /proc"
)]
fn one_thread_per_link_reads_every_channel_and_ends_with_them() {
    let (to_worker, _worker_events) = mpsc::sync_channel(8);
    let (to_coordinator, _coordinator_events) = mpsc::sync_channel(8);
    let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
    let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
    pump(worker_out, coordinator.clone());
    pump(coordinator_out, worker.clone());
    let mut streams = Vec::new();
    for _ in 0..20 {
        let stream = coordinator.open_stream().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        streams.push((BufReader::new(stream.try_clone().unwrap()), stream));
    }
    // Each asks in turn, and again, answered on its own channel.
    for round in 0..2 {
        for (index, (reader, writer)) in streams.iter_mut().enumerate() {
            let id = (round * 100 + index) as u64;
            let frame = Frame::Request {
                id,
                method: "hello".into(),
                params: json!({}),
            };
            vendetta_protocol::write_frame(writer, &frame).unwrap();
            let Some(Frame::Response { id: answered, .. }) =
                vendetta_protocol::read_frame(reader).unwrap()
            else {
                panic!("no response");
            };
            assert_eq!(answered, id);
        }
    }
    // The worker's end serves 20 channels, the coordinator's has 20 streams: one reader each.
    assert_eq!(threads_named("link channels"), 2);
    drop(streams);
    let deadline = Instant::now() + Duration::from_secs(5);
    while threads_named("link channels") > 0 {
        assert!(
            Instant::now() < deadline,
            "the readers outlived their channels"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(coordinator.streams.lock().unwrap().is_empty());
}

#[test]
fn an_opened_stream_carries_frames_both_ways_and_ends_with_its_channel() {
    let (to_worker, _worker_events) = mpsc::sync_channel(8);
    let (to_coordinator, _coordinator_events) = mpsc::sync_channel(8);
    let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
    let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
    pump(worker_out, coordinator.clone());
    pump(coordinator_out, worker.clone());
    let stream = coordinator.open_stream().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut writer = stream.try_clone().unwrap();
    for (id, method) in [(1, "hello"), (2, "list_agents")] {
        let frame = Frame::Request {
            id,
            method: method.into(),
            params: json!({}),
        };
        vendetta_protocol::write_frame(&mut writer, &frame).unwrap();
        let Some(Frame::Response { id: answered, .. }) =
            vendetta_protocol::read_frame(&mut reader).unwrap()
        else {
            panic!("no response");
        };
        assert_eq!(answered, id);
    }
    // The link's end ends the stream.
    coordinator.close();
    assert!(
        vendetta_protocol::read_frame(&mut reader)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_number_used_again_belongs_to_the_new_stream_alone() {
    let (to_worker, _worker_events) = mpsc::sync_channel(8);
    let (to_coordinator, _coordinator_events) = mpsc::sync_channel(8);
    let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
    let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
    pump(worker_out, coordinator.clone());
    pump(coordinator_out, worker.clone());
    let first = coordinator.open_stream().unwrap();
    let c = *coordinator.streams.lock().unwrap().keys().next().unwrap();
    // Once it answers, the peer has the channel open.
    first
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let hello = Frame::Request {
        id: 1,
        method: "hello".into(),
        params: json!({}),
    };
    vendetta_protocol::write_frame(&mut first.try_clone().unwrap(), &hello).unwrap();
    vendetta_protocol::read_frame(&mut BufReader::new(first.try_clone().unwrap())).unwrap();
    // The peer ends it first; the number is free, and the next stream takes it.
    worker.received(Line::Close { c }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while coordinator.streams.lock().unwrap().contains_key(&c) {
        assert!(Instant::now() < deadline, "the peer's end did not arrive");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Its stream goes before its number is free: until then the next ones take others.
    let mut others = Vec::new();
    let second = loop {
        let next = coordinator.open_stream().unwrap();
        if coordinator.streams.lock().unwrap().contains_key(&c) {
            break next;
        }
        assert!(Instant::now() < deadline, "the number was not let go");
        others.push(next);
        std::thread::sleep(Duration::from_millis(10));
    };
    drop(first);
    second
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut writer = second.try_clone().unwrap();
    let mut reader = BufReader::new(second);
    // The first stream's end, however late, leaves the second working.
    // sleep-ok: a window for the first stream's late end, which must leave the second working.
    std::thread::sleep(Duration::from_millis(100));
    let frame = Frame::Request {
        id: 7,
        method: "hello".into(),
        params: json!({}),
    };
    vendetta_protocol::write_frame(&mut writer, &frame).unwrap();
    let Some(Frame::Response { id, .. }) = vendetta_protocol::read_frame(&mut reader).unwrap()
    else {
        panic!("no response");
    };
    assert_eq!(id, 7);
}

#[test]
fn either_end_opens_channels_and_calls_the_other() {
    let (to_worker, worker_events) = mpsc::sync_channel(8);
    let (to_coordinator, coordinator_events) = mpsc::sync_channel(8);
    let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
    let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
    pump(worker_out, coordinator.clone());
    pump(coordinator_out, worker.clone());
    let mut up = worker.lease().unwrap();
    let mut down = coordinator.lease().unwrap();
    let answer = up
        .call("fleet_list", json!({"x": 1}), Duration::from_secs(5))
        .unwrap();
    assert_eq!(answer["answered_by"], "coordinator");
    assert_eq!(answer["params"], json!({"x": 1}));
    let answer = down
        .call("list_agents", json!({}), Duration::from_secs(5))
        .unwrap();
    assert_eq!(answer["answered_by"], "worker");
    // Many at once, each on its own channel.
    let calls: Vec<_> = (0..8)
        .map(|n| {
            let worker = worker.clone();
            vendetta_instance::spawn(move || {
                worker
                    .lease()
                    .unwrap()
                    .call("m", json!({"n": n}), Duration::from_secs(5))
                    .unwrap()["params"]["n"]
                    .clone()
            })
        })
        .collect();
    let mut seen: Vec<i64> = calls
        .into_iter()
        .map(|c| c.join().unwrap().as_i64().unwrap())
        .collect();
    seen.sort_unstable();
    assert_eq!(seen, (0..8).collect::<Vec<_>>());
    worker.event(&Event::Agents);
    coordinator.event(&Event::History);
    assert_eq!(
        coordinator_events
            .recv_timeout(Duration::from_secs(5))
            .unwrap(),
        Event::Agents
    );
    assert_eq!(
        worker_events.recv_timeout(Duration::from_secs(5)).unwrap(),
        Event::History
    );
    // A closed link fails what waits, and refuses what comes.
    coordinator.close();
    assert!(
        down.call("list_agents", json!({}), Duration::from_secs(5))
            .is_err()
    );
    assert!(coordinator.lease().is_err());
}

/// A lease dropped gives its channel's number to the next one at once, whose
/// calls are its own.
#[test]
fn a_dropped_lease_ends_no_call_of_the_next_on_its_channel() {
    let (none, _heard) = mpsc::sync_channel(8);
    let (a, from_a) = end(Side::Dialer, "a", none.clone());
    let (b, from_b) = end(Side::Listener, "b", none);
    pump(from_a, b.clone());
    pump(from_b, a.clone());
    let failed: Vec<String> = std::thread::scope(|scope| {
        let callers: Vec<_> = (0..16)
            .map(|_| {
                scope.spawn(|| {
                    let call = || a.lease()?.call("ask", json!({}), Duration::from_secs(10));
                    (0..200)
                        .filter_map(|_| call().err())
                        .map(|error| format!("{error:#}"))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        (callers.into_iter())
            .flat_map(|caller| caller.join().unwrap())
            .collect()
    });
    assert_eq!(failed, Vec::<String>::new());
}

#[test]
fn a_pipe_carries_a_connection_to_the_peers_socket_until_the_link_ends() {
    use std::os::unix::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("proxy.sock");
    let listener = UnixListener::bind(&path).unwrap();
    vendetta_instance::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            vendetta_instance::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let _ = std::io::copy(&mut stream, &mut writer);
            });
        }
    });
    let (to_worker, _worker_events) = mpsc::sync_channel(8);
    let (to_coordinator, _coordinator_events) = mpsc::sync_channel(8);
    let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
    let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
    // The coordinator joins each pipe the worker names to its socket, as
    // `serve.rs` does for `connect`.
    {
        let coordinator = coordinator.clone();
        let path = path.clone();
        vendetta_instance::spawn(move || {
            while let Some(line) = worker_out.recv() {
                match Line::parse(&line).unwrap() {
                    Line::Other(Own::Connect {
                        s, target, socket, ..
                    }) => coordinator.join_pipe(
                        s,
                        (target == "host" && socket == "claude.sock").then(|| path.clone()),
                    ),
                    line => {
                        let _ = coordinator.received(line);
                    }
                }
            }
        });
    }
    pump(coordinator_out, worker.clone());
    let clients: Vec<_> = (0..8)
        .map(|n| {
            let (client, near) = UnixStream::pair().unwrap();
            worker.open_pipe("host", "claude.sock", near).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let sent = vec![n as u8; 300 * 1024];
            let mut writer = client.try_clone().unwrap();
            let body = sent.clone();
            vendetta_instance::spawn(move || writer.write_all(&body).unwrap());
            let mut echoed = vec![0; sent.len()];
            (&client).read_exact(&mut echoed).unwrap();
            assert!(echoed == sent, "connection {n} got other bytes back");
            client
        })
        .collect();
    assert_eq!(worker.pipes(), 8);
    // A socket the peer has none of: refused, the client sees its end.
    let (refused, near) = UnixStream::pair().unwrap();
    worker.open_pipe("host", "other.sock", near).unwrap();
    refused
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    assert_eq!((&refused).read(&mut [0; 1]).unwrap(), 0);
    // The link ends: every connection ends with it, on both ends.
    worker.close();
    coordinator.close();
    for client in &clients {
        let mut rest = Vec::new();
        assert_eq!((&*client).read_to_end(&mut rest).unwrap(), 0);
    }
    assert_eq!((worker.pipes(), coordinator.pipes()), (0, 0));
    let (_late, near) = UnixStream::pair().unwrap();
    assert!(worker.open_pipe("host", "claude.sock", near).is_err());
}

/// A worker's own link failing before its call went is the coordinator out of
/// reach, whether it had ended, ended during the channel's hello, or gave none.
#[test]
fn a_call_that_never_went_says_the_coordinator_is_unreachable() {
    let instance = vendetta_instance::Instance::new("unsent");
    let _entered = instance.enter();
    let asked = |link: &Arc<Link>| {
        let error = ask(link, "fleet_call", json!({}), Duration::from_secs(10)).unwrap_err();
        assert!(error.is::<Unsent>(), "{error:#}");
        format!("{error:#}")
    };
    // Nothing takes its lines, as on a link whose other end stopped.
    let (none, _heard) = mpsc::sync_channel(8);
    let (link, lines) = end(Side::Dialer, "a", none);
    std::thread::scope(|scope| {
        let during = vendetta_instance::scoped(scope, || asked(&link));
        // Its channel's opening, and its hello.
        for _ in 0..2 {
            lines.recv().unwrap();
        }
        link.close();
        let said = during.join().unwrap();
        assert_eq!(
            said,
            "coordinator_unreachable: The coordinator's link ended"
        );
    });
    assert_eq!(asked(&link), "coordinator_unreachable: the link is down");
    let (none, _heard) = mpsc::sync_channel(8);
    let (silent, asked_of) = end(Side::Dialer, "a", none);
    let late = "coordinator_unreachable: The other side did not answer in time";
    // One with no time left to wait says nothing of the other end.
    let soon = Instant::now() + Duration::from_millis(1);
    let hurried = vendetta_protocol_rt::deadline::by(soon, || asked(&silent));
    assert_eq!(hurried, late);
    assert!(!silent.hangs());
    instance.set_var("VENDETTA_TEST_LINK_HELLO_MS", "1");
    assert_eq!(asked(&silent), late);
    // Hung, it is asked nothing more until it is heard again.
    instance.set_var("VENDETTA_TEST_LINK_HELLO_MS", "600000");
    while asked_of.try_recv().is_some() {}
    assert_eq!(asked(&silent), late);
    assert!(asked_of.try_recv().is_none());
    silent.hear();
    assert!(!silent.hangs());
}

#[test]
fn a_peer_slow_to_read_closes_the_link_at_the_byte_bound_not_only_the_line_bound() {
    let (link, lines) = Link::bounded(
        Side::Listener,
        Box::new(|| bail!("no channels here")),
        Box::new(|_| {}),
        1000,
    );
    link.send_bytes(vec![b'x'; 600]).unwrap();
    // Taken by the link's thread: its bytes no longer count.
    assert_eq!(lines.try_recv().map(|line| line.len()), Some(600));
    link.send_bytes(vec![b'x'; 600]).unwrap();
    // Two lines, far under the line bound, past the byte bound.
    let error = link.send_bytes(vec![b'x'; 600]).unwrap_err();
    assert!(error.to_string().contains("stopped reading"), "{error}");
    assert!(link.closed());
}

#[test]
fn resumable_pipes_survive_link_replacement_over_wire() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claude.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    vendetta_instance::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            vendetta_instance::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let _ = std::io::copy(&mut stream, &mut writer);
                let _ = writer.shutdown(std::net::Shutdown::Write);
            });
        }
    });

    let wire_pump = |link: Arc<Link>,
                     out: Lines,
                     path: PathBuf,
                     held: Arc<Mutex<HashMap<String, SuspendedPipe>>>| {
        vendetta_instance::spawn(move || {
            while let Some(line) = out.recv() {
                match Line::parse(&line).unwrap() {
                    Line::Other(Own::Connect {
                        s,
                        target,
                        socket,
                        id,
                    }) => link.join_pipe_resumable(
                        s,
                        id,
                        &target,
                        &socket,
                        (target == "host" && socket == "claude.sock").then(|| path.clone()),
                    ),
                    Line::Other(Own::ResumePipe {
                        s,
                        id,
                        rx_written,
                        wrote_eof,
                    }) => {
                        if let Some(pipe) = held.lock().unwrap().remove(&id) {
                            link.resume_accepted(s, pipe, rx_written, wrote_eof);
                        } else {
                            link.refuse_pipe(s, "missing");
                        }
                    }
                    Line::Other(Own::ResumedPipe {
                        s,
                        rx_written,
                        wrote_eof,
                    }) => link.finish_resume_open(s, rx_written, wrote_eof),
                    line => {
                        let _ = link.received(line);
                    }
                }
            }
        });
    };

    let (to_worker1, _) = mpsc::sync_channel(8);
    let (to_coord1, _) = mpsc::sync_channel(8);
    let (worker1, worker_out1) = end(Side::Dialer, "worker1", to_worker1);
    let (coord1, coord_out1) = end(Side::Listener, "coord1", to_coord1);
    let held = Arc::new(Mutex::new(HashMap::new()));
    wire_pump(coord1.clone(), worker_out1, path.clone(), held.clone());
    wire_pump(worker1.clone(), coord_out1, path.clone(), held.clone());

    let (client, near) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    worker1.open_pipe("host", "claude.sock", near).unwrap();
    let part1 = vec![0x41u8; 160 * 1024];
    (&client).write_all(&part1).unwrap();
    let mut got1 = vec![0u8; part1.len()];
    (&client).read_exact(&mut got1).unwrap();
    assert_eq!(got1, part1);

    let w_suspended = worker1.suspend();
    let c_suspended = coord1.suspend();
    assert_eq!(w_suspended.len(), 1);
    assert_eq!(c_suspended.len(), 1);
    for pipe in c_suspended {
        held.lock().unwrap().insert(pipe.id.clone(), pipe);
    }

    let (to_worker2, _) = mpsc::sync_channel(8);
    let (to_coord2, _) = mpsc::sync_channel(8);
    let (worker2, worker_out2) = end(Side::Dialer, "worker2", to_worker2);
    let (coord2, coord_out2) = end(Side::Listener, "coord2", to_coord2);
    wire_pump(coord2.clone(), worker_out2, path.clone(), held.clone());
    wire_pump(worker2.clone(), coord_out2, path.clone(), held.clone());
    worker2.resume_pipes(w_suspended);

    let part2 = vec![0x5au8; 256 * 1024];
    (&client).write_all(&part2).unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    let mut got2 = Vec::new();
    (&client).read_to_end(&mut got2).unwrap();
    assert_eq!(got2, part2);
    worker2.close();
    coord2.close();
}

#[test]
fn overflow_with_resumable_pipes_suspends_instead_of_closing() {
    let (link, _lines) = Link::bounded(
        Side::Dialer,
        Box::new(|| bail!("no channels here")),
        Box::new(|_| {}),
        1000,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sock");
    let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let (_client, near) = UnixStream::pair().unwrap();
    link.open_pipe("host", "claude.sock", near).unwrap();
    link.send_bytes(vec![b'x'; 600]).unwrap();
    let err = link.send_bytes(vec![b'x'; 600]).unwrap_err();
    assert!(err.to_string().contains("stopped reading"), "{err}");
    assert!(link.closed());
    let suspended = link.suspend();
    assert_eq!(
        suspended.len(),
        1,
        "overflow should preserve resumable pipe"
    );
}

#[test]
fn protocol_6_peer_gets_plain_connect_and_no_resume_lines() {
    let (to_worker, _) = mpsc::sync_channel(8);
    let (worker, out) = end(Side::Dialer, "worker-6", to_worker);
    worker.agreed(6);
    let (_client, near) = UnixStream::pair().unwrap();
    worker.open_pipe("host", "claude.sock", near).unwrap();
    let line = String::from_utf8(out.recv().unwrap()).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert!(
        parsed["connect"].get("id").is_none(),
        "protocol 6 Connect must not emit id field: {line}"
    );
    let welcome_v6 = String::from_utf8(
        Line::Other(Own::Welcome {
            worker_id: "0123456789abcdef".into(),
            build: vendetta_protocol::BuildInfo::default(),
            master: None,
            proxies: Default::default(),
            protocol: None,
        })
        .to_vec()
        .unwrap(),
    )
    .unwrap();
    let v6_json: serde_json::Value = serde_json::from_str(&welcome_v6).unwrap();
    assert!(
        v6_json["welcome"].get("protocol").is_none(),
        "protocol 6 Welcome must omit protocol field: {welcome_v6}"
    );
    assert!(worker.suspend().is_empty());
}

/// Requests through two links' pipes, one at a time, each on a pipe of
/// its own to a server that answers 64 bytes once the request ended: p50
/// and p99. `cargo test --release -p vendetta-base pipe_requests_bench -- --ignored --nocapture`.
#[test]
#[ignore]
fn pipe_requests_bench() {
    use std::os::unix::net::UnixListener;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("proxy.sock");
    let listener = UnixListener::bind(&path).unwrap();
    vendetta_instance::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            vendetta_instance::spawn(move || {
                let _ = std::io::copy(&mut &stream, &mut std::io::sink());
                let _ = (&stream).write_all(&[2u8; 64]);
            });
        }
    });
    let (to_worker, _worker_events) = mpsc::sync_channel(8);
    let (to_coordinator, _coordinator_events) = mpsc::sync_channel(8);
    let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
    let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
    {
        let coordinator = coordinator.clone();
        let path = path.clone();
        vendetta_instance::spawn(move || {
            while let Some(line) = worker_out.recv() {
                match Line::parse(&line).unwrap() {
                    Line::Other(Own::Connect { s, .. }) => {
                        coordinator.join_pipe(s, Some(path.clone()))
                    }
                    line => {
                        let _ = coordinator.received(line);
                    }
                }
            }
        });
    }
    pump(coordinator_out, worker.clone());
    for (size, count) in [(1 << 10, 1000), (64 << 10, 1000), (4 << 20, 100)] {
        let body = vec![1u8; size];
        let mut times = Vec::new();
        for _ in 0..count {
            let at = Instant::now();
            let (client, near) = UnixStream::pair().unwrap();
            worker.open_pipe("host", "claude.sock", near).unwrap();
            (&client).write_all(&body).unwrap();
            client.shutdown(std::net::Shutdown::Write).unwrap();
            let mut answer = Vec::new();
            (&client).read_to_end(&mut answer).unwrap();
            assert_eq!(answer.len(), 64);
            times.push(at.elapsed());
        }
        times.sort();
        println!(
            "BENCH link request {} KiB: p50 {} us, p99 {} us",
            size >> 10,
            times[times.len() / 2].as_micros(),
            times[times.len() * 99 / 100].as_micros()
        );
    }
}

/// A worker whose connections are numbered as they open, linked to a coordinator.
struct Numbered {
    coordinator: Arc<Link>,
    /// The number of each connection a call came on, and the caller it names.
    came: Arc<Mutex<Vec<(usize, String)>>>,
    open: Open,
}

/// The worker's end of each connection, by its number, until it is ended.
type Open = Arc<Mutex<Vec<Option<UnixStream>>>>;

const LIMIT: Duration = Duration::from_secs(10);

/// Its calls answer with their connection's number; `end` ends the connection instead.
fn numbered() -> Numbered {
    let came = Arc::new(Mutex::new(Vec::new()));
    let open = Open::default();
    let calls = calls();
    let (worker, worker_out) = {
        let (came, open) = (came.clone(), open.clone());
        Link::new(
            Side::Dialer,
            Box::new(move || {
                let (near, far) = UnixStream::pair()?;
                let mut opened = open.lock().unwrap();
                opened.push(Some(far.try_clone()?));
                let (number, came, open) = (opened.len(), came.clone(), open.clone());
                let handle: Arc<Handler> = Arc::new(move |method: &str, params: Value| {
                    let caller = params["caller"].as_str().unwrap().to_owned();
                    came.lock().unwrap().push((number, caller));
                    if method == "end" {
                        end_one(&open, number - 1);
                    }
                    Ok(json!({"connection": number, "caller": params["caller"]}))
                });
                calls.serve(far, handle)?;
                Ok(near)
            }),
            Box::new(|_| {}),
        )
    };
    let (unheard, _) = mpsc::sync_channel(1);
    let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", unheard);
    pump(worker_out, coordinator.clone());
    pump(coordinator_out, worker);
    Numbered {
        coordinator,
        came,
        open,
    }
}

/// Ends the connection at `at`, unless it was.
fn end_one(open: &Open, at: usize) {
    if let Some(stream) = open.lock().unwrap()[at].take() {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
}

impl Numbered {
    /// Every connection was one caller's alone.
    fn each_had_one_caller(&self) {
        let mut callers = HashMap::new();
        for (connection, caller) in self.came.lock().unwrap().iter() {
            let first = callers.entry(*connection).or_insert(caller.clone());
            assert_eq!(first, caller, "both on connection {connection}");
        }
    }
}

/// `caller`'s call over `lease`: the number of the connection that answered.
fn asked(lease: &mut Lease, caller: &str) -> Result<u64> {
    let answer = lease.call("ask", json!({"caller": caller}), LIMIT)?;
    assert_eq!(answer["caller"], caller);
    Ok(answer["connection"].as_u64().unwrap())
}

/// Writes `caller`'s request `id` to `stream`, `times` over in one piece.
fn write(stream: &UnixStream, id: u64, method: &str, caller: &str, times: usize) -> Result<()> {
    let request = Frame::Request {
        id,
        method: method.into(),
        params: json!({"caller": caller}),
    };
    let mut line = Vec::new();
    vendetta_protocol::write_frame(&mut line, &request)?;
    Ok((&*stream).write_all(&line.repeat(times))?)
}

/// [`asked`] over a stream of its own; its other lines are read by `reader`.
fn streamed(reader: &mut BufReader<UnixStream>, id: u64, caller: &str) -> Result<u64> {
    write(reader.get_ref(), id, "ask", caller, 1)?;
    match vendetta_protocol::read_frame(reader)? {
        Some(Frame::Response { id: at, result, .. }) => {
            assert_eq!(at, id, "an answer to another's call");
            let answer = result.context("refused")?;
            assert_eq!(answer["caller"], caller);
            Ok(answer["connection"].as_u64().unwrap())
        }
        Some(other) => panic!("unexpected {other:?}"),
        None => bail!("The connection ended"),
    }
}

fn stream(link: &Arc<Link>) -> Result<BufReader<UnixStream>> {
    let stream = link.open_stream()?;
    stream.set_read_timeout(Some(LIMIT))?;
    Ok(BufReader::new(stream))
}

/// The peer closed a lease's channel: the lease calls no more, and neither its calls nor its
/// end reach the channel opened next.
#[test]
fn a_lease_the_peer_closed_leaves_the_next_channel_alone() {
    let ends = numbered();
    for next_is_a_stream in [false, true] {
        let mut old = ends.coordinator.lease().unwrap();
        let before = asked(&mut old, "old").unwrap();
        // Answered by the close alone.
        let ended = old.call("end", json!({"caller": "old"}), LIMIT);
        assert!(vendetta_protocol_rt::uncertain(&ended.unwrap_err()));

        let mut lease = None;
        let mut reader = None;
        let mut next = |id| match next_is_a_stream {
            false => asked(
                lease.get_or_insert_with(|| ends.coordinator.lease().unwrap()),
                "next",
            ),
            true => streamed(
                reader.get_or_insert_with(|| stream(&ends.coordinator).unwrap()),
                id,
                "next",
            ),
        };
        let connection = next(1).unwrap();
        assert_ne!(connection, before);
        let began = Instant::now();
        let error = asked(&mut old, "old").unwrap_err();
        assert!(error.is::<Unsent>(), "{error:#}");
        assert!(began.elapsed() < LIMIT / 2);
        assert_eq!(next(2).unwrap(), connection);
        drop(old);
        assert_eq!(next(3).unwrap(), connection);
    }
    ends.each_had_one_caller();
}

/// The lines a stream's caller wrote before the peer closed it go to no channel opened next,
/// though the link still passes them on.
#[test]
fn a_stream_the_peer_closed_leaves_the_next_channel_alone() {
    let (unheard, _) = mpsc::sync_channel(1);
    let (link, lines) = end(Side::Listener, "coordinator", unheard);
    let sent = || Line::parse(&lines.recv().unwrap()).unwrap();
    for _ in 0..200 {
        let old = link.open_stream().unwrap();
        let Line::Open { c } = sent() else {
            panic!("not opened")
        };
        // Read in one piece, and passed on line by line.
        write(&old, 1, "ask", "old", 100).unwrap();
        assert!(matches!(sent(), Line::Frame { .. }));
        link.received(Line::Closed { c, error: None }).unwrap();
        let next = link.open_stream().unwrap();
        write(&next, 1, "ask", "next", 1).unwrap();
        let mut opened = None;
        loop {
            match sent() {
                Line::Open { c } => opened = Some(c),
                Line::Frame { c, frame } if frame.get().contains("next") => {
                    assert_eq!(opened, Some(c));
                    break;
                }
                Line::Frame { c, .. } => assert_ne!(opened, Some(c), "old lines on the next"),
                _ => panic!("the peer closed it already"),
            }
        }
        drop((old, next));
        assert!(matches!(sent(), Line::Close { .. }));
        let c = opened.unwrap();
        link.received(Line::Closed { c, error: None }).unwrap();
    }
}

/// Many callers at once, leases and streams, while the peer closes connections unasked: each
/// connection has one caller, every close is told at once, and the numbers all come back.
#[test]
fn callers_never_meet_on_a_channel_while_the_peer_closes_them() {
    let ends = numbered();
    let calling = std::sync::atomic::AtomicBool::new(true);
    let slowest = std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut random = 7_usize;
            while calling.load(Ordering::Acquire) {
                random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345) >> 1;
                // One of the latest: those before have mostly ended.
                let opened = ends.open.lock().unwrap().len();
                if let Some(at) = opened.checked_sub(1 + random % 16) {
                    end_one(&ends.open, at);
                }
                std::thread::sleep(Duration::from_micros(200));
            }
        });
        let callers: Vec<_> = (0..16)
            .map(|thread| {
                let ends = &ends;
                scope.spawn(move || {
                    let mut slowest = Duration::ZERO;
                    for turn in 0..100 {
                        let caller = format!("{thread}/{turn}");
                        let mut lease = None;
                        let mut reader = None;
                        let mut connection = None;
                        for id in 0..4 {
                            let began = Instant::now();
                            let answered = if (thread + turn) % 2 == 0 {
                                match &mut lease {
                                    Some(lease) => asked(lease, &caller),
                                    None => ends
                                        .coordinator
                                        .lease()
                                        .and_then(|new| asked(lease.insert(new), &caller)),
                                }
                            } else {
                                match &mut reader {
                                    Some(reader) => streamed(reader, id, &caller),
                                    None => stream(&ends.coordinator)
                                        .and_then(|new| streamed(reader.insert(new), id, &caller)),
                                }
                            };
                            slowest = slowest.max(began.elapsed());
                            if let Ok(on) = answered {
                                assert_eq!(*connection.get_or_insert(on), on);
                            }
                        }
                    }
                    slowest
                })
            })
            .collect();
        let slowest = callers.into_iter().map(|caller| caller.join());
        let slowest = slowest.collect::<Vec<_>>();
        calling.store(false, Ordering::Release);
        slowest.into_iter().map(|slow| slow.unwrap()).max().unwrap()
    });
    ends.each_had_one_caller();
    assert!(slowest < LIMIT / 2, "a close was not told: {slowest:?}");
    let deadline = Instant::now() + LIMIT;
    loop {
        let held: Vec<_> = (1..vendetta_link::MAX_CHANNELS)
            .map_while(|_| ends.coordinator.lease().ok())
            .collect();
        if held.len() + 1 == vendetta_link::MAX_CHANNELS as usize {
            break;
        }
        assert!(Instant::now() < deadline, "{} numbers left", held.len());
    }
}

#[test]
fn a_quiet_peer_is_asked_once_and_answers_until_it_is_quiet_again() {
    let (events, _events) = mpsc::sync_channel(8);
    let (link, lines) = end(Side::Dialer, "worker", events);
    let pings = || {
        let mut pings = 0;
        while let Some(line) = lines.try_recv() {
            pings += usize::from(matches!(Line::parse(&line), Ok(Line::Other(Own::Ping))));
        }
        pings
    };
    let (long, now) = (Duration::from_secs(600), Duration::ZERO);
    // Just begun counts as heard.
    assert!(link.answers(long) && pings() == 0 && !link.answered());
    assert!(!link.answers(now));
    assert_eq!(pings(), 1);
    assert!(!link.answered());
    link.hear();
    assert!(link.answers(long));
    assert!(link.answered() && !link.answered());
    // Heard unasked, it answered nothing.
    link.hear();
    assert!(!link.answered());
}
