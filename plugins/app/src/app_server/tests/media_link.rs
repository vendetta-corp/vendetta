//! A large owner photo streamed from the endpoint as a phone's player and its
//! kept-copy download read it: a reader that pauses, a link that cuts
//! connections, seeks, a burst of streams, and several ranges at once. The
//! bounds themselves (a write's wait, a quiet reader, a connection's
//! lifetime) are `app_media`'s own tests'.

use super::*;
use std::io::{Read as _, Write as _};

/// A real PNG that barely compresses, so its file stays large.
fn noise_png(side: u32) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let pixels: Vec<u8> = (0..side * side * 3)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect();
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, side, side);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
    }
    bytes
}

/// A loopback relay to the endpoint that cuts each connection once it has
/// carried `cut` bytes toward the client.
struct Link {
    address: std::net::SocketAddr,
    cut: Arc<Mutex<Option<usize>>>,
}

impl Link {
    fn start(upstream: std::net::SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let cut: Arc<Mutex<Option<usize>>> = Arc::default();
        let cuts = cut.clone();
        thread::spawn(move || {
            for client in listener.incoming() {
                let Ok(client) = client else { return };
                let server = TcpStream::connect(upstream).unwrap();
                let cut = *cuts.lock().unwrap();
                let (from_client, to_server) =
                    (client.try_clone().unwrap(), server.try_clone().unwrap());
                thread::spawn(move || pipe(from_client, to_server, None));
                thread::spawn(move || pipe(server, client, cut));
            }
        });
        Self { address, cut }
    }
}

fn pipe(mut source: TcpStream, mut target: TcpStream, cut: Option<usize>) {
    let mut carried = 0;
    let mut buffer = vec![0; 16 * 1024];
    while let Ok(read) = source.read(&mut buffer) {
        if read == 0 {
            break;
        }
        if let Some(cut) = cut
            && carried + read >= cut
        {
            let _ = target.write_all(&buffer[..cut - carried]);
            break;
        }
        if target.write_all(&buffer[..read]).is_err() {
            break;
        }
        carried += read;
    }
    for end in [&source, &target] {
        let _ = end.shutdown(std::net::Shutdown::Both);
    }
}

/// One GET on its own connection: status, headers, and as much of the body
/// as arrived before the connection ended.
fn get(
    address: std::net::SocketAddr,
    url: &str,
    range: Option<&str>,
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let range = range.map_or(String::new(), |range| format!("Range: {range}\r\n"));
    write!(
        stream,
        "GET {url} HTTP/1.1\r\nHost: x\r\n{range}Connection: close\r\n\r\n"
    )
    .unwrap();
    response(&mut stream, None)
}

/// A response's status, headers, and body: its first `take` bytes, or up to
/// its length, or what came before the connection ended.
fn response(
    stream: &mut TcpStream,
    take: Option<usize>,
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_lowercase(), value.trim().to_owned()))
        .collect();
    let length = take.unwrap_or_else(|| headers["content-length"].parse().unwrap());
    let mut body = Vec::with_capacity(length);
    let mut chunk = vec![0; 64 * 1024];
    while body.len() < length {
        match stream.read(&mut chunk[..(length - body.len()).min(64 * 1024)]) {
            Ok(0) | Err(_) => break,
            Ok(read) => body.extend_from_slice(&chunk[..read]),
        }
    }
    (status, headers, body)
}

use std::collections::HashMap;

