//! Connections: the endpoint, frames, pings, throttling, media links, and ends.
use super::*;

#[test]
fn long_frames_go_deflated() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    for index in 0..30 {
        app.create(&format!("✓ vendetta / Agent {index}"), Some(&group))
            .unwrap();
    }
    let code = crate::app_devices::store_for(&fixture.directory)
        .begin_pairing()
        .unwrap();
    let mut socket = connect(&fixture);
    write(
        &mut socket,
        json!({"type":"pair","code":code,"device_name":"Test iPhone"}),
    );
    // Short frames stay text; a long one is deflated JSON in a binary frame.
    let Message::Text(paired) = socket.ws.read().unwrap() else {
        panic!("a short frame was not text");
    };
    assert!(paired.as_str().contains("paired"));
    let Message::Binary(bytes) = socket.ws.read().unwrap() else {
        panic!("a long frame was not deflated");
    };
    let text = inflate(&bytes);
    assert!(
        text.len() >= DEFLATE_FROM && bytes.len() < text.len() / 2,
        "{} -> {}",
        text.len(),
        bytes.len()
    );
    let snapshot: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(snapshot["topics"].as_array().unwrap().len(), 30);
}

#[test]
fn other_paths_are_refused_before_any_message() {
    let fixture = fixture();
    assert!(tungstenite::connect(format!("ws://{}/other", fixture.address)).is_err());
}

/// The status line and the rest of what the endpoint answers an upgrade
/// request with `headers`, in one read of everything it sends.
fn upgrade(fixture: &Fixture, headers: &str) -> (TcpStream, String) {
    use std::io::{Read, Write};
    let mut stream = TcpStream::connect(fixture.address).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    write!(
        stream,
        "GET {PATH} HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{headers}\r\n"
    )
    .unwrap();
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
        head.push(byte[0]);
    }
    (stream, String::from_utf8(head).unwrap())
}

/// One website that keeps trying takes one line a minute and hides no other
/// address, and many of them fill neither the log nor the memory.
#[test]
fn each_refused_address_is_said_once_a_minute() {
    use super::super::serve::{REFUSED_SAID, first_said};
    let mut said = std::collections::HashMap::new();
    let now = Instant::now();
    assert!(first_said(&mut said, "https://noisy.example", now));
    assert!(!first_said(&mut said, "https://noisy.example", now));
    assert!(first_said(&mut said, "https://web.example", now));
    for other in 0..100 {
        first_said(&mut said, &format!("https://{other}.example"), now);
    }
    assert_eq!(said.len(), REFUSED_SAID);
    let later = now + FAILURE_WINDOW + Duration::from_secs(1);
    assert!(first_said(&mut said, "https://noisy.example", later));
    assert_eq!(said.len(), 1);
}

#[test]
fn a_page_of_another_address_is_refused_before_anything_is_answered() {
    use std::io::Read;
    let fixture = fixture();
    let port = fixture.address.port();
    let own = format!("Host: 127.0.0.1:{port}\r\n");
    // More than would throttle the owner's own devices, were these counted.
    for origin in [
        "https://example.com".to_owned(),
        "null".into(),
        "https://web.example.invalid.example.com".into(),
        "http://web.example.invalid".into(),
        "https://web.example.invalid:8443".into(),
        format!("https://127.0.0.1:{port}"),
        "http://127.0.0.1:1".into(),
        "https://coordinator.example.invalid:8743".into(),
    ]
    .iter()
    .cycle()
    .take(FAILURES * 2)
    {
        let (mut stream, head) = upgrade(&fixture, &format!("{own}Origin: {origin}\r\n"));
        assert!(head.starts_with("HTTP/1.1 403 "), "{origin}: {head}");
        let mut rest = String::new();
        stream.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "Forbidden", "{origin}");
    }
    let (_, head) = upgrade(
        &fixture,
        &format!("Host: evil.example:{port}\r\nOrigin: http://evil.example:{port}\r\n"),
    );
    assert!(head.starts_with("HTTP/1.1 403 "), "{head}");
    let (mut socket, _, _) = pair(&fixture);
    write(&mut socket, json!({"type":"ping"}));
    assert_eq!(next_of(&mut socket, "pong")["type"], "pong");
}

