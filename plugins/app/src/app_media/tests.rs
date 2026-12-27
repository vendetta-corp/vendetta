//! Tests for app HTTP media range parsing and serving.

use super::*;
use std::net::TcpListener;
use std::sync::mpsc;

#[test]
fn ranges_follow_rfc_9110() {
    assert_eq!(range(None, 100), Range::Whole);
    assert_eq!(range(Some("bytes=0-1"), 100), Range::Part(0, 1));
    assert_eq!(range(Some("bytes=10-"), 100), Range::Part(10, 99));
    assert_eq!(range(Some("bytes=10-500"), 100), Range::Part(10, 99));
    assert_eq!(range(Some("bytes=-30"), 100), Range::Part(70, 99));
    assert_eq!(range(Some("bytes=-300"), 100), Range::Part(0, 99));
    assert_eq!(range(Some("bytes=100-"), 100), Range::Unsatisfiable);
    assert_eq!(range(Some("bytes=-0"), 100), Range::Unsatisfiable);
    // Several ranges get the whole file, never a refusal a player can't read.
    assert_eq!(range(Some("bytes=0-1,5-6"), 100), Range::Whole);
    // Invalid ones are ignored, as the RFC says.
    for invalid in ["items=0-1", "bytes=x-1", "bytes=5-2", "bytes=-"] {
        assert_eq!(range(Some(invalid), 100), Range::Whole, "{invalid}");
    }
}

#[test]
fn grants_expire_and_stay_bounded_per_device() {
    let mut grants = Grants::default();
    let (token, expires) = grants.issue("d1", "m-a", 1_000).unwrap();
    assert_eq!(expires, 1_000 + URL_LIFETIME_MS);
    assert_eq!(token.len(), 43);
    let grant = grants.get(&token, 2_000).unwrap();
    assert_eq!((grant.device.as_str(), grant.blob.as_str()), ("d1", "m-a"));
    assert!(grants.get(&token, expires).is_none());
    let first = grants.issue("d1", "m-b", 3_000).unwrap().0;
    let other = grants.issue("d2", "m-b", 3_000).unwrap().0;
    for _ in 0..URLS_PER_DEVICE {
        grants.issue("d1", "m-c", 3_000).unwrap();
    }
    assert!(grants.get(&first, 3_000).is_none(), "the oldest went");
    assert!(
        grants.get(&other, 3_000).is_some(),
        "another device keeps its own"
    );
    assert_eq!(url("tok", "my clip.mp4"), "/media/tok/my%20clip.mp4");
    let meta = |mime: &str, name: Option<&str>| crate::media_store::Meta {
        mime: mime.into(),
        size: 1,
        width: 0,
        height: 0,
        duration_ms: None,
        frame_rate: None,
        name: name.map(str::to_owned),
        cues: None,
        topics: Vec::new(),
        owner: false,
        pinned_ms: 0,
    };
    // A track serves WebVTT, whatever the agent's file was.
    assert_eq!(
        url_name(&meta("text/vtt", Some("intro.narration.srt"))),
        "intro.narration.vtt"
    );
    assert_eq!(
        url_name(&meta("text/vtt", Some("intro.onscreen.vtt"))),
        "intro.onscreen.vtt"
    );
    assert_eq!(url_name(&meta("video/mp4", Some("intro.mp4"))), "intro.mp4");
    assert_eq!(url_name(&meta("audio/mpeg", None)), "media.mpeg");
}

struct Server {
    address: std::net::SocketAddr,
    /// How each connection's serving ended, as it ends.
    ended: mpsc::Receiver<Result<()>>,
}

fn server(bytes: &'static [u8]) -> Server {
    server_within(bytes, Bounds::default())
}

