//! The coordinator link (`vendetta_base::link`) over real sockets, set up as the
//! coordinator and the worker set theirs.

use anyhow::anyhow;
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vendetta_base::link::{
    Link, drive,
    wire::{Line, Own},
};
use vendetta_link::Side;

/// Both ends of a real link over loopback TCP, each with `queued` lines
/// of its own already waiting, driven until each has had `expect` of the
/// other's or `within` passes. The sockets' timeouts are the ends' own,
/// as the worker and the coordinator set them.
fn exchange(queued: usize, size: usize, within: Duration) -> (usize, usize, Vec<String>) {
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicUsize;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let line = || {
        Line::Other(Own::Devices {
            devices: json!("x".repeat(size)),
            revoked: Vec::new(),
            web_push_key: None,
        })
    };
    let errors = Arc::new(Mutex::new(Vec::new()));
    let got = [Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0))];
    let deadline = Instant::now() + within;
    let end = |side: Side, got: Arc<AtomicUsize>, errors: Arc<Mutex<Vec<String>>>| {
        let (link, lines) = Link::new(
            side,
            Box::new(|| Err(anyhow!("no channels"))),
            Box::new(|_| {}),
        );
        for _ in 0..queued {
            link.send(&line()).unwrap();
        }
        (link, lines, got, errors)
    };
    let server = {
        let (link, lines, got, errors) = end(Side::Listener, got[0].clone(), errors.clone());
        vendetta_instance::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            vendetta_coordinator::coordinator::serve::prepare(&stream).unwrap();
            let fd = std::os::fd::AsRawFd::as_raw_fd(&stream);
            let mut socket = finish(tungstenite::accept(stream));
            let result = drive(
                &mut socket,
                fd,
                vendetta_coordinator::coordinator::serve::TICK,
                &link,
                &lines,
                |_| {
                    got.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                },
                || Ok(Instant::now() < deadline && got.load(Ordering::Relaxed) < queued),
            );
            if let Err(error) = result {
                errors
                    .lock()
                    .unwrap()
                    .push(format!("coordinator: {error:#}"));
            }
        })
    };
    let client = {
        let (link, lines, got, errors) = end(Side::Dialer, got[1].clone(), errors.clone());
        vendetta_instance::spawn(move || {
            let stream = TcpStream::connect(address).unwrap();
            vendetta_coordinator::coordinator::serve::prepare(&stream).unwrap();
            let fd = std::os::fd::AsRawFd::as_raw_fd(&stream);
            let (mut socket, _) = finish(tungstenite::client(
                format!("ws://{address}/v1/worker"),
                stream,
            ));
            let result = drive(
                &mut socket,
                fd,
                crate::worker::coordinator::IDLE,
                &link,
                &lines,
                |_| {
                    got.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                },
                || Ok(Instant::now() < deadline && got.load(Ordering::Relaxed) < queued),
            );
            if let Err(error) = result {
                errors.lock().unwrap().push(format!("worker: {error:#}"));
            }
        })
    };
    let _ = server.join();
    let _ = client.join();
    let errors = errors.lock().unwrap().clone();
    (
        got[0].load(Ordering::Relaxed),
        got[1].load(Ordering::Relaxed),
        errors,
    )
}

/// A handshake to its end: `prepare`'s short read timeout can interrupt
/// it before the other side has written, as `serve::handshake` allows.
fn finish<R: tungstenite::handshake::HandshakeRole>(
    mut attempt: Result<R::FinalResult, tungstenite::HandshakeError<R>>,
) -> R::FinalResult {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match attempt {
            Ok(done) => return done,
            Err(tungstenite::HandshakeError::Interrupted(middle)) => {
                assert!(Instant::now() < deadline, "the handshake took too long");
                attempt = middle.handshake();
            }
            Err(tungstenite::HandshakeError::Failure(error)) => panic!("handshake: {error}"),
        }
    }
}

#[test]
fn both_ends_sending_more_than_the_socket_holds_keep_the_link() {
    // 20 MiB each way at once: far past what loopback buffers hold.
    let (coordinator, worker, errors) = exchange(40, 512 * 1024, Duration::from_secs(60));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!((coordinator, worker), (40, 40));
}