#[test]
fn allowed_pages_and_clients_that_are_no_page_connect() {
    let fixture = fixture();
    fixture.hub.lock().coordinator_page =
        crate::origin::Pages::at(["wss://coordinator.example.invalid:8743/v1"]);
    let port = fixture.address.port();
    let local = format!("Host: 127.0.0.1:{port}\r\n");
    let tailscale = "Host: desk.tail1.ts.net:8743\r\nX-Forwarded-Proto: https\r\n";
    let service = "Host: vendetta-desk.tail1.ts.net\r\nX-Forwarded-Proto: https\r\n";
    for (from, headers) in [
        ("no page", local.clone()),
        ("no page through Tailscale", tailscale.into()),
        (
            "loopback",
            format!("{local}Origin: http://127.0.0.1:{port}\r\n"),
        ),
        (
            "localhost",
            format!("Host: localhost:{port}\r\nOrigin: http://localhost:{port}\r\n"),
        ),
        (
            "the port address",
            format!("{tailscale}Origin: https://desk.tail1.ts.net:8743\r\n"),
        ),
        (
            "the Service name",
            format!("{service}Origin: https://vendetta-desk.tail1.ts.net\r\n"),
        ),
        (
            "public_url behind a silent proxy",
            format!("{local}Origin: https://example.invalid\r\n"),
        ),
        (
            "web_address",
            format!("{tailscale}Origin: https://web.example.invalid\r\n"),
        ),
        (
            "the coordinator",
            format!("{tailscale}Origin: https://coordinator.example.invalid:8743\r\n"),
        ),
    ] {
        let (_, head) = upgrade(&fixture, &headers);
        assert!(head.starts_with("HTTP/1.1 101 "), "{from}: {head}");
    }
}

#[test]
fn the_web_client_is_served_beside_the_endpoint() {
    use std::io::{Read, Write};
    let fixture = fixture();
    let mut page = TcpStream::connect(fixture.address).unwrap();
    page.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    page.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    assert!(response.ends_with("<title>Vendetta</title>"));
    let mut state = TcpStream::connect(fixture.address).unwrap();
    state
        .write_all(b"GET /../devices.json HTTP/1.1\r\n\r\n")
        .unwrap();
    let mut refused = String::new();
    state.read_to_string(&mut refused).unwrap();
    assert!(refused.starts_with("HTTP/1.1 404"), "{refused}");
    // The WebSocket on the same port is unaffected.
    let (mut socket, _, _) = pair(&fixture);
    write(&mut socket, json!({"type":"ping"}));
    assert_eq!(next_of(&mut socket, "pong")["type"], "pong");
}

#[test]
fn a_quiet_device_that_answers_pings_stays_connected_and_a_silent_one_goes() {
    let idle = Duration::from_secs(2);
    let fixture = fixture_idle(None, idle);
    // Past the idle limit with nothing to say, but reading, so each ping gets its pong.
    let (mut quiet, _, _) = pair(&fixture);
    if let MaybeTlsStream::Plain(stream) = quiet.ws.get_ref() {
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
    }
    let until = Instant::now() + idle + Duration::from_millis(500);
    while Instant::now() < until {
        match quiet.ws.read() {
            Ok(Message::Close(_)) => panic!("a device answering pings was closed as idle"),
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => panic!("a device answering pings lost its connection: {error}"),
        }
    }
    write(&mut quiet, json!({"type":"ping"}));
    assert_eq!(next_of(&mut quiet, "pong")["type"], "pong");

    // One that neither reads nor writes answers no ping: it goes once idle.
    // Its bytes are read under the WebSocket, so no ping is answered, until
    // the server closes the connection.
    let (mut silent, _, _) = pair(&fixture);
    let MaybeTlsStream::Plain(stream) = silent.ws.get_mut() else {
        panic!("a plain connection");
    };
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let until = Instant::now() + idle * 5;
    let mut bytes = [0; 4096];
    let mut closed = false;
    while !closed && Instant::now() < until {
        match std::io::Read::read(stream, &mut bytes) {
            Ok(0) => closed = true,
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => closed = true,
        }
    }
    assert!(
        closed,
        "a silent device stayed connected past the idle limit"
    );
}

#[test]
fn repeated_failures_throttle_new_attempts() {
    let fixture = fixture();
    for _ in 0..FAILURES {
        let mut socket = connect(&fixture);
        write(&mut socket, json!({"type":"hello","token":"guess"}));
        assert_eq!(next(&mut socket)["code"], "unauthorized");
    }
    let code = crate::app_devices::store_for(&fixture.directory)
        .begin_pairing()
        .unwrap();
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"pair","code":code}));
    assert_eq!(next(&mut socket)["code"], "busy");
}

