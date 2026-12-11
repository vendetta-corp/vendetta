//! Requests: uploads, chat pictures, refusals, and calls waiting their turn.
use super::*;

#[test]
fn uploads_round_trip_and_invalid_media_is_rejected() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"send","client_id":"bad","topic":topic,
               "attachments":[{"kind":"photo","mime":"image/heic","data":STANDARD.encode(b"nope")}]}),
    );
    assert_eq!(next_of(&mut socket, "send_failed")["client_id"], "bad");
    write(
        &mut socket,
        json!({"type":"send","client_id":"doc","topic":topic,"text":"notes",
               "attachments":[{"kind":"document","mime":"text/plain","file_name":"n.txt",
                               "data":STANDARD.encode(b"file body")}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    let blob = message["blobs"][0]["id"].as_str().unwrap();
    write(&mut socket, json!({"type":"fetch","blob":blob}));
    let fetched = next_of(&mut socket, "blob");
    assert_eq!(
        STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap(),
        b"file body"
    );
}

#[test]
fn a_voice_note_is_as_long_as_the_server_measures_it() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, snapshot) = pair(&fixture);
    assert_eq!(snapshot["features"]["voice_max_seconds"], 900);
    assert!(snapshot["features"].get("master_project").is_none());
    // Three seconds of 8 kHz WAV, declared as far longer.
    let samples = 8_000 * 3;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&8_000u32.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    write(
        &mut socket,
        json!({"type":"send","client_id":"v","topic":topic,
               "attachments":[{"kind":"voice","mime":"audio/wav","duration":999,
                               "data":STANDARD.encode(&wav)}]}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(message["blobs"][0]["duration"], 3);
}

#[test]
fn chat_pictures_are_set_shown_to_every_device_and_fetched() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let (mut other, _, _) = pair(&fixture);
    let avatar = |socket: &mut Client, request: &str, args: Value| {
        write(
            socket,
            json!({"type":"agents","request":request,"action":"avatar","args":args}),
        );
        loop {
            let reply = next(socket);
            if reply["type"] == "agents_result" || reply["type"] == "error" {
                return reply;
            }
        }
    };
    let set = avatar(&mut socket, "e", json!({"topic":topic,"emoji":" 🦀 "}));
    assert_eq!(set["ok"], true, "{set}");
    assert_eq!(set["value"], json!({}));
    let shown = next_of(&mut other, "topic");
    assert_eq!(shown["topic"]["avatar"], json!({"emoji":"🦀"}));

    // A real one-pixel PNG.
    let png = STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
        .unwrap();
    let set = avatar(
        &mut socket,
        "i",
        json!({"topic":topic,"image":STANDARD.encode(&png),"mime":"image/png"}),
    );
    assert_eq!(set["ok"], true, "{set}");
    let shown = next_of(&mut other, "topic");
    let id = shown["topic"]["avatar"]["image"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(id.starts_with("avatar-"), "{id}");
    write(&mut other, json!({"type":"fetch","blob":id,"request":"f"}));
    let fetched = next_of(&mut other, "blob");
    assert_eq!(fetched["mime"], "image/png");
    assert_eq!(
        STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap(),
        png
    );
    // A device that connects later sees it in its snapshot.
    let (_late, _, snapshot) = pair(&fixture);
    assert_eq!(snapshot["topics"][0]["avatar"], json!({"image": id}));

    for (request, args) in [
        (
            "both",
            json!({"topic":topic,"emoji":"🦀","image":STANDARD.encode(&png),"mime":"image/png"}),
        ),
        ("spaced", json!({"topic":topic,"emoji":"a b"})),
        (
            "encoding",
            json!({"topic":topic,"image":"%%%","mime":"image/png"}),
        ),
        (
            "type",
            json!({"topic":topic,"image":STANDARD.encode(&png),"mime":"image/jpeg"}),
        ),
        (
            "text",
            json!({"topic":topic,"image":STANDARD.encode(b"plain text"),"mime":"image/png"}),
        ),
        ("root", json!({"emoji":"🦀"})),
        ("unknown", json!({"topic":"t1","emoji":"🦀"})),
    ] {
        let refused = avatar(&mut socket, request, args);
        assert_eq!(refused["type"], "error", "{request}: {refused}");
        assert_eq!(refused["id"], request);
    }
    assert_eq!(
        fixture.hub.lock().topic(&topic).unwrap().avatar,
        Some(wire::Avatar {
            emoji: None,
            image: Some(id.clone()),
            generated: false,
        })
    );

    let removed = avatar(&mut socket, "r", json!({"topic":topic}));
    assert_eq!(removed["ok"], true, "{removed}");
    let shown = next_of(&mut other, "topic");
    assert!(shown["topic"].get("avatar").is_none(), "{shown}");
    write(&mut other, json!({"type":"fetch","blob":id,"request":"g"}));
    assert_eq!(next_of(&mut other, "error")["id"], "g");
}

#[test]
fn the_admin_flag_is_read_again_before_refusing_admin_only() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "people" => Some(Ok(
            json!({"me": {"name": "georgi", "display_name": "Georgi", "admin": true}, "people": []}),
        )),
        "people_update" => Some(Ok(json!({"job": null}))),
        _ => Some(Err("unexpected".into())),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    // The plugin started believing it is not the admin; the worker now says it is.
    write(
        &mut socket,
        json!({"type":"people","request":"a","action":"update"}),
    );
    let reply = next_of(&mut socket, "people_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"], json!({"job": null}));
    // Once read, the flag holds: no second `people` call.
    write(
        &mut socket,
        json!({"type":"people","request":"b","action":"update"}),
    );
    assert_eq!(next_of(&mut socket, "people_result")["ok"], true);
    let methods = |calls: &Mutex<Vec<(String, Value)>>| -> Vec<String> {
        calls
            .lock()
            .unwrap()
            .iter()
            .map(|(method, _)| method.clone())
            .collect()
    };
    assert_eq!(
        methods(&calls),
        ["people", "people_update", "people_update"]
    );
    // A person who is not the admin is still refused, sending nothing else.
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "people" => Some(Ok(
            json!({"me": {"name": "ana", "display_name": "Ana", "admin": false}, "people": []}),
        )),
        _ => Some(Ok(json!({}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"people","request":"c","action":"update"}),
    );
    let reply = next_of(&mut socket, "people_result");
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["reason"], "admin_only");
    assert_eq!(methods(&calls), ["people"]);
}

