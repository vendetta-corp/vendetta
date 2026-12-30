//! The owner's photos and files for an agent on another machine: another
//! worker's, or any agent from the coordinator's app, whose plugin's disk no
//! agent reads. Photos go as bytes for that worker to write, files in pieces;
//! `/photo PATH` reads there.

use super::*;

fn photo_update(router: &Router, harness: &Arc<Mutex<Harness>>) -> Incoming {
    harness.lock().photos.insert("image".into(), image_bytes());
    let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    incoming.text = Some("Look".into());
    incoming.photo = Some(vendetta_media::RemotePhoto {
        id: "image".into(),
        unique_id: "unique".into(),
        size: Some(image_bytes().len() as u64),
    });
    incoming
}

fn prompts(harness: &Arc<Mutex<Harness>>) -> Vec<(String, Value)> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "send_message" | "send_image"))
        .cloned()
        .collect()
}

/// A Claude agent (no native images) the router reaches as `place` says.
fn claude_fixture(place: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", false);
    {
        let mut h = harness.lock();
        h.agents[0]["provider"] = json!("claude");
        match place {
            "worker" => {
                h.agents[0]["worker"] = json!({"id": "57d7de7dc0f986f4", "name": "mac"});
            }
            "coordinator" => h.away_from_worker = true,
            "headless" => h.agents[0]["headless"] = json!(true),
            _ => {}
        }
    }
    router.tick().unwrap();
    (directory, harness, router)
}

#[test]
fn a_photo_for_an_agent_on_another_machine_goes_as_bytes_and_no_file_is_written_here() {
    for place in ["worker", "coordinator"] {
        let (directory, harness, mut router) = claude_fixture(place);
        let incoming = photo_update(&router, &harness);
        harness.lock().rich_updates.push(incoming);
        router.tick().unwrap();
        let sent = prompts(&harness);
        assert_eq!(sent.len(), 1, "{place}: {sent:?}");
        assert_eq!(sent[0].0, "send_image", "{place}");
        assert_eq!(sent[0].1["text"], "Look", "{place}");
        assert_eq!(sent[0].1["images"].as_array().unwrap().len(), 1, "{place}");
        assert!(
            !directory.path().join("state.media").exists(),
            "{place}: a file was written where its agent cannot read it"
        );
    }
}

#[test]
fn a_photo_for_a_local_agent_without_native_images_is_still_a_file_here() {
    for place in ["local", "headless"] {
        let (_directory, harness, mut router) = claude_fixture(place);
        let incoming = photo_update(&router, &harness);
        harness.lock().rich_updates.push(incoming);
        router.tick().unwrap();
        let sent = prompts(&harness);
        assert_eq!(sent.len(), 1, "{place}: {sent:?}");
        assert_eq!(sent[0].0, "send_message", "{place}");
        assert!(
            sent[0].1["text"]
                .as_str()
                .unwrap()
                .contains("private local image file"),
            "{place}"
        );
    }
}

#[test]
fn a_document_for_an_agent_on_another_machine_is_written_on_its_worker() {
    for place in ["worker", "coordinator"] {
        let (directory, harness, mut router) = claude_fixture(place);
        harness
            .lock()
            .documents
            .insert("file".into(), b"zip bytes".to_vec());
        let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        incoming.document = Some(remote_document("file"));
        harness.lock().rich_updates.push(incoming);
        router.tick().unwrap();
        let sent = prompts(&harness);
        assert_eq!(sent.len(), 1, "{place}: {sent:?}");
        assert_eq!(sent[0].0, "send_message", "{place}");
        let paths = document_paths(sent[0].1["text"].as_str().unwrap());
        assert_eq!(
            paths,
            vec![PathBuf::from(
                "/remote/worker-files.media/document-upload-0.zip"
            )],
            "{place}"
        );
        let h = harness.lock();
        assert_eq!(h.staged["upload-0"].0, b"zip bytes", "{place}");
        assert!(
            !directory.path().join("state.media").exists(),
            "{place}: a file was written where its agent cannot read it"
        );
    }
}