#[test]
fn media_urls_say_gone_only_for_removed_copies_and_end_on_revocation() {
    use std::io::{Read, Write};
    let fixture = fixture();
    let (mut socket, token, _) = pair(&fixture);
    // A valid video with a long tail, so its response outlasts the socket buffers.
    let source = fixture.directory.join("long.mp4");
    let mut bytes = std::fs::read(
        std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    let tail = 64 * 1024 * 1024;
    bytes.resize(bytes.len() + tail, 0);
    std::fs::write(&source, &bytes).unwrap();
    let (video, removed) = {
        let mut media = fixture.hub.media();
        let staged = crate::media_store::Store::stage_media(
            media.directory(),
            &source,
            vendetta_media::video::Linked::Video,
        )
        .unwrap();
        let video = media.commit(staged, None).unwrap();
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 1, 1);
            encoder.set_color(png::ColorType::Grayscale);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[1]).unwrap();
        }
        let image = vendetta_media::Image::from_bytes(png).unwrap();
        let removed = media.pin_image(&image, None, None, false).unwrap();
        media.remove(&removed);
        (video, removed)
    };
    let ask = |socket: &mut Client, blob: &str| {
        write(socket, json!({"type":"media","request":"r","blob":blob}));
        next_of(socket, "media_result")
    };
    let unknown = ask(&mut socket, "m-00000000000000000000000000000000");
    assert_eq!(unknown["ok"], false, "{unknown}");
    assert!(unknown.get("gone").is_none(), "{unknown}");
    assert_eq!(unknown["message"], "Unknown media");
    let gone = ask(&mut socket, &removed);
    assert_eq!(
        (gone["ok"].clone(), gone["gone"].clone()),
        (json!(false), json!(true)),
        "{gone}"
    );
    let granted = ask(&mut socket, &video);
    let url = granted["url"].as_str().unwrap().to_owned();

    let mut stream = TcpStream::connect(fixture.address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(stream, "GET {url} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut first = vec![0; 64 * 1024];
    stream.read_exact(&mut first).unwrap();
    assert!(first.starts_with(b"HTTP/1.1 200 OK"));
    let store = crate::app_devices::store_for(&fixture.directory);
    let device = store
        .read()
        .unwrap()
        .authenticate(&token)
        .unwrap()
        .id
        .clone();
    store.revoke(&device).unwrap();
    let mut rest = Vec::new();
    let _ = stream.read_to_end(&mut rest);
    assert!(
        first.len() + rest.len() < bytes.len(),
        "the whole response went after the device was revoked"
    );
}

#[test]
fn a_session_s_end_is_logged_as_a_fixed_phrase() {
    let io = |kind| -> Result<()> {
        Err(tungstenite::Error::Io(std::io::Error::new(kind, "private detail")).into())
    };
    assert_eq!(ending(&Ok(())), "closed");
    assert_eq!(
        ending(&Err(anyhow::anyhow!("Idle app connection"))),
        "no frame from the app, not even a pong, for the idle limit"
    );
    assert_eq!(ending(&io(ErrorKind::WouldBlock)), "a write timed out");
    assert_eq!(
        ending(&io(ErrorKind::ConnectionReset)),
        "the connection failed"
    );
    assert_eq!(
        ending(&Err(tungstenite::Error::ConnectionClosed.into())),
        "closed"
    );
    assert_eq!(
        ending(&Err(anyhow::anyhow!("text a user wrote"))),
        "an error"
    );
}

#[test]
fn an_app_that_drops_its_socket_unclosed_is_not_a_protocol_error() {
    let left: Result<()> = Err(tungstenite::Error::Protocol(
        tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
    )
    .into());
    assert_eq!(ending(&left), "the app left without closing");
    let broken: Result<()> = Err(tungstenite::Error::Protocol(
        tungstenite::error::ProtocolError::NonZeroReservedBits,
    )
    .into());
    assert_eq!(ending(&broken), "a protocol error");
}

#[test]
fn a_hello_that_asks_gets_one_deflate_stream_after_the_first_frame() {
    let fixture = fixture();
    let (_paired, token, snapshot) = pair(&fixture);
    // A client that does not ask reads frames as before.
    assert!(
        snapshot["features"].get("deflate_stream").is_none(),
        "{snapshot}"
    );
    let mut socket = connect(&fixture);
    write(
        &mut socket,
        json!({"type":"hello","token":token,"epoch":"","cursor":"0","deflate":"stream"}),
    );
    let first = frame(&mut socket);
    assert_eq!(first["type"], "snapshot", "{first}");
    assert_eq!(first["features"]["deflate_stream"], true, "{first}");
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let mut inflater = vendetta_kit::stream::Inflater::default();
    let mut sizes = Vec::new();
    for index in 0..4 {
        app.create(&format!("✓ vendetta / Agent {index}"), Some(&group))
            .unwrap();
        // Every frame is binary now, the UI and lanes frames too, and each
        // continues the stream.
        let deadline = Instant::now() + PATIENCE;
        loop {
            assert!(Instant::now() < deadline, "no topic for agent {index}");
            let bytes = match socket.ws.read() {
                Ok(Message::Binary(bytes)) => bytes,
                Ok(Message::Text(text)) => panic!("a text frame in the stream: {text}"),
                Ok(_) => continue,
                Err(tungstenite::Error::Io(_)) => continue,
                Err(error) => panic!("{error}"),
            };
            let text = inflater.frame(&bytes).unwrap();
            if text.contains(&format!("Agent {index}")) {
                sizes.push((text.len(), bytes.len()));
                break;
            }
        }
    }
    // A topic much like the one before costs a fraction of its text.
    let (text, wire) = sizes[3];
    assert!(wire * 3 < text, "{sizes:?}");
}