#[test]
fn a_prompt_for_another_workers_chat_is_refused_on_a_worker() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let topic = app.create("✓ checkout copy", None).unwrap().thread.unwrap();
    let (vm, desk) = ("8899aabbccddeeff", "00112233aabbccdd");
    let inner = vendetta_protocol::serialized_key("conversation", &["omp", "session-a"]);
    {
        let mut state = fixture.hub.lock();
        state.set_worker_id(Some(desk.to_owned()));
        state.set_chats(vec![crate::app::BoundChat {
            topic: topic.clone(),
            conversation_key: vendetta_protocol::worker_key(vm, &inner).unwrap(),
            ..Default::default()
        }]);
    }
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"send","client_id":"lost","topic":topic,"text":"hello"}),
    );
    let failed = next_of(&mut socket, "send_failed");
    assert_eq!(failed["client_id"], "lost");
    assert_eq!(failed["message"], ELSEWHERE);
    assert_eq!(failed["reason"], "worker_unreachable");
    // The endpoint names itself: a client paired here never falls back from it.
    assert_eq!(fixture.hub.lock().snapshot_json()["self_worker"], desk);
    assert!(
        fixture.hub.lock().snapshot_json()["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|message| message["topic"] != json!(topic)),
        "nothing kept for the chat"
    );
    // Nor a press, a queue edit, or a change to the chat: read-only here.
    for frame in [
        json!({"type":"press","topic":topic,"message":"1","data":"yes","request":"p1"}),
        json!({"type":"queue","request":"q1","topic":topic,"action":"add","text":"later"}),
        json!({"type":"agents","request":"a1","action":"rename","args":{"topic":topic,"name":"x"}}),
        json!({"type":"agents","request":"a2","action":"stop","args":{"topic":topic}}),
        json!({"type":"agents","request":"a3","action":"managers","args":{"topic":"other","managers":[topic]}}),
    ] {
        write(&mut socket, frame.clone());
        let error = next_of(&mut socket, "error");
        assert_eq!(error["message"], ELSEWHERE, "{frame}");
        assert_eq!(error["reason"], "worker_unreachable", "{frame}");
    }
    // The worker's own chat takes it.
    fixture.hub.lock().set_worker_id(Some(vm.to_owned()));
    write(
        &mut socket,
        json!({"type":"send","client_id":"kept","topic":topic,"text":"hello"}),
    );
    assert_eq!(next_of(&mut socket, "sent")["client_id"], "kept");
}