#[test]
fn a_kept_video_for_an_agent_on_another_machine_goes_in_pieces() {
    let (directory, harness, mut router) = claude_fixture("coordinator");
    // More than one piece's worth.
    let size = vendetta_protocol::rpc::people::MAX_STAGED_PIECE + 1000;
    let video: Vec<u8> = (0..size).map(|index| (index % 251) as u8).collect();
    let kept = directory.path().join("kept-video");
    std::fs::write(&kept, &video).unwrap();
    harness.lock().kept_files.insert("clip".into(), kept);
    let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    let mut document = remote_document("clip");
    document.kept = true;
    document.video = true;
    document.mime_type = Some("video/quicktime".into());
    document.size = Some(size as u64);
    incoming.document = Some(document);
    harness.lock().rich_updates.push(incoming);
    router.tick().unwrap();
    let sent = prompts(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let text = sent[0].1["text"].as_str().unwrap();
    assert!(
        text.contains("/remote/worker-files.media/video-upload-0.mov"),
        "{text}"
    );
    let h = harness.lock();
    let pieces = h
        .calls
        .iter()
        .filter(|(name, _)| name == "stage_agent_file")
        .count();
    assert_eq!(pieces, 2);
    assert_eq!(h.staged["upload-0"].0, video);
    assert!(!directory.path().join("state.media").exists());
}

#[test]
fn photo_reads_an_agent_on_another_machines_file_on_its_worker() {
    for place in ["worker", "coordinator"] {
        let (directory, harness, mut router) = claude_fixture(place);
        // A file here at the same path is never opened.
        let path = directory.path().join("shot.png");
        std::fs::write(&path, b"not an image").unwrap();
        harness
            .lock()
            .sandbox_files
            .insert(path.display().to_string(), image_bytes());
        update(
            &mut router,
            &harness,
            1,
            &format!("/photo {}", path.display()),
            false,
        );
        router.tick().unwrap();
        let h = harness.lock();
        assert_eq!(h.sent_images[0].1, image_bytes(), "{place}");
        assert!(
            h.calls
                .iter()
                .any(|(name, args)| name == "read_agent_file_image"
                    && args["path"] == path.display().to_string()),
            "{place}"
        );
    }
}

#[test]
fn a_reply_from_an_agent_on_another_machine_brings_its_images_loaded_there() {
    for place in ["worker", "coordinator"] {
        let (directory, harness, mut router) = claude_fixture(place);
        // A file here at the path the reply names is never opened.
        let here = directory.path().join("shot.png");
        std::fs::write(&here, image_bytes()).unwrap();
        let image = STANDARD.encode(image_bytes());
        harness.lock().batches.insert(
            Some("baseline".into()),
            json!({"cursor":"next","supported":true,"has_more":false,"reset":false,"untrusted":true,
            "messages":[
                {"id":"r1","text":"Here it is.","images":[{"mime_type":"image/png","data":image}]},
                {"id":"r2","text":"Named a file.","image_refs":[here.display().to_string()]},
                {"id":"r3","text":"Could not load.","images_error":"too large"},
            ]}),
        );
        router.tick().unwrap();
        assert_eq!(
            replies(&harness),
            ["Here it is.", "Named a file.", "Could not load."],
            "{place}"
        );
        let h = harness.lock();
        assert_eq!(h.sent_images.len(), 1, "{place}");
        assert_eq!(h.sent_images[0].1, image_bytes(), "{place}");
        assert!(
            h.calls
                .iter()
                .filter(|(name, _)| name == "read_agent_messages")
                .all(|(_, args)| args["load_images"] == true),
            "{place}"
        );
    }
}

#[test]
fn a_local_agents_reply_images_are_read_here_as_before() {
    let (_directory, harness, mut router) = claude_fixture("local");
    router.tick().unwrap();
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "read_agent_messages")
            .all(|(_, args)| args.get("load_images").is_none())
    );
}

