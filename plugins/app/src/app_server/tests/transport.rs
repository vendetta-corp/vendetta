//! The app transport through the whole plugin against the sandbox stand-in
//! worker, as `tests/app_transport.py` drove it on a real worker: pairing and
//! resuming, the harnesses and their logos, the root chat's router, a missed
//! batch, nothing private on disk, owner media and uploads, revocation, and a
//! chat's commands, picture, and pages. What the worker answers itself
//! (history, deletion, teams, alerts and timers, models) stays there.

use super::plugin::*;
use super::sandbox::*;
use super::*;
use std::io::{Read as _, Write as _};

fn plugin() -> (Plugin, Arc<Worker>, Arc<Mutex<Sandbox>>) {
    let sandbox = Arc::new(Mutex::new(Sandbox::default()));
    // A terminal-less agent's commands: none of its own.
    let (plugin, worker) = sandbox_plugin(
        sandbox.clone(),
        |_, method, _| {
            (method == "agent_commands")
                .then(|| Reply::Ok(json!({"provider": "claude", "live": false, "commands": []})))
        },
        None,
    );
    (plugin, worker, sandbox)
}

fn resume(fixture: &Fixture, token: &str, snapshot: &Value) -> Client {
    let mut socket = connect(fixture);
    write(
        &mut socket,
        json!({"type": "hello", "token": token, "epoch": snapshot["epoch"],
               "cursor": snapshot["seq"].to_string()}),
    );
    socket
}

fn agent_text(frame: &Value, starts: &str) -> bool {
    frame["type"] == "message"
        && frame["message"]["from"] == "agent"
        && frame["message"]["text"]
            .as_str()
            .is_some_and(|text| text.starts_with(starts))
}