#[test]
fn a_large_photo_streams_whole_over_pauses_cuts_seeks_and_bursts() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let topic = app
        .create("✓ vendetta / media", None)
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _token, _snapshot) = pair(&fixture);
    let photo = noise_png(1640);
    assert!(
        (7 * 1024 * 1024..=8 * 1024 * 1024).contains(&photo.len()),
        "{}",
        photo.len()
    );
    let size = photo.len();
    write(
        &mut socket,
        json!({"type": "send", "client_id": "link-photo", "topic": topic, "attachments": [
            {"kind": "photo", "mime": "image/png", "data": STANDARD.encode(&photo)}]}),
    );
    let mut seen = Vec::new();
    let shown = socket.until(&mut seen, "the photo message", |f| {
        f["type"] == "message" && f["message"]["client_id"] == "link-photo"
    })["message"]
        .clone();
    let blob = &shown["blobs"][0];
    assert_eq!(blob["size"], size);
    write(
        &mut socket,
        json!({"type": "media", "request": "link", "blob": blob["id"]}),
    );
    let url = socket.until(&mut seen, "media", |f| {
        f["type"] == "media_result" && f["request"] == "link"
    })["url"]
        .as_str()
        .unwrap()
        .to_owned();

    // A player paused mid-stream, its receive window small, then reading on.
    let mut paused = TcpStream::connect(fixture.address).unwrap();
    paused
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    write!(
        paused,
        "GET {url} HTTP/1.1\r\nHost: x\r\nRange: bytes=0-\r\n\r\n"
    )
    .unwrap();
    let (status, headers, first) = response(&mut paused, Some(512 * 1024));
    assert_eq!(status, 206);
    assert_eq!(
        headers["content-range"],
        format!("bytes 0-{}/{size}", size - 1)
    );
    // Long past the time the server's writes fill the socket buffers.
    // sleep-ok: the paused reader reads nothing for a while (10x a write's wait)
    thread::sleep(Duration::from_millis(100));
    let mut rest = vec![0; size - first.len()];
    paused.read_exact(&mut rest).unwrap();
    assert!(first == photo[..first.len()] && rest == photo[first.len()..]);

    // A link that drops: each cut download resumes by range to the exact bytes.
    let link = Link::start(fixture.address);
    *link.cut.lock().unwrap() = Some(3 * 1024 * 1024);
    let mut kept = Vec::new();
    let mut attempts = 0;
    while kept.len() < size {
        attempts += 1;
        assert!(attempts <= 5, "the download never finished");
        let (status, headers, body) =
            get(link.address, &url, Some(&format!("bytes={}-", kept.len())));
        assert_eq!(status, 206, "{headers:?}");
        assert!(
            headers["content-range"].starts_with(&format!("bytes {}-", kept.len())),
            "{headers:?}"
        );
        kept.extend_from_slice(&body);
    }
    assert!(kept == photo && attempts > 1, "{attempts}");

    // Seeks: ranges anywhere, the last byte, a suffix.
    *link.cut.lock().unwrap() = None;
    let mut state = 3_u64;
    let mut random = |below: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % below
    };
    let mut ranges = vec![(size - 1, size - 1), (0, 1)];
    for _ in 0..6 {
        let start = random(size);
        ranges.push((start, (size - 1).min(start + 1 + random(300_000))));
    }
    for (start, end) in ranges {
        let (status, headers, body) =
            get(link.address, &url, Some(&format!("bytes={start}-{end}")));
        assert_eq!(status, 206);
        assert!(body == photo[start..=end], "{start}-{end}");
        assert_eq!(
            headers["content-range"],
            format!("bytes {start}-{end}/{size}")
        );
    }
    let (status, _, body) = get(link.address, &url, Some("bytes=-1000"));
    assert!(status == 206 && body == photo[size - 1000..]);

    // A burst of streams at once, each answered with its bytes.
    let streams: Vec<_> = (0..20)
        .map(|index| {
            let (address, url) = (link.address, url.clone());
            thread::spawn(move || {
                let start = index * 100_000;
                get(
                    address,
                    &url,
                    Some(&format!("bytes={start}-{}", start + 99_999)),
                )
            })
        })
        .collect();
    for (index, stream) in streams.into_iter().enumerate() {
        let (status, _, body) = stream.join().unwrap();
        let start = index * 100_000;
        assert!(
            status == 206 && body == photo[start..start + 100_000],
            "{index}"
        );
    }

    // Several ranges in one request get the whole copy.
    let (status, _, body) = get(fixture.address, &url, Some("bytes=0-1,10-20"));
    assert!(status == 200 && body == photo);
}