#[test]
fn sandbox_refusals_reach_devices_as_a_reason_and_a_sentence() {
    let (reason, message) = explain(&anyhow::anyhow!(
        "sandbox_stopped: The sandbox groceries is stopped."
    ));
    assert_eq!(json!(reason), "sandbox_stopped");
    assert_eq!(message, "The sandbox groceries is stopped.");
    for (code, reason) in [
        ("sandbox_unreachable", wire::Refusal::Unreachable),
        ("sandbox_unavailable", wire::Refusal::Unavailable),
        ("sandbox_unsupported", wire::Refusal::Unsupported),
    ] {
        let text = format!("{code}: Why.");
        assert_eq!(wire::Refusal::parse(&text), Some((reason, "Why.")));
        // Without a sentence, the plugin's own.
        let bare = format!("{code}: ");
        assert_eq!(
            wire::Refusal::parse(&bare),
            Some((reason, reason.sentence()))
        );
    }
    let (reason, message) = explain(&anyhow::anyhow!("No live agent"));
    assert_eq!(message, "No live agent");
    assert!(reason.is_none());
    assert_eq!(wire::Refusal::parse("sandbox_rebooting: x"), None);
    assert_eq!(wire::Refusal::parse("The sandbox_stopped: x"), None);
}

/// A device's burst of reads on connect: more than run at once wait their
/// turn and all are answered; only past a connection's queue is one refused
/// `busy`, having run nothing.
#[test]
fn a_burst_of_calls_waits_its_turn_and_every_one_is_answered() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), |method, _| match method {
        "scheduler_status" => {
            // sleep-ok: the stand-in worker's call takes a while, so calls queue
            thread::sleep(Duration::from_millis(20));
            Some(Ok(json!({"running":true,"schedules":[]})))
        }
        _ => Some(Ok(json!({}))),
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let answered = |socket: &mut Client, count: usize| {
        let mut ok = std::collections::HashSet::new();
        let mut busy = std::collections::HashSet::new();
        while ok.len() + busy.len() < count {
            let value = next(socket);
            match value["type"].as_str() {
                Some("schedule_result") => {
                    assert_eq!(value["ok"], true, "{value}");
                    ok.insert(value["request"].as_str().unwrap().to_owned());
                }
                Some("error") => {
                    assert_eq!(value["code"], "busy", "{value}");
                    busy.insert(value["id"].as_str().unwrap().to_owned());
                }
                _ => {}
            }
        }
        (ok, busy)
    };
    for request in 0..20 {
        write(
            &mut socket,
            json!({"type":"schedule","request":format!("a{request}"),"action":"list"}),
        );
    }
    let (ok, busy) = answered(&mut socket, 20);
    assert_eq!((ok.len(), busy.len()), (20, 0));

    // Past what one connection may have waiting, the rest are refused busy and never run.
    let before = calls.lock().unwrap().len();
    let sent = MAX_CALLS + MAX_WAITING_PER_CONNECTION + 10;
    for request in 0..sent {
        write(
            &mut socket,
            json!({"type":"schedule","request":format!("b{request}"),"action":"list"}),
        );
    }
    let (ok, busy) = answered(&mut socket, sent);
    assert!(!busy.is_empty(), "nothing was refused");
    assert!(
        ok.len() >= MAX_CALLS + MAX_WAITING_PER_CONNECTION,
        "{}",
        ok.len()
    );
    assert!(ok.is_disjoint(&busy));
    // sleep-ok: a window in which a refused call must not run
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        calls.lock().unwrap().len() - before,
        ok.len(),
        "a refused call ran"
    );
}