/// A page an agent on another machine links is read there and attached here under
/// its worker's name, whichever client its link names; another site's link, one
/// whose page cannot be read, and an ordinary file's stay as written, in a
/// folder called `pages` too.
#[test]
fn the_app_shows_the_pages_of_an_agent_on_another_machine() {
    let web = "https://example.com/?page=2";
    let own = "file:///home/m/.local/state/vendetta/pages";
    for place in ["worker", "coordinator"] {
        let (directory, harness, mut router) = claude_fixture(place);
        let pages = directory.path().join("pages");
        router.pages = pages.clone();
        fs::create_dir_all(&pages).unwrap();
        // This machine's own page of that name is never the other's.
        fs::write(pages.join("plan.html"), "this machine's").unwrap();
        {
            let mut h = harness.lock();
            h.shows_pages = true;
            let relay = if place == "worker" { "desk" } else { "mac" };
            h.fleet_app = Some(("wss://hub.ts.net/v1".into(), relay.into()));
            h.fleet_id = (place == "coordinator").then(|| "57d7de7dc0f986f4".into());
            h.workers = Some(json!({"workers": [
                {"id": "57d7de7dc0f986f4", "name": "mac", "state": "linked",
                 "app_url": "wss://mac.ts.net:8743/v1"}]}));
            h.worker_pages.insert("plan".into(), b"the plan".to_vec());
            h.worker_pages.insert("board".into(), b"the board".to_vec());
            h.batches.insert(
                Some("baseline".into()),
                batch(
                    "next",
                    &[(
                        "r1",
                        &format!(
                            "[a](https://hub.ts.net/?page=mac~plan) \
                             [b](https://mac.ts.net:8743/?page=board) \
                             [c]({own}/plan.html) [d]({own}/no.html) \
                             [e](https://hub.ts.net/?page=mac~no) [f]({web}) \
                             [g](file:///home/m/site/pages/plan.html)"
                        ),
                    )],
                    false,
                ),
            );
            h.calls.clear();
        }
        router.tick().unwrap();
        let copy = |page: &str| pages.join(format!("mac~{page}.html"));
        assert_eq!(fs::read(copy("plan")).unwrap(), b"the plan", "{place}");
        assert_eq!(fs::read(copy("board")).unwrap(), b"the board", "{place}");
        assert_eq!(
            fs::read(pages.join("plan.html")).unwrap(),
            b"this machine's"
        );
        assert_eq!(
            replies(&harness),
            [format!(
                "[a](file://{0}) [b](file://{1}) [c](file://{0}) d \
                 [e](https://hub.ts.net/?page=mac~no) [f]({web}) \
                 [g](file:///home/m/site/pages/plan.html)",
                copy("plan").display(),
                copy("board").display()
            )],
            "{place}"
        );
        let asked: Vec<Value> = harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "read_page")
            .map(|(_, args)| args.clone())
            .collect();
        assert_eq!(
            asked,
            ["plan", "board", "no"].map(|page| json!({"page": page, "at": "mac"})),
            "{place}: each page once"
        );
    }
}

/// Pages not handed over in time stay links, which read them again once opened: a
/// reply waits for one alone, less than its 20 s for all.
#[test]
fn pages_not_handed_over_in_time_are_asked_for_again_when_opened() {
    for (place, sandboxed, name) in [
        ("worker", false, "mac~"),
        ("worker", true, "mac~groceries--"),
        ("local", true, "groceries--"),
    ] {
        let (directory, harness, mut router) = claude_fixture(place);
        router.pages = directory.path().join("pages");
        {
            let mut h = harness.lock();
            h.shows_pages = true;
            h.silent_pages = Some(Vec::new());
            if sandboxed {
                h.agents[0]["sandbox"] = json!({"name": "groceries", "state": "running",
                    "pid": 5, "pane": "%3", "window": "@1", "session": "$0", "host_pane": null});
            }
            let own = "file:///home/m/.local/state/vendetta/pages";
            let links = format!("[a]({own}/a.html) [b]({own}/b.html) [c]({own}/c.html)");
            h.batches.insert(
                Some("baseline".into()),
                batch("next", &[("r1", &links)], false),
            );
        }
        router.tick().unwrap();
        let shown =
            ["a", "b", "c"].map(|page| format!("[{page}](https://own.ts.net/?page={name}{page})"));
        assert_eq!(replies(&harness), [shown.join(" ")], "{place} {sandboxed}");
        let waits = harness.lock().silent_pages.clone().unwrap();
        assert_eq!(waits.len(), 1, "{place} {sandboxed}");
        assert!(waits[0] <= Duration::from_secs(20), "{waits:?}");
    }
}