fn server_within(bytes: &'static [u8], bounds: Bounds) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (ending, ended) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = stream.unwrap();
            let ending = ending.clone();
            thread::spawn(move || {
                assert!(is_media(&stream).unwrap());
                let served = serve_within(
                    stream,
                    bounds,
                    |token| match token {
                        "good" => {
                            let dir = tempfile::tempdir().unwrap();
                            let path = dir.path().join("v.mp4");
                            std::fs::write(&path, bytes).unwrap();
                            Found::File {
                                file: File::open(&path).unwrap(),
                                meta: Meta {
                                    mime: "video/mp4".into(),
                                    size: bytes.len() as u64,
                                    width: 1,
                                    height: 1,
                                    duration_ms: Some(1),
                                    frame_rate: None,
                                    name: Some("clip é.mp4".into()),
                                    cues: None,
                                    topics: Vec::new(),
                                    owner: false,
                                    pinned_ms: 0,
                                },
                                etag: "m-1".into(),
                                expires_ms: crate::app_devices::now_ms() + 60_000,
                            }
                        }
                        "gone" => Found::Gone,
                        _ => Found::Missing,
                    },
                    |token| token == "good",
                    |sent| crate::origin::Pages::new(Some("https://web.example")).judge(sent),
                );
                let _ = ending.send(served);
            });
        }
    });
    Server { address, ended }
}