#[test]
fn videos_and_large_documents_upload_in_pieces_and_send_as_kept_files() {
    use std::io::{Read, Write};
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let video = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    let large: Vec<u8> = (0..21 * 1024 * 1024).map(|i| (i % 253) as u8).collect();
    let upload =
        |socket: &mut Client, id: &str, kind: &str, mime: &str, name: &str, bytes: &[u8]| {
            write(
                socket,
                json!({"type":"upload_start","upload":id,"kind":kind,"mime":mime,
                   "size":bytes.len(),"file_name":name}),
            );
            let mut status = next_of(socket, "upload_status");
            assert_eq!(status["received"], 0, "{status}");
            let chunk = status["chunk"].as_u64().unwrap() as usize;
            let mut offset = 0;
            while status["complete"] != true {
                let piece = &bytes[offset..(offset + chunk).min(bytes.len())];
                write(
                    socket,
                    json!({"type":"upload_chunk","upload":id,"offset":offset,
                       "data":STANDARD.encode(piece)}),
                );
                status = next_of(socket, "upload_status");
                assert!(status.get("message").is_none(), "{status}");
                offset = status["received"].as_u64().unwrap() as usize;
                // A dropped connection resumes where the server is.
                if offset > 0 && offset < bytes.len() && kind == "document" && offset == chunk {
                    write(
                        socket,
                        json!({"type":"upload_start","upload":id,"kind":kind,"mime":mime,
                           "size":bytes.len(),"file_name":name}),
                    );
                    let resumed = next_of(socket, "upload_status");
                    assert_eq!(resumed["received"], offset, "{resumed}");
                }
            }
            assert_eq!(offset, bytes.len());
        };
    // A piece of an upload the server does not hold says so.
    write(
        &mut socket,
        json!({"type":"upload_chunk","upload":"nope","offset":0,"data":"AA=="}),
    );
    let unknown = next_of(&mut socket, "upload_status");
    assert!(
        unknown["message"]
            .as_str()
            .unwrap()
            .contains("no longer held"),
        "{unknown}"
    );
    // An unfinished upload cannot be sent.
    write(
        &mut socket,
        json!({"type":"upload_start","upload":"half","kind":"video","mime":"video/mp4","size":video.len()}),
    );
    next_of(&mut socket, "upload_status");
    write(
        &mut socket,
        json!({"type":"send","client_id":"early","topic":topic,
               "attachments":[{"kind":"video","mime":"video/mp4","upload":"half"}]}),
    );
    let early = next_of(&mut socket, "send_failed");
    assert!(
        early["message"].as_str().unwrap().contains("not finished"),
        "{early}"
    );

    upload(&mut socket, "v", "video", "video/mp4", "clip.mp4", &video);
    upload(
        &mut socket,
        "d",
        "document",
        "text/html",
        "page.html",
        &large,
    );
    // A video's upload is not a document.
    write(
        &mut socket,
        json!({"type":"send","client_id":"wrong","topic":topic,
               "attachments":[{"kind":"document","mime":"video/mp4","upload":"v"}]}),
    );
    next_of(&mut socket, "send_failed");
    for (client, kind, id, mime) in [
        ("cv", "video", "v", "video/mp4"),
        ("cd", "document", "d", "text/html"),
    ] {
        write(
            &mut socket,
            json!({"type":"send","client_id":client,"topic":topic,
                   "attachments":[{"kind":kind,"mime":mime,"upload":id}]}),
        );
        next_of(&mut socket, "sent");
        let message = next_of(&mut socket, "message")["message"].clone();
        assert_eq!(message["kind"], kind, "{message}");
        let blob = message["blobs"][0].clone();
        let blob_id = blob["id"].as_str().unwrap().to_owned();
        assert!(crate::media_store::is_pinned(&blob_id), "{blob}");
        write(&mut socket, json!({"type":"upload_cancel","upload":id}));
        write(
            &mut socket,
            json!({"type":"media","request":"r","blob":blob_id}),
        );
        let granted = next_of(&mut socket, "media_result");
        let url = granted["url"].as_str().unwrap().to_owned();
        let mut stream = TcpStream::connect(fixture.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            stream,
            "HEAD {url} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut head = String::new();
        stream.read_to_string(&mut head).unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        if kind == "video" {
            assert_eq!(blob["file_name"], "clip.mp4");
            assert!(blob["duration_ms"].as_u64().unwrap() > 0, "{blob}");
            assert!(head.contains("Content-Type: video/mp4"), "{head}");
            assert!(!head.contains("attachment"), "{head}");
        } else {
            assert_eq!(blob["size"], large.len());
            // An owner's page is never served as one on this origin.
            assert!(
                head.contains("Content-Type: application/octet-stream"),
                "{head}"
            );
            assert!(head.contains("Content-Disposition: attachment"), "{head}");
            assert!(head.contains("X-Content-Type-Options: nosniff"), "{head}");
        }
    }
    // Cancelled once sent: the kept copies stay, the uploads go.
    write(
        &mut socket,
        json!({"type":"send","client_id":"again","topic":topic,
               "attachments":[{"kind":"video","mime":"video/mp4","upload":"v"}]}),
    );
    next_of(&mut socket, "send_failed");
}

#[test]
fn a_message_carries_seven_uploaded_videos() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    let video = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    let ids: Vec<String> = (0..7).map(|index| format!("m-u{index}")).collect();
    for id in &ids {
        write(
            &mut socket,
            json!({"type":"upload_start","upload":id,"kind":"video","mime":"video/mp4",
                   "size":video.len(),"file_name":"clip.mp4"}),
        );
        next_of(&mut socket, "upload_status");
        write(
            &mut socket,
            json!({"type":"upload_chunk","upload":id,"offset":0,"data":STANDARD.encode(&video)}),
        );
        let status = next_of(&mut socket, "upload_status");
        assert_eq!(status["complete"], true, "{status}");
    }
    let attachments: Vec<_> = ids
        .iter()
        .map(|id| json!({"kind":"video","mime":"video/mp4","upload":id}))
        .collect();
    write(
        &mut socket,
        json!({"type":"send","client_id":"seven","topic":topic,"attachments":attachments}),
    );
    next_of(&mut socket, "sent");
    let message = next_of(&mut socket, "message")["message"].clone();
    assert_eq!(message["kind"], "album", "{message}");
    assert_eq!(message["blobs"].as_array().unwrap().len(), 7, "{message}");
}