/// The coordinator's link to a page of a worker the agent does not run on stays as
/// it is: its own worker is never asked for that page, of which it may have a copy.
#[test]
fn a_link_to_a_third_workers_page_stays_as_it_is() {
    let text = "[a](https://hub.ts.net/?page=mini~plan) https://hub.ts.net/?page=mini~plan";
    for (place, sandboxed) in [("worker", false), ("local", false), ("worker", true)] {
        let (directory, harness, mut router) = claude_fixture(place);
        let pages = directory.path().join("pages");
        router.pages = pages.clone();
        fs::create_dir_all(&pages).unwrap();
        {
            let mut h = harness.lock();
            h.shows_pages = true;
            let relay = if place == "worker" { "desk" } else { "mac" };
            h.fleet_app = Some(("wss://hub.ts.net/v1".into(), relay.into()));
            if sandboxed {
                h.agents[0]["sandbox"] = json!({"name": "groceries", "state": "running",
                    "pid": 5, "pane": "%3", "window": "@1", "session": "$0", "host_pane": null});
            }
            for copy in ["mini~plan", "groceries--mini~plan"] {
                h.worker_pages.insert(copy.into(), b"old".to_vec());
            }
            if place == "local" {
                fs::write(pages.join("mini~plan.html"), "old").unwrap();
            }
            h.batches.insert(
                Some("baseline".into()),
                batch("next", &[("r1", text)], false),
            );
        }
        router.tick().unwrap();
        assert_eq!(replies(&harness), [text], "{place} {sandboxed}");
        let asked = |name: &str| {
            harness
                .lock()
                .calls
                .iter()
                .any(|(called, _)| called == name)
        };
        assert!(!asked("read_page"), "{place} {sandboxed}");
    }
}

/// A page of another person's shared sandbox agent is read by the agent's handle,
/// which reaches that person's worker, from the coordinator's app as well. No name
/// reaches it, so one not handed over in time keeps its label.
#[test]
fn a_shared_agents_page_is_read_by_its_handle() {
    for (away, silent) in [(true, false), (false, false), (true, true)] {
        let (directory, harness, mut router) = platform_fixture("idle", false);
        let pages = directory.path().join("pages");
        router.pages = pages.clone();
        let mut agent = super::sandbox_agents::sandbox_agent("idle", 170);
        let own = agent["conversation_key"].clone();
        agent["shared"] = json!({"by": "Ana", "person": "ana", "key": own, "state": "linked"});
        for field in ["process_key", "conversation_key"] {
            let key = agent[field].as_str().unwrap();
            agent[field] = json!(vendetta_protocol::peer_key("ana", key).unwrap());
        }
        {
            let mut h = harness.lock();
            h.shows_pages = true;
            h.fleet_app = Some(("wss://hub.ts.net/v1".into(), "mac".into()));
            h.away_from_worker = away;
            h.agents = vec![agent];
            h.sandbox_pages.insert("plan".into(), b"the plan".to_vec());
            h.silent_pages = silent.then(Vec::new);
            let link = "[plan](file:///agent/pages/plan.html)";
            h.batches.insert(
                Some("baseline".into()),
                batch("next", &[("r1", link)], false),
            );
        }
        router.tick().unwrap();
        router.tick().unwrap();
        if silent {
            assert_eq!(replies(&harness), ["plan"]);
            continue;
        }
        let copy = pages.join("ana--groceries--plan.html");
        let shown = format!("[plan](file://{})", copy.display());
        assert_eq!(replies(&harness), [shown], "away: {away}");
        assert_eq!(fs::read(copy).unwrap(), b"the plan", "away: {away}");
        let home = harness.lock().page_homes.pop().unwrap();
        let shows = |name: &str| home.shows(name, Some(&Default::default()));
        assert_eq!(shows("ana--groceries--plan"), Some(true), "{home:?}");
        assert_eq!(home.shows("ana--groceries--plan", None), None, "{home:?}");
        for other in ["plan", "groceries--plan", "mac~plan"] {
            assert_eq!(shows(other), Some(false), "{other}: {home:?}");
        }
    }
}