/// Sends requests on one connection and reads every response whole.
fn exchange(server: &Server, requests: &[&str]) -> Vec<(String, Vec<u8>)> {
    let mut stream = TcpStream::connect(server.address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut responses = Vec::new();
    for request in requests {
        stream.write_all(request.as_bytes()).unwrap();
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .unwrap()
            .parse()
            .unwrap();
        let mut body = vec![
            0;
            if request.starts_with("HEAD") {
                0
            } else {
                length
            }
        ];
        stream.read_exact(&mut body).unwrap();
        responses.push((head, body));
    }
    responses
}

const BYTES: &[u8] = b"0123456789abcdefghij";

#[test]
fn downloads_are_asked_by_query_and_named_safely() {
    assert!(wants_download("/media/t/a.mp4?download"));
    assert!(wants_download("/media/t/a.mp4?download=1"));
    assert!(wants_download("/media/t/a.mp4?a=b&download=0#x"));
    assert!(!wants_download("/media/t/a.mp4"));
    assert!(!wants_download("/media/t/a.mp4#download"));
    assert!(!wants_download("/media/t/a.mp4?downloaded=1"));
    assert_eq!(
        attachment("say \"hi\"\\.mp4"),
        "attachment; filename=\"say _hi__.mp4\"; filename*=UTF-8''say%20%22hi%22%5C.mp4"
    );
    assert_eq!(
        attachment("Видео.mov"),
        "attachment; filename=\"_____.mov\"; filename*=UTF-8''%D0%92%D0%B8%D0%B4%D0%B5%D0%BE.mov"
    );
}

#[test]
fn only_an_allowed_page_reads_the_bytes() {
    let server = server(BYTES);
    let ask = |headers: &str| {
        format!("GET /media/good/v.mp4 HTTP/1.1\r\nHost: 127.0.0.1:8743\r\n{headers}\r\n")
    };
    let web = ask("Range: bytes=2-3\r\nOrigin: https://web.example\r\n");
    let own = ask("Origin: http://127.0.0.1:8743\r\n");
    let player = ask("");
    let other = ask("Origin: https://web.example.com\r\n");
    let null = ask("Origin: null\r\n");
    let gone = "GET /media/gone/v.mp4 HTTP/1.1\r\nOrigin: https://web.example\r\n\r\n";
    let answers = exchange(&server, &[&web, &own, &player, &other, &null, gone]);
    let shown: Vec<(&str, Option<&str>, &[u8])> = answers
        .iter()
        .map(|(head, body)| {
            assert_eq!(head.matches("Vary: Origin\r\n").count(), 1, "{head}");
            let allow = "Access-Control-Allow-Origin: ";
            (
                &head[9..12],
                head.lines().find_map(|line| line.strip_prefix(allow)),
                body.as_slice(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("206", Some("https://web.example"), &BYTES[2..4]),
            ("200", Some("http://127.0.0.1:8743"), BYTES),
            ("200", None, BYTES),
            ("403", None, b""),
            ("403", None, b""),
            ("410", Some("https://web.example"), b""),
        ]
    );
    // How a kept copy knows where a part goes.
    assert!(
        answers[0]
            .0
            .contains("Access-Control-Expose-Headers: Content-Range\r\n"),
        "{}",
        answers[0].0
    );
}

#[test]
fn serves_whole_files_ranges_and_refusals_over_keep_alive() {
    let server = server(BYTES);
    let get = |range: &str| format!("GET /media/good/v.mp4 HTTP/1.1\r\nHost: x\r\n{range}\r\n");
    let probe = get("Range: bytes=0-1\r\n");
    let open = get("Range: bytes=2-\r\n");
    let suffix = get("Range: bytes=-3\r\n");
    let whole = get("");
    let late = get("Range: bytes=20-\r\n");
    let other = get("If-Range: \"m-2\"\r\nRange: bytes=0-1\r\n");
    let head = "HEAD /media/good/v.mp4 HTTP/1.1\r\n\r\n".to_owned();
    let responses = exchange(
        &server,
        &[&probe, &open, &suffix, &whole, &late, &other, &head],
    );
    let (status, body): (Vec<&str>, Vec<&[u8]>) = responses
        .iter()
        .map(|(head, body)| (head.lines().next().unwrap(), body.as_slice()))
        .unzip();
    assert_eq!(
        status,
        [
            "HTTP/1.1 206 Partial Content",
            "HTTP/1.1 206 Partial Content",
            "HTTP/1.1 206 Partial Content",
            "HTTP/1.1 200 OK",
            "HTTP/1.1 416 Range Not Satisfiable",
            "HTTP/1.1 200 OK",
            "HTTP/1.1 200 OK",
        ]
    );
    assert_eq!(body[0], b"01");
    // An open-ended range gets everything it asked for.
    assert_eq!(body[1], &BYTES[2..]);
    assert_eq!(body[2], b"hij");
    assert_eq!(body[3], BYTES);
    assert_eq!(body[5], BYTES);
    assert!(responses[0].0.contains("Content-Range: bytes 0-1/20\r\n"));
    assert!(responses[1].0.contains("Content-Range: bytes 2-19/20\r\n"));
    assert!(responses[4].0.contains("Content-Range: bytes */20\r\n"));
    for (head, _) in &responses {
        assert!(head.contains("Connection: keep-alive\r\n"), "{head}");
    }
    let full = &responses[3].0;
    for header in [
        "Content-Type: video/mp4\r\n",
        "Accept-Ranges: bytes\r\n",
        "ETag: \"m-1\"\r\n",
        "Content-Length: 20\r\n",
        "X-Content-Type-Options: nosniff\r\n",
    ] {
        assert!(full.contains(header), "{header}");
    }
    assert!(responses[6].0.contains("Content-Length: 20\r\n"));
    for (head, _) in &responses {
        assert!(!head.contains("Content-Disposition"), "{head}");
    }

    // Asked to save: the same bytes as an attachment, ranges included.
    let saved = exchange(
        &server,
        &[
            "GET /media/good/v.mp4?download=1 HTTP/1.1\r\n\r\n",
            "GET /media/good/v.mp4?x=1&download HTTP/1.1\r\nRange: bytes=0-1\r\n\r\n",
            "HEAD /media/good/v.mp4?download HTTP/1.1\r\n\r\n",
            "GET /media/good/v.mp4?downloads=1 HTTP/1.1\r\n\r\n",
        ],
    );
    let disposition = "Content-Disposition: attachment; filename=\"clip _.mp4\"; filename*=UTF-8''clip%20%C3%A9.mp4\r\n";
    for (head, _) in &saved[..3] {
        assert!(head.contains(disposition), "{head}");
    }
    assert_eq!(saved[0].1, BYTES);
    assert_eq!(saved[1].1, b"01");
    assert!(!saved[3].0.contains("Content-Disposition"));

    let refusals = exchange(
        &server,
        &[
            "GET /media/expired/v.mp4 HTTP/1.1\r\n\r\n",
            "GET /media/gone/v.mp4 HTTP/1.1\r\n\r\n",
            "POST /media/good/v.mp4 HTTP/1.1\r\nContent-Length: 0\r\n\r\n",
            "GET /media/good/v.mp4 HTTP/1.1\r\nConnection: close\r\n\r\n",
        ],
    );
    let status: Vec<&str> = refusals
        .iter()
        .map(|(head, _)| head.lines().next().unwrap())
        .collect();
    assert_eq!(
        status,
        [
            "HTTP/1.1 404 Not Found",
            "HTTP/1.1 410 Gone",
            "HTTP/1.1 405 Method Not Allowed",
            "HTTP/1.1 200 OK",
        ]
    );
    assert!(refusals[3].0.contains("Connection: close\r\n"));
}

/// Sends requests on one connection and reads everything until it closes.
fn until_closed(server: &Server, requests: &str) -> String {
    let mut stream = TcpStream::connect(server.address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(requests.as_bytes()).unwrap();
    let mut all = Vec::new();
    stream.read_to_end(&mut all).unwrap();
    String::from_utf8_lossy(&all).into_owned()
}

#[test]
fn closes_unanswered_on_other_requests_and_bodies() {
    let server = server(BYTES);
    // A pooled connection carrying a web asset after a range: one answer, then closed.
    let answered = until_closed(
        &server,
        "GET /media/good/v.mp4 HTTP/1.1\r\nRange: bytes=0-1\r\n\r\nGET /assets/app.js HTTP/1.1\r\n\r\n",
    );
    assert_eq!(answered.matches("HTTP/1.1 ").count(), 1, "{answered}");
    assert!(
        answered.starts_with("HTTP/1.1 206") && answered.ends_with("01"),
        "{answered}"
    );
    let upgrade = until_closed(
        &server,
        "GET /media/good/v.mp4 HTTP/1.1\r\nRange: bytes=0-1\r\n\r\nGET /v1 HTTP/1.1\r\nUpgrade: websocket\r\n\r\n",
    );
    assert_eq!(upgrade.matches("HTTP/1.1 ").count(), 1, "{upgrade}");
    // A body is never taken for the next request.
    for request in [
        "GET /media/good/v.mp4 HTTP/1.1\r\nContent-Length: 39\r\n\r\nGET /media/good/v.mp4 HTTP/1.1\r\n\r\n",
        "GET /media/good/v.mp4 HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
    ] {
        assert_eq!(until_closed(&server, request), "", "{request}");
    }
    assert!(
        until_closed(
            &server,
            "GET /media/good/v.mp4 HTTP/1.1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .starts_with("HTTP/1.1 200")
    );
}

#[test]
fn tells_media_requests_from_the_rest() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    for (request, media) in [
        ("GET /media/abc/v.mp4 HTTP/1.1\r\n\r\n", true),
        ("HEAD /media/ HTTP/1.1\r\n\r\n", true),
        ("GET / HTTP/1.1\r\n\r\n", false),
        ("GET /v1 HTTP/1.1\r\nUpgrade: websocket\r\n\r\n", false),
        ("GET /mediaX HTTP/1.1\r\n\r\n", false),
    ] {
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.write_all(request.as_bytes()).unwrap();
        assert_eq!(is_media(&server).unwrap(), media, "{request}");
        // Nothing was consumed.
        let mut first = [0; 3];
        server.peek(&mut first).unwrap();
        assert_eq!(&first, &request.as_bytes()[..3]);
    }
}

/// Reads one response's head and its first `take` body bytes.
fn open_response(stream: &mut TcpStream, request: &str, take: usize) -> (String, Vec<u8>) {
    stream.write_all(request.as_bytes()).unwrap();
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let mut body = vec![0; take];
    stream.read_exact(&mut body).unwrap();
    (String::from_utf8(head).unwrap(), body)
}

/// A client: one that stops reading soon fills the socket buffers, and the
/// server then waits on it.
fn reader(server: &Server) -> TcpStream {
    let stream = TcpStream::connect(server.address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    stream
}

fn big(megabytes: usize) -> &'static [u8] {
    let pattern: Vec<u8> = (0..=250).collect();
    Box::leak(
        pattern
            .repeat(megabytes * 1024 * 1024 / pattern.len() + 1)
            .into_boxed_slice(),
    )
}

/// A player stops reading while paused or once its buffer is full, and reads
/// on later: the response waits for it, then sends the rest.
#[test]
fn a_paused_reader_gets_the_rest_and_one_gone_quiet_is_ended() {
    let bytes = big(24);
    let bounds = Bounds {
        stall: Duration::from_millis(1000),
        revalidate: Duration::from_millis(10),
        ..Bounds::default()
    };
    let server = server_within(bytes, bounds);
    let request = "GET /media/good/v.mp4 HTTP/1.1\r\nRange: bytes=0-\r\n\r\n";

    let mut paused = reader(&server);
    let (head, first) = open_response(&mut paused, request, 1024 * 1024);
    assert!(head.starts_with("HTTP/1.1 206"), "{head}");
    // Far longer than a write's own wait (10 ms), well under the stall bound.
    // sleep-ok: the paused reader reads nothing for a while
    thread::sleep(Duration::from_millis(200));
    let mut rest = vec![0; bytes.len() - first.len()];
    paused.read_exact(&mut rest).unwrap();
    assert!(first == bytes[..first.len()] && rest == bytes[first.len()..]);
    // Its connection ends once it goes, so the next to end is the quiet one's.
    drop(paused);
    let _ = server.ended.recv_timeout(Duration::from_secs(20)).unwrap();

    let mut quiet = reader(&server);
    open_response(&mut quiet, request, 1024 * 1024);
    let ended = server.ended.recv_timeout(Duration::from_secs(20)).unwrap();
    let error = ended.expect_err("a reader quiet past the bound kept its response");
    assert!(error.to_string().contains("took nothing"), "{error}");
    let mut rest = Vec::new();
    let _ = quiet.read_to_end(&mut rest);
    assert!(
        rest.len() < bytes.len() - 1024 * 1024,
        "a reader quiet past the bound kept its response"
    );
}

/// A connection past its lifetime finishes the response it is sending, at
/// the reader's pace, and only then closes.
#[test]
fn a_long_response_outlives_the_connection_s_lifetime() {
    let bytes = big(24);
    let bounds = Bounds {
        lifetime: Duration::from_millis(300),
        revalidate: Duration::from_millis(50),
        ..Bounds::default()
    };
    let server = server_within(bytes, bounds);
    let mut stream = reader(&server);
    let (head, mut body) = open_response(&mut stream, "GET /media/good/v.mp4 HTTP/1.1\r\n\r\n", 0);
    assert!(head.starts_with("HTTP/1.1 200") && head.contains("Connection: keep-alive"));
    let started = Instant::now();
    let mut chunk = vec![0; 256 * 1024];
    while body.len() < bytes.len() {
        let read = stream.read(&mut chunk).unwrap();
        assert!(read > 0, "cut after {} bytes", body.len());
        body.extend_from_slice(&chunk[..read]);
        if started.elapsed() < bounds.lifetime * 3 {
            thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(started.elapsed() > bounds.lifetime * 2);
    assert!(body == bytes);
    // The next request is answered, and closes the connection.
    let (head, body) = open_response(
        &mut stream,
        "GET /media/good/v.mp4 HTTP/1.1\r\nRange: bytes=0-1\r\n\r\n",
        2,
    );
    assert!(head.contains("Connection: close"), "{head}");
    assert_eq!(body, bytes[..2]);
}

#[test]
fn a_connection_over_the_limit_is_told_to_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    client
        .write_all(b"GET /media/t/v.mp4 HTTP/1.1\r\n\r\n")
        .unwrap();
    busy(server).unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    assert!(
        answer.starts_with("HTTP/1.1 503") && answer.contains("Retry-After: 1\r\n"),
        "{answer}"
    );
}