#[test]
fn a_send_again_after_a_dropped_link_is_answered_with_its_first_result() {
    let fixture = fixture();
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let group = app.create_group("vendetta", "vendetta").unwrap();
    let topic = app
        .create("✓ vendetta / tests", Some(&group))
        .unwrap()
        .thread
        .unwrap();
    let (mut socket, token, _) = pair(&fixture);
    let send = json!({"type":"send","client_id":"retry-1","topic":topic,"text":"run the tests"});
    write(&mut socket, send.clone());
    let first = next_of(&mut socket, "sent");
    // The link dropped before the reply; the device sends it again on a new one.
    drop(socket);
    let mut socket = connect(&fixture);
    write(&mut socket, json!({"type":"hello","token":token}));
    next_of(&mut socket, "snapshot");
    write(&mut socket, send);
    let again = next_of(&mut socket, "sent");
    assert_eq!(again["id"], first["id"], "{again}");
    let state = fixture.hub.lock();
    let messages = state.messages.get(&Some(topic.clone())).unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.client_id.as_deref() == Some("retry-1"))
            .count(),
        1
    );
    assert_eq!(state.incoming.len(), 1, "the agent gets it once");
    drop(state);
    // Another device's same ID is its own send.
    let (mut other, _, _) = pair(&fixture);
    write(
        &mut other,
        json!({"type":"send","client_id":"retry-1","topic":topic,"text":"another"}),
    );
    assert_ne!(next_of(&mut other, "sent")["id"], first["id"]);
}