/// Where pages do not attach, another machine's link stays the web's; and in the
/// app a worker's own page is its file, though its link names the coordinator's.
#[test]
fn page_links_stay_on_chat_services_and_name_this_workers_files_in_its_app() {
    let hub = "[a](https://hub.ts.net/?page=mac~plan)";
    for (place, shows, own) in [("worker", false, false), ("local", true, true)] {
        let (directory, harness, mut router) = claude_fixture(place);
        let pages = directory.path().join("pages");
        router.pages = pages.clone();
        fs::create_dir_all(&pages).unwrap();
        fs::write(pages.join("plan.html"), "mine").unwrap();
        {
            let mut h = harness.lock();
            h.shows_pages = shows;
            h.fleet_app = Some(("wss://hub.ts.net/v1".into(), "mac".into()));
            h.worker_pages.insert("plan".into(), b"the plan".to_vec());
            h.batches.insert(
                Some("baseline".into()),
                batch("next", &[("r1", hub)], false),
            );
        }
        router.tick().unwrap();
        let shown = if own {
            format!("[a](file://{})", pages.join("plan.html").display())
        } else {
            hub.to_owned()
        };
        assert_eq!(replies(&harness), [shown], "{place}");
        assert!(!pages.join("mac~plan.html").exists(), "{place}");
    }
}

/// A sandbox's agent links its own page by its file, and the page of an app its
/// chat uses, which is its worker's, by the web link the worker gave. It names
/// no other page of its worker's.
#[test]
fn a_sandboxes_pages_and_its_apps_show_on_every_machine() {
    let text = "[own](file:///agent/pages/plan.html) [app](APP) [not its](OTHER)";
    for (place, client) in [
        ("worker", "https://hub.ts.net/?page=mac~"),
        ("coordinator", "https://hub.ts.net/?page=mac~"),
        ("local", "https://hub.ts.net/?page=mac~"),
        ("local", "https://mac.ts.net:8743/?page="),
    ] {
        let (directory, harness, mut router) = claude_fixture(place);
        let pages = directory.path().join("pages");
        router.pages = pages.clone();
        fs::create_dir_all(&pages).unwrap();
        let gym = {
            let mut h = harness.lock();
            use sha2::Digest;
            let chat = h.agents[0]["conversation_key"].as_str().unwrap().to_owned();
            let hash = sha2::Sha256::digest(chat.as_bytes());
            let gym = format!("gym-{:02x}{:02x}{:02x}", hash[0], hash[1], hash[2]);
            h.shows_pages = true;
            h.app_url = Some("wss://mac.ts.net:8743/v1".into());
            let relay = if place == "worker" { "desk" } else { "mac" };
            h.fleet_app = Some(("wss://hub.ts.net/v1".into(), relay.into()));
            h.agents[0]["sandbox"] = json!({"name": "groceries", "state": "running", "pid": 5,
                "pane": "%3", "window": "@1", "session": "$0", "host_pane": null});
            for page in [gym.as_str(), "gym-c0ffee"] {
                h.worker_pages.insert(page.into(), b"the app".to_vec());
                if place == "local" {
                    fs::write(pages.join(format!("{page}.html")), "the app").unwrap();
                }
            }
            h.sandbox_pages.insert("plan".into(), b"the plan".to_vec());
            h.worker_pages
                .insert("groceries--plan".into(), b"the plan".to_vec());
            let text = text
                .replace("APP", &format!("{client}{gym}"))
                .replace("OTHER", &format!("{client}gym-c0ffee"));
            h.batches.insert(
                Some("baseline".into()),
                batch("next", &[("r1", &text)], false),
            );
            gym
        };
        router.tick().unwrap();
        let at = |page: &str| {
            let worker = if place == "local" { "" } else { "mac~" };
            pages.join(format!("{worker}{page}.html"))
        };
        let (plan, app) = (at("groceries--plan"), at(&gym));
        assert_eq!(
            replies(&harness),
            [format!(
                "[own](file://{}) [app](file://{}) not its",
                plan.display(),
                app.display()
            )],
            "{place} {client}"
        );
        assert_eq!(fs::read(&plan).unwrap(), b"the plan", "{place}");
        assert_eq!(fs::read(&app).unwrap(), b"the app", "{place}");
        let home = harness.lock().page_homes.pop().unwrap();
        let shows = |path: &Path| {
            let name = path.file_stem().unwrap().to_str().unwrap();
            home.shows(name, None) == Some(true)
        };
        assert!(shows(&plan) && shows(&app), "{place} {client}: {home:?}");
        for other in ["gym-c0ffee", "plan", "groceries"] {
            assert!(!shows(&at(other)), "{place} {client}: {home:?}");
        }
    }
}