/// Every file under `directory`, read whole.
fn files(directory: &std::path::Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path));
        } else if path.is_file() {
            found.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
    found
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// A refused guess; pairing; resuming with the token; the harnesses in the
/// worker's order with their logos; `/agents` in the root, where no Master
/// runs, opening the new-session picker, which holds root text until
/// cancelled; a device behind catching up in one batch; and neither message
/// text nor the device token on disk.
#[test]
fn a_device_pairs_resumes_and_catches_up_through_the_router() {
    let (plugin, _worker, _) = plugin();
    let fixture = &plugin.fixture;
    let mut guess = connect(fixture);
    write(&mut guess, json!({"type": "hello", "token": "guess"}));
    assert_eq!(next_of(&mut guess, "error")["code"], "unauthorized");

    let (first, token, snapshot) = pair(fixture);
    drop(first);
    let mut socket = resume(fixture, &token, &snapshot);
    let mut seen = Vec::new();
    let welcome = socket.until(&mut seen, "the resume", |f| {
        matches!(f["type"].as_str(), Some("welcome" | "snapshot"))
    });
    assert_eq!(welcome["type"], "welcome", "{welcome}");
    // The welcome's or the snapshot's, or the event once the plugin read them.
    let listed = [&welcome["harnesses"], &snapshot["harnesses"]]
        .into_iter()
        .find(|listed| listed.as_array().is_some_and(|listed| !listed.is_empty()))
        .cloned()
        .unwrap_or_else(|| {
            socket.until(&mut seen, "harnesses", |f| f["type"] == "harnesses")["harnesses"].clone()
        });
    let ids: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|harness| harness["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["codex", "omp", "claude", "opencode", "agy"]);
    let codex = &listed[0];
    assert!(
        !codex["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("changes_model_live"))
    );
    for (blob, mime, lead) in [
        (&codex["logo"]["png"], "image/png", &b"\x89PNG"[..]),
        (&codex["logo"]["svg_dark"], "image/svg+xml", &b"<svg"[..]),
    ] {
        let blob = blob.as_str().unwrap().to_owned();
        write(
            &mut socket,
            json!({"type": "fetch", "blob": blob, "request": blob}),
        );
        let fetched = socket.until(&mut seen, "a logo", |f| {
            matches!(f["type"].as_str(), Some("blob" | "error"))
                && (f["blob"] == json!(blob) || f["id"] == json!(blob))
        });
        assert_eq!(
            (&fetched["type"], &fetched["mime"]),
            (&json!("blob"), &json!(mime))
        );
        let data = STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap();
        assert!(data.starts_with(lead));
    }
    let missing = codex["logo"]["png"]
        .as_str()
        .unwrap()
        .replace("codex", "nobody");
    write(
        &mut socket,
        json!({"type": "fetch", "blob": missing, "request": "missing logo"}),
    );
    socket.until(&mut seen, "the missing logo refused", |f| {
        f["type"] == "error" && f["id"] == "missing logo"
    });

    write(
        &mut socket,
        json!({"type": "send", "client_id": "smoke-1", "topic": null, "text": "/agents"}),
    );
    let sent = socket.until(&mut seen, "sent", |f| f["type"] == "sent");
    socket.until(&mut seen, "delivered", |f| {
        f["type"] == "delivered" && f["id"] == sent["id"]
    });
    let picker = socket.until(&mut seen, "the picker", |f| {
        agent_text(f, "New agent session")
    })["message"]
        .clone();
    assert!(picker["topic"].is_null(), "{picker}");
    assert_eq!(picker["buttons"][0][0]["text"], "New chat");
    let sentinel = "app smoke private sentinel";
    write(
        &mut socket,
        json!({"type": "send", "client_id": "smoke-2", "topic": null, "text": sentinel}),
    );
    let held = socket.until(&mut seen, "the picker guard", |f| {
        f["type"] == "message"
            && f["message"]["from"] == "agent"
            && f["message"]["text"]
                .as_str()
                .unwrap()
                .contains("Session selection is active")
    });
    assert!(held["message"]["topic"].is_null());
    let cancel = picker["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .find(|button| button["role"] == "cancel")
        .unwrap()["data"]
        .clone();
    write(
        &mut socket,
        json!({"type": "press", "topic": null, "message": picker["id"], "data": cancel}),
    );
    socket.until(&mut seen, "the picker closed", |f| {
        f["type"] == "message"
            && f["message"]["from"] == "agent"
            && !f["message"]["text"]
                .as_str()
                .unwrap()
                .contains("Session selection is active")
    });
    write(&mut socket, json!({"type": "ping"}));
    socket.until(&mut seen, "pong", |f| f["type"] == "pong");

    // Missed events arrive as one batch after the welcome.
    let mut behind = resume(fixture, &token, &snapshot);
    assert_eq!(frame(&mut behind)["type"], "welcome");
    let batch = frame(&mut behind);
    assert_eq!(batch["type"], "events", "{batch}");
    let events = batch["events"].as_array().unwrap();
    let newest = events
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .max()
        .unwrap();
    assert!(batch["seq"].as_u64().unwrap() >= newest);
    let texts: Vec<&str> = events
        .iter()
        .filter(|e| e["type"] == "message")
        .map(|e| e["message"]["text"].as_str().unwrap())
        .collect();
    assert!(
        texts.iter().any(|t| t.starts_with("New agent session")),
        "{texts:?}"
    );
    assert!(texts.contains(&sentinel), "{texts:?}");

    for (path, bytes) in files(&fixture.directory) {
        assert!(
            !contains(&bytes, sentinel.as_bytes()),
            "message text in {path:?}"
        );
        assert!(
            !contains(&bytes, token.as_bytes()),
            "the device token in {path:?}"
        );
    }
}

/// One GET on a keep-alive connection: status, headers, body.
fn get(stream: &mut TcpStream, url: &str, range: Option<&str>) -> (u16, String, Vec<u8>) {
    let range = range.map_or(String::new(), |range| format!("Range: {range}\r\n"));
    write!(stream, "GET {url} HTTP/1.1\r\nHost: x\r\n{range}\r\n").unwrap();
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let length: usize = head
        .lines()
        .find_map(|line| {
            line.to_lowercase()
                .strip_prefix("content-length:")
                .map(|n| n.trim().parse().unwrap())
        })
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head, body)
}

fn stream(fixture: &Fixture) -> TcpStream {
    let stream = TcpStream::connect(fixture.address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    stream
}

/// An owner photo is kept by content and its media URL streams byte ranges;
/// a video uploads in pieces across a reconnect and sends as a kept video,
/// its upload gone once cancelled; revoking the device ends its connection
/// and its media URL.
#[test]
fn owner_media_streams_uploads_resume_and_revocation_ends_them() {
    let (plugin, _worker, _) = plugin();
    let fixture = &plugin.fixture;
    let (mut socket, token, snapshot) = pair(fixture);
    let mut seen = Vec::new();
    let photo = png(16);
    write(
        &mut socket,
        json!({"type": "send", "client_id": "smoke-photo", "topic": null, "attachments": [
            {"kind": "photo", "mime": "image/png", "data": STANDARD.encode(&photo)}]}),
    );
    let shown = socket.until(&mut seen, "the photo", |f| {
        f["type"] == "message" && f["message"]["client_id"] == "smoke-photo"
    })["message"]
        .clone();
    let blob = &shown["blobs"][0];
    let digest = sha256_hex(&photo);
    assert_eq!(blob["id"], format!("m-{}", &digest[..32]));
    assert_eq!(
        (&blob["width"], &blob["height"], &blob["size"]),
        (&json!(16), &json!(16), &json!(photo.len()))
    );
    write(
        &mut socket,
        json!({"type": "media", "request": "smoke-media", "blob": blob["id"]}),
    );
    let granted = socket.until(&mut seen, "media", |f| {
        f["type"] == "media_result" && f["request"] == "smoke-media"
    });
    let url = granted["url"].as_str().unwrap().to_owned();
    assert!(
        granted["ok"] == true && url.starts_with("/media/"),
        "{granted}"
    );
    write(
        &mut socket,
        json!({"type": "media", "request": "gone", "blob": format!("m-{}", "0".repeat(32))}),
    );
    let gone = socket.until(&mut seen, "unknown media", |f| {
        f["type"] == "media_result" && f["request"] == "gone"
    });
    assert!(gone["ok"] == false && gone.get("gone").is_none(), "{gone}");
    assert_eq!(gone["message"], "Unknown media");
    let mut http = stream(fixture);
    let size = photo.len();
    for (range, status, body) in [
        (Some("bytes=0-1".to_owned()), 206, &photo[..2]),
        (Some("bytes=2-".to_owned()), 206, &photo[2..]),
        (None, 200, &photo[..]),
        (Some(format!("bytes={size}-")), 416, &[][..]),
    ] {
        let (got, head, bytes) = get(&mut http, &url, range.as_deref());
        assert_eq!((got, &bytes[..]), (status, body), "{head}");
        if status != 416 {
            assert!(head.contains("Content-Type: image/png"), "{head}");
        }
    }
    let (status, _, bytes) = get(&mut http, "/media/not-a-token/x.png", None);
    assert!(status == 404 && bytes.is_empty());

    // A video in pieces, resumed on a new connection where the server is.
    let mut video = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    video.resize(5 * 1024 * 1024 + 123, 0);
    let digest = sha256_hex(&video);
    let start = json!({"type": "upload_start", "upload": "smoke-video", "kind": "video",
        "mime": "video/mp4", "size": video.len(), "file_name": "big.mp4"});
    let status = |socket: &mut Client, seen: &mut Vec<Value>| {
        socket.until(seen, "upload status", |f| f["type"] == "upload_status")
    };
    let mut uploading = resume(fixture, &token, &snapshot);
    let mut upload_seen = Vec::new();
    write(&mut uploading, start.clone());
    let mut current = status(&mut uploading, &mut upload_seen);
    assert_eq!(current["received"], 0);
    let chunk = current["chunk"].as_u64().unwrap() as usize;
    let mut offset = 0;
    let mut dropped = false;
    while current["complete"] != true {
        assert!(current.get("message").is_none(), "{current}");
        if !dropped && offset >= video.len() / 2 {
            uploading = resume(fixture, &token, &snapshot);
            upload_seen.clear();
            write(&mut uploading, start.clone());
            current = status(&mut uploading, &mut upload_seen);
            assert_eq!(current["received"], offset);
            dropped = true;
        }
        let end = (offset + chunk).min(video.len());
        write(
            &mut uploading,
            json!({"type": "upload_chunk", "upload": "smoke-video", "offset": offset,
                   "data": STANDARD.encode(&video[offset..end])}),
        );
        current = status(&mut uploading, &mut upload_seen);
        offset = current["received"].as_u64().unwrap() as usize;
    }
    assert!(offset == video.len() && dropped);
    write(
        &mut uploading,
        json!({"type": "send", "client_id": "smoke-video", "topic": null, "text": "the big one",
               "attachments": [{"kind": "video", "mime": "video/mp4", "upload": "smoke-video"}]}),
    );
    uploading.until(&mut upload_seen, "sent", |f| {
        f["type"] == "sent" && f["client_id"] == "smoke-video"
    });
    let shown = uploading.until(&mut upload_seen, "the video", |f| {
        f["type"] == "message" && f["message"]["client_id"] == "smoke-video"
    })["message"]
        .clone();
    assert_eq!(
        (&shown["kind"], &shown["from"]),
        (&json!("video"), &json!("owner"))
    );
    let blob = &shown["blobs"][0];
    assert_eq!(blob["id"], format!("m-{}", &digest[..32]));
    assert_eq!(
        (&blob["mime"], &blob["size"], &blob["file_name"]),
        (&json!("video/mp4"), &json!(video.len()), &json!("big.mp4"))
    );
    assert!(blob["duration_ms"].as_u64().unwrap() > 0 && blob["width"].as_u64().unwrap() > 0);
    write(
        &mut uploading,
        json!({"type": "upload_cancel", "upload": "smoke-video"}),
    );
    write(
        &mut uploading,
        json!({"type": "media", "request": "smoke-video", "blob": blob["id"]}),
    );
    let granted = uploading.until(&mut upload_seen, "media", |f| {
        f["type"] == "media_result" && f["request"] == "smoke-video"
    });
    let tail = video.len() - 4;
    let (status, head, bytes) = get(
        &mut stream(fixture),
        granted["url"].as_str().unwrap(),
        Some(&format!("bytes={tail}-")),
    );
    assert!(status == 206 && bytes == video[tail..], "{head}");
    assert!(head.contains("Content-Type: video/mp4"), "{head}");
    write(
        &mut uploading,
        json!({"type": "send", "client_id": "smoke-video-2", "topic": null,
               "attachments": [{"kind": "video", "mime": "video/mp4", "upload": "smoke-video"}]}),
    );
    uploading.until(&mut upload_seen, "the refused resend", |f| {
        f["type"] == "send_failed" && f["client_id"] == "smoke-video-2"
    });

    let store = crate::app_devices::store_for(&fixture.directory);
    let devices = store.read().unwrap();
    assert_eq!(devices.devices.len(), 1);
    assert_eq!(devices.devices[0].name, "Test iPhone");
    store.revoke(&devices.devices[0].id).unwrap();
    // The connection ends, saying why unless a pong it owed was cut off first.
    if let Some(error) = seen.iter().find(|f| f["type"] == "error") {
        assert_eq!(error["code"], "unauthorized", "{error}");
    } else {
        let deadline = Instant::now() + PATIENCE;
        loop {
            assert!(
                Instant::now() < deadline,
                "the revoked connection stayed open"
            );
            match socket.ws.read() {
                Ok(Message::Text(text)) => {
                    let frame: Value = serde_json::from_str(text.as_str()).unwrap();
                    if frame["type"] == "error" {
                        assert_eq!(frame["code"], "unauthorized", "{frame}");
                        break;
                    }
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
        }
    }
    let (status, _, _) = get(&mut stream(fixture), &url, Some("bytes=0-1"));
    assert_eq!(status, 404, "a revoked device kept its media URL");
}

/// A chat lists the commands it can run; it shows an emoji, then an image
/// picture fetched back whole from a private file; a page pins to it, opens
/// with it, keeps its state, follows a rewrite, sends with its title, goes on
/// the Home Screen with its glance, and has a web app manifest.
#[test]
fn a_chat_has_commands_a_picture_and_pages() {
    let (plugin, _worker, _) = plugin();
    let fixture = &plugin.fixture;
    let (mut socket, _token, snapshot) = pair(fixture);
    let mut seen = Vec::new();
    let chat = topic(&mut socket, &snapshot, &mut seen, "the chat", |t| {
        t["title"] == "Shopping"
    })["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut counter = 0;
    let mut ask =
        |socket: &mut Client, seen: &mut Vec<Value>, kind: &str, action: &str, args: Value| {
            counter += 1;
            let request = format!("{kind}-{counter}");
            write(
                socket,
                json!({"type": kind, "request": request, "action": action, "args": args}),
            );
            socket.until(seen, action, |f| {
                matches!(
                    f["type"].as_str(),
                    Some("agents_result" | "page_result" | "error")
                ) && (f["request"] == json!(request) || f["id"] == json!(request))
            })
        };

    let reply = ask(
        &mut socket,
        &mut seen,
        "agents",
        "commands",
        json!({"topic": chat}),
    );
    assert!(
        reply["type"] == "agents_result" && reply["ok"] == true,
        "{reply}"
    );
    let commands = reply["value"]["commands"].as_array().unwrap();
    let names: Vec<&str> = commands
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted);
    assert_eq!(reply["value"]["live"], false);
    assert!(
        !names.contains(&"queue") && !names.contains(&"session"),
        "{names:?}"
    );
    for name in ["help", "status", "stop", "delete", "progress"] {
        assert!(names.contains(&name), "{names:?}");
    }
    let photo = commands.iter().find(|c| c["name"] == "photo").unwrap();
    assert!(
        photo["hint"] == "<path>" && photo["description"].is_string(),
        "{photo}"
    );
    let refused = ask(
        &mut socket,
        &mut seen,
        "agents",
        "commands",
        json!({"topic": "no-such-chat"}),
    );
    assert_eq!(refused["type"], "error");

    let shown = |socket: &mut Client, seen: &mut Vec<Value>, field: &str, value: Value| {
        socket.until(seen, field, |f| {
            f["type"] == "topic" && f["topic"]["id"] == chat && f["topic"][field] == value
        });
    };
    let reply = ask(
        &mut socket,
        &mut seen,
        "agents",
        "avatar",
        json!({"topic": chat, "emoji": "🦀"}),
    );
    assert!(
        reply["ok"] == true && reply["value"] == json!({}),
        "{reply}"
    );
    shown(&mut socket, &mut seen, "avatar", json!({"emoji": "🦀"}));
    let image = png(64);
    let reply = ask(
        &mut socket,
        &mut seen,
        "agents",
        "avatar",
        json!({"topic": chat, "image": STANDARD.encode(&image), "mime": "image/png"}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let digest = sha256_hex(&image);
    let picture = format!("avatar-{digest}");
    shown(&mut socket, &mut seen, "avatar", json!({"image": picture}));
    write(
        &mut socket,
        json!({"type": "fetch", "blob": picture, "request": "picture"}),
    );
    let blob = socket.until(&mut seen, "the picture", |f| {
        matches!(f["type"].as_str(), Some("blob" | "error"))
    });
    assert_eq!(
        (&blob["type"], &blob["mime"]),
        (&json!("blob"), &json!("image/png"))
    );
    assert_eq!(
        STANDARD.decode(blob["data"].as_str().unwrap()).unwrap(),
        image
    );
    let file = files(&fixture.directory)
        .into_iter()
        .map(|(path, _)| path)
        .find(|path| path.ends_with(format!("app-avatars/{digest}")))
        .unwrap();
    let mode =
        |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&file), mode(file.parent().unwrap())), (0o600, 0o700));
    let refused = ask(
        &mut socket,
        &mut seen,
        "agents",
        "avatar",
        json!({"topic": chat, "image": STANDARD.encode(b"not an image"), "mime": "image/png"}),
    );
    assert_eq!(refused["type"], "error");

    let pages = fixture.directory.join("pages");
    let save_page = |html: &[u8]| {
        std::fs::write(pages.join("smoke-tracker.html"), html).unwrap();
        format!("p{}.smoke-tracker", &sha256_hex(html)[..16])
    };
    let first = save_page(
        b"<!doctype html><html><head><title>Smoke &amp; Tracker</title></head><body>1</body></html>",
    );
    let reply = ask(
        &mut socket,
        &mut seen,
        "page",
        "pin",
        json!({"topic": chat, "blob": first}),
    );
    assert!(
        reply["type"] == "page_result" && reply["ok"] == true,
        "{reply}"
    );
    shown(
        &mut socket,
        &mut seen,
        "pins",
        json!([{"page": "smoke-tracker", "title": "Smoke & Tracker", "blob": first}]),
    );
    let opened = ask(
        &mut socket,
        &mut seen,
        "page",
        "open",
        json!({"page": "smoke-tracker"}),
    );
    assert_eq!(
        opened["data"],
        json!({"blob": first, "title": "Smoke & Tracker", "topic": chat})
    );
    assert_eq!(
        ask(
            &mut socket,
            &mut seen,
            "page",
            "open",
            json!({"page": "missing"})
        )["ok"],
        false
    );
    let loaded = ask(
        &mut socket,
        &mut seen,
        "page",
        "load",
        json!({"blob": first}),
    );
    assert!(loaded["ok"] == true && loaded["data"].is_null(), "{loaded}");
    let data = json!({"sets": [{"exercise": "EZ curl", "kg": 32.5, "reps": 12}]});
    assert_eq!(
        ask(
            &mut socket,
            &mut seen,
            "page",
            "save",
            json!({"blob": first, "data": data})
        )["ok"],
        true
    );
    let state = pages.join("smoke-tracker.state.json");
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(&state).unwrap()).unwrap(),
        data
    );
    assert_eq!(mode(&state), 0o600);
    assert_eq!(
        ask(
            &mut socket,
            &mut seen,
            "page",
            "load",
            json!({"blob": first})
        )["data"],
        data
    );
    let refused = ask(
        &mut socket,
        &mut seen,
        "page",
        "save",
        json!({"blob": first, "data": "x".repeat(256 * 1024)}),
    );
    assert!(refused["ok"] == false && refused["message"].as_str().unwrap().contains("256 KiB"));
    for blob in ["p0011223344556677../escape", "p0011223344556677.missing"] {
        assert_eq!(
            ask(
                &mut socket,
                &mut seen,
                "page",
                "load",
                json!({"blob": blob})
            )["ok"],
            false
        );
    }

    // The agent rewrites it: the pin follows, and the old blob still names its state.
    let second = save_page(
        b"<!doctype html><html><head><title>Smoke tracker v2</title></head><body>2</body></html>",
    );
    shown(
        &mut socket,
        &mut seen,
        "pins",
        json!([{"page": "smoke-tracker", "title": "Smoke tracker v2", "blob": second}]),
    );
    write(
        &mut socket,
        json!({"type": "fetch", "blob": second, "request": "page"}),
    );
    let blob = socket.until(&mut seen, "the page", |f| {
        matches!(f["type"].as_str(), Some("blob" | "error"))
    });
    assert!(
        STANDARD
            .decode(blob["data"].as_str().unwrap())
            .unwrap()
            .ends_with(b"2</body></html>")
    );
    assert_eq!(
        ask(
            &mut socket,
            &mut seen,
            "page",
            "load",
            json!({"blob": first})
        )["data"],
        data
    );

    // Sent from the page in the root chat: the router takes it, and it shows the title.
    let text = "page smoke private sentinel";
    write(
        &mut socket,
        json!({"type": "send", "client_id": "page-send", "topic": null, "text": text, "page": first}),
    );
    let sent = socket.until(&mut seen, "sent", |f| {
        matches!(f["type"].as_str(), Some("sent" | "send_failed"))
    });
    assert_eq!(sent["type"], "sent", "{sent}");
    let message = socket.until(&mut seen, "the page message", |f| {
        f["type"] == "message" && f["message"]["id"] == sent["id"]
    })["message"]
        .clone();
    assert_eq!(message["page"], "Smoke tracker v2");
    assert!(message["text"] == text && message["from"] == "owner" && message["topic"].is_null());
    socket.until(&mut seen, "the router's answer", |f| {
        agent_text(f, "New agent session")
    });

    // On the Home Screen with its chat and glance, which it follows.
    let home = |socket: &mut Client, seen: &mut Vec<Value>, pins: Value| {
        socket.until(seen, "home", |f| f["type"] == "home" && f["pins"] == pins);
    };
    std::fs::write(
        &state,
        json!({"sets": data["sets"], "glance": "Smoke: 1 set"}).to_string(),
    )
    .unwrap();
    assert_eq!(
        ask(
            &mut socket,
            &mut seen,
            "page",
            "home_pin",
            json!({"page": "smoke-tracker"})
        )["ok"],
        true
    );
    let pin = json!({"page": "smoke-tracker", "title": "Smoke tracker v2", "blob": second,
                     "glance": "Smoke: 1 set", "topic": chat});
    home(&mut socket, &mut seen, json!([pin]));
    assert_eq!(
        ask(
            &mut socket,
            &mut seen,
            "page",
            "home_pin",
            json!({"page": "missing"})
        )["ok"],
        false
    );
    std::fs::write(
        &state,
        json!({"sets": data["sets"], "glance": "Smoke: 2 sets"}).to_string(),
    )
    .unwrap();
    let mut changed = pin.clone();
    changed["glance"] = json!("Smoke: 2 sets");
    home(&mut socket, &mut seen, json!([changed]));
    let mut web = stream(fixture);
    write!(web, "GET /pin.webmanifest?page=smoke-tracker&title=Smoke%20tracker HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = Vec::new();
    web.read_to_end(&mut response).unwrap();
    let response = String::from_utf8(response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(
        head.starts_with("HTTP/1.1 200") && head.contains("application/manifest+json"),
        "{head}"
    );
    let manifest: Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        (&manifest["start_url"], &manifest["name"]),
        (&json!("/?pin=smoke-tracker"), &json!("Smoke tracker"))
    );
    assert_eq!(
        ask(
            &mut socket,
            &mut seen,
            "page",
            "home_unpin",
            json!({"page": "smoke-tracker"})
        )["ok"],
        true
    );
    home(&mut socket, &mut seen, json!([]));
    assert_eq!(
        ask(
            &mut socket,
            &mut seen,
            "page",
            "unpin",
            json!({"topic": chat, "page": "smoke-tracker"})
        )["ok"],
        true
    );
    socket.until(&mut seen, "unpinned", |f| {
        f["type"] == "topic"
            && f["topic"]["id"] == chat
            && f["topic"]["pins"].as_array().is_none_or(Vec::is_empty)
    });
}