/// Names that begin alike: the page is the longest's, and a page there may be
/// another's while the names are not known.
#[test]
fn a_page_that_two_names_begin_shows_in_one_of_their_chats() {
    use super::super::pages::Home;
    use vendetta_protocol::{PageNames, PageOwner};
    let owner = |person: Option<&str>, sandbox: &str| PageOwner {
        person: person.map(str::to_owned),
        sandbox: sandbox.to_owned(),
    };
    let every = [
        owner(None, "lab"),
        owner(None, "lab--x"),
        owner(None, "ana"),
        owner(Some("ana"), "s"),
    ];
    let mut names = PageNames::default();
    every.iter().cloned().for_each(|owner| names.add(owner));
    for (page, whose) in [
        ("lab--plan", 0),
        ("lab--plan--b", 0),
        ("lab--x--plan", 1),
        ("ana--plan", 2),
        ("ana--s--plan", 3),
        ("ana--s--plan--b", 3),
    ] {
        for (at, owner) in every.iter().enumerate() {
            for away in [false, true] {
                let home = Home {
                    away,
                    worker: Some("mac".into()),
                    sandbox: Some(owner.sandbox.clone()),
                    person: owner.person.clone(),
                    ..Home::default()
                };
                let page = match away && owner.person.is_none() {
                    true => format!("mac~{page}"),
                    false => page.to_owned(),
                };
                let shown = home.shows(&page, Some(&names));
                assert_eq!(shown, Some(at == whose), "{page} {home:?}");
                let unknown = home.shows(&page, None);
                assert!(unknown.is_none() || unknown == shown, "{page} {home:?}");
            }
        }
    }
}

/// The worker says whose the page it sends is: another sandbox's is not kept.
#[test]
fn a_page_its_worker_says_is_anothers_is_not_copied() {
    for (whose, kept) in [
        (json!({"sandbox": "groceries"}), true),
        (json!({"sandbox": "groceries--x"}), false),
        (json!({"person": "groceries", "sandbox": "x"}), false),
        // Its sandbox is gone: a copy stays reachable.
        (json!({}), true),
    ] {
        let (directory, harness, mut router) = claude_fixture("coordinator");
        let pages = directory.path().join("pages");
        router.pages = pages.clone();
        {
            let mut h = harness.lock();
            h.shows_pages = true;
            h.fleet_app = Some(("wss://hub.ts.net/v1".into(), "mac".into()));
            h.agents[0]["sandbox"] = json!({"name": "groceries", "state": "running", "pid": 5,
                "pane": "%3", "window": "@1", "session": "$0", "host_pane": null});
            h.worker_pages
                .insert("groceries--x--plan".into(), b"the plan".to_vec());
            h.page_owner = whose.clone();
            let link = "[plan](file:///agent/pages/x--plan.html)";
            h.batches.insert(
                Some("baseline".into()),
                batch("next", &[("r1", link)], false),
            );
        }
        router.tick().unwrap();
        let copy = pages.join("mac~groceries--x--plan.html");
        assert_eq!(copy.exists(), kept, "{whose}");
        assert_eq!(replies(&harness)[0] == "plan", !kept, "{whose}");
    }
}
