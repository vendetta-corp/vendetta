//! Scope privacy, project categories, conversation channels, and renames against a loopback Discord.

use super::*;
use crate::discord::channels::channel_name;

#[test]
fn metadata_revalidation_prevents_moved_channel_and_wrong_receipt_mutations() {
    let server = Server::new(|request| {
        if request.path == "/channels/300" {
            let mut metadata = conversation_metadata();
            metadata["guild_id"] = json!("101");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let rendered = client.render("private", Format::Plain).unwrap().remove(0);
    assert!(client.send(&destination(), &rendered).is_err());
    assert!(client.delete_topic(&destination()).is_err());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );

    let server = Server::new(|request| {
        if request.path == "/channels/300/messages/400" {
            Reply::json(message("400", "300", "42", "not bot-owned"))
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(client.edit(&destination(), "400", &rendered).is_err());
    assert!(client.clear_keyboard(&destination(), "400").is_err());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn bad_parent_identity_and_noncanonical_destinations_never_mutate() {
    let server = Server::new(|request| {
        if request.path == "/channels/200" {
            let mut wrong = parent();
            wrong["type"] = json!(15);
            Reply::json(wrong)
        } else {
            ordinary_reply(request)
        }
    });
    assert!(
        Discord::connect_for_test(
            &settings(),
            Arc::new(AtomicBool::new(false)),
            &server.endpoint,
            "synthetic.bot.token"
        )
        .is_err()
    );
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let rendered = client.render("private", Format::Plain).unwrap().remove(0);
    for target in [
        Destination {
            channel: "201".into(),
            thread: None,
            group: None,
        },
        Destination {
            channel: "200".into(),
            thread: Some("0300".into()),
            group: Some("250".into()),
        },
        Destination {
            channel: "200".into(),
            thread: Some("200".into()),
            group: Some("250".into()),
        },
        Destination {
            channel: "200".into(),
            thread: Some("150".into()),
            group: Some("250".into()),
        },
        Destination {
            group: Some("250".into()),
            ..root()
        },
        Destination {
            group: None,
            ..destination()
        },
        Destination {
            group: Some("150".into()),
            ..destination()
        },
        Destination {
            group: Some("200".into()),
            ..destination()
        },
        Destination {
            group: Some("0250".into()),
            ..destination()
        },
        Destination {
            thread: Some("250".into()),
            ..destination()
        },
    ] {
        assert!(client.send(&target, &rendered).is_err());
    }
    assert!(client.delete_topic(&root()).is_err());
    assert!(client.rename(&root(), "must remain control").is_err());
    for group in [None, Some("150"), Some("200"), Some("0250")] {
        assert!(client.create("topic", group).is_err());
    }
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn project_creation_preserves_display_name_and_private_setup_permissions() {
    let mut private = overwrites();
    private
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "800", "type": 0, "allow": "0", "deny": "3072"}));
    let expected = private.clone();
    let server = Server::new(move |request| {
        if request.path == "/channels/150" {
            let mut metadata = category();
            metadata["permission_overwrites"] = private.clone();
            Reply::json(metadata)
        } else if request.method == "POST" && request.path == "/guilds/100/channels" {
            let mut metadata = project_category();
            metadata["name"] = request.json()["name"].clone();
            metadata["permission_overwrites"] = private.clone();
            metadata["permission_overwrites"]
                .as_array_mut()
                .unwrap()
                .reverse();
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(client.capabilities().groups_projects);
    assert_eq!(
        client
            .create_group("Project / 日本語", "Project / 日本語")
            .unwrap(),
        "250"
    );
    let mutations = server
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET")
        .collect::<Vec<_>>();
    assert_eq!(mutations.len(), 1);
    assert_eq!(mutations[0].path, "/guilds/100/channels");
    assert_eq!(
        mutations[0].json(),
        json!({
            "name": "Project / 日本語", "type": 4, "permission_overwrites": expected
        })
    );
    for invalid in ["", " \t ", "project\nname", "nul\0name"] {
        assert!(client.create_group(invalid, invalid).is_err());
    }
    assert!(server.requests().is_empty());
}

#[test]
fn colliding_project_display_names_never_adopt_an_existing_category() {
    let mut next = 250;
    let server = Server::new(move |request| {
        if request.method == "POST" && request.path == "/guilds/100/channels" {
            let mut metadata = project_category();
            metadata["id"] = json!(next.to_string());
            metadata["name"] = request.json()["name"].clone();
            next += 1;
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let prefix = "日".repeat(100);
    let first = client.create_group("ka", &format!("{prefix}a")).unwrap();
    let second = client.create_group("kb", &format!("{prefix}b")).unwrap();
    assert_eq!((first.as_str(), second.as_str()), ("250", "251"));
    let requests = server.requests();
    let creations = requests
        .iter()
        .filter(|request| request.method == "POST")
        .collect::<Vec<_>>();
    assert_eq!(creations.len(), 2);
    assert_eq!(creations[0].json()["name"], prefix);
    assert_eq!(creations[1].json()["name"], prefix);
    assert!(
        !requests
            .iter()
            .any(|request| request.method == "GET" && request.path == "/guilds/100/channels")
    );
}

#[test]
fn project_creation_rejects_unconfirmed_identity_privacy_and_name_without_replay() {
    let mut cases = vec![
        ("id", json!("0250")),
        ("id", json!("150")),
        ("id", json!("200")),
        ("id", Value::Null),
        ("guild_id", json!("101")),
        ("type", json!(0)),
        ("name", json!("different project")),
    ];
    cases.extend(
        unsafe_overwrites()
            .into_iter()
            .map(|value| ("permission_overwrites", value)),
    );
    let mut changed = overwrites();
    changed[0]["deny"] = json!("3072");
    cases.push(("permission_overwrites", changed));
    for (key, value) in cases {
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/guilds/100/channels" {
                let mut metadata = project_category();
                metadata[key] = value.clone();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(
            client
                .create_group("Project / 日本語", "Project / 日本語")
                .is_err(),
            "{key}"
        );
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1, "{key}");
        assert_eq!(mutations[0].method, "POST");
        assert_eq!(mutations[0].path, "/guilds/100/channels");
    }
}

#[test]
fn uncertain_project_creation_is_not_replayed_or_deleted() {
    for failure in ["disconnect", "invalid", "server-error"] {
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/guilds/100/channels" {
                match failure {
                    "disconnect" => Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    },
                    "invalid" => Reply::bytes(b"private response".to_vec(), "application/json"),
                    _ => Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    },
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let error = client
            .create_group("Project / 日本語", "Project / 日本語")
            .unwrap_err()
            .to_string();
        assert!(!error.contains("private response"));
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].method, "POST");
    }
}

#[test]
fn project_category_identity_is_pinned_without_name_adoption() {
    for (key, value) in [
        ("id", json!("251")),
        ("guild_id", json!("101")),
        ("type", json!(0)),
    ] {
        let server = Server::new(move |request| {
            if request.path == "/channels/250" {
                let mut metadata = project_category();
                metadata[key] = value.clone();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(client.create("topic", Some("250")).is_err());
        let rendered = client.render("private", Format::Plain).unwrap().remove(0);
        assert!(client.send(&destination(), &rendered).is_err());
        client.push_event_for_test(interaction());
        client.mark_dirty("300");
        assert!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .is_empty()
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }
}

#[test]
fn creation_copies_verified_category_overwrites_without_widening_access() {
    let mut restrictive = overwrites();
    restrictive
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "800", "type": 0, "allow": "0", "deny": "3072"}));
    let expected = restrictive.clone();
    let server = Server::new(move |request| {
        if request.path == "/channels/250" {
            let mut metadata = project_category();
            metadata["permission_overwrites"] = restrictive.clone();
            Reply::json(metadata)
        } else if request.method == "POST" && request.path == "/guilds/100/channels" {
            let mut metadata = conversation_metadata();
            let payload = request.json();
            metadata["name"] = payload["name"].clone();
            metadata["permission_overwrites"] = payload["permission_overwrites"].clone();
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert_eq!(
        client.create("✓ Проект / 日本語", Some("250")).unwrap(),
        destination()
    );
    let requests = server.requests();
    let payload = requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap()
        .json();
    assert_eq!(payload["permission_overwrites"], expected);
    assert_eq!(payload["name"], "✓-проект-日本語");
    assert_eq!(payload["parent_id"], "250");
    assert_eq!(payload["type"], 0);
}

#[test]
fn normalized_unicode_and_status_names_confirm_without_repeated_renames() {
    let current = Arc::new(Mutex::new("initial".to_owned()));
    let stored = current.clone();
    let server = Server::new(move |request| {
        if request.path == "/channels/300" {
            if request.method == "PATCH" {
                let requested = request.json()["name"].as_str().unwrap().to_owned();
                // Exercise equivalent API casing/spacing on receipt and next GET.
                *stored.lock() = requested.to_uppercase().replace('-', " ");
            }
            let mut metadata = conversation_metadata();
            metadata["name"] = json!(stored.lock().clone());
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(matches!(
        client.rename(&destination(), "▶ Проект / 日本語").unwrap(),
        RenameOutcome::Applied
    ));
    assert!(matches!(
        client.rename(&destination(), "▶ проект-日本語").unwrap(),
        RenameOutcome::Applied
    ));
    assert_eq!(*current.lock(), "▶ ПРОЕКТ 日本語");
    assert!(matches!(
        client.rename(&destination(), "? Проект / 日本語").unwrap(),
        RenameOutcome::Applied
    ));
    assert!(matches!(
        client.rename(&destination(), "? проект-日本語").unwrap(),
        RenameOutcome::Applied
    ));
    assert_eq!(*current.lock(), "❓ ПРОЕКТ 日本語");
    let mutations = server
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET")
        .collect::<Vec<_>>();
    assert_eq!(mutations.len(), 2);
    assert_eq!(mutations[0].json()["name"], "▶-проект-日本語");
    assert_eq!(mutations[1].json()["name"], "❓-проект-日本語");
    for glyph in ["✓", "⚠", "○", "■"] {
        assert_eq!(
            channel_name(&format!("{glyph} Project / Title")).unwrap(),
            format!("{glyph}-project-title")
        );
    }
    assert_eq!(channel_name(&"日".repeat(128)).unwrap(), "日".repeat(100));
    for invalid in ["", " \t ", "private\nname", "nul\0name"] {
        assert!(client.create(invalid, Some("250")).is_err());
    }
    assert!(server.requests().is_empty());
}

#[test]
fn nonprivate_or_malformed_permissions_fail_closed_on_every_channel_boundary() {
    for path in [
        "/channels/150",
        "/channels/200",
        "/channels/250",
        "/channels/300",
    ] {
        for permissions in unsafe_overwrites() {
            let changed = Arc::new(AtomicBool::new(false));
            let active = changed.clone();
            let server = Server::new(move |request| {
                if request.path == path && active.load(Ordering::Relaxed) {
                    let mut metadata = match path {
                        "/channels/150" => category(),
                        "/channels/200" => parent(),
                        "/channels/250" => project_category(),
                        _ => conversation_metadata(),
                    };
                    metadata["permission_overwrites"] = permissions.clone();
                    Reply::json(metadata)
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            changed.store(true, Ordering::Relaxed);
            let rendered = client.render("private", Format::Plain).unwrap().remove(0);
            assert!(client.send(&destination(), &rendered).is_err(), "{path}");
            assert!(client.rename(&destination(), "new name").is_err(), "{path}");
            assert!(client.delete_topic(&destination()).is_err(), "{path}");
            if path != "/channels/300" {
                assert!(client.create("private", Some("250")).is_err(), "{path}");
            }
            if matches!(path, "/channels/150" | "/channels/200") {
                assert!(client.create_group("Project", "Project").is_err(), "{path}");
                assert!(client.send(&root(), &rendered).is_err(), "{path}");
                assert!(
                    Discord::connect_for_test(
                        &settings(),
                        Arc::new(AtomicBool::new(false)),
                        &server.endpoint,
                        "synthetic.bot.token"
                    )
                    .is_err(),
                    "{path}"
                );
            }
            client.push_event_for_test(interaction());
            client.push_event_for_test(dispatch(message("401", "300", "42", "private input")));
            assert!(
                client
                    .poll(None, &[destination()], &history())
                    .unwrap()
                    .is_empty()
            );
            assert!(
                server
                    .requests()
                    .iter()
                    .all(|request| request.method == "GET"),
                "{path}"
            );
        }
    }
}

#[test]
fn category_and_control_identity_are_rechecked_before_mutation() {
    for (path, key, value) in [
        ("/channels/150", "id", json!("151")),
        ("/channels/150", "guild_id", json!("101")),
        ("/channels/150", "type", json!(0)),
        ("/channels/200", "id", json!("201")),
        ("/channels/200", "guild_id", json!("101")),
        ("/channels/200", "type", json!(11)),
        ("/channels/200", "parent_id", json!("151")),
        ("/channels/200", "parent_id", Value::Null),
    ] {
        let changed = Arc::new(AtomicBool::new(false));
        let active = changed.clone();
        let server = Server::new(move |request| {
            if request.path == path && active.load(Ordering::Relaxed) {
                let mut metadata = if path == "/channels/150" {
                    category()
                } else {
                    parent()
                };
                metadata[key] = value.clone();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        changed.store(true, Ordering::Relaxed);
        assert!(
            client.create("private", Some("250")).is_err(),
            "{path} {key}"
        );
        assert!(client.delete_topic(&destination()).is_err(), "{path} {key}");
        assert!(
            client
                .send(
                    &root(),
                    &client.render("private", Format::Plain).unwrap()[0]
                )
                .is_err()
        );
        assert!(
            Discord::connect_for_test(
                &settings(),
                Arc::new(AtomicBool::new(false)),
                &server.endpoint,
                "synthetic.bot.token"
            )
            .is_err()
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }
}

#[test]
fn moved_unmarked_spoofed_and_old_thread_channels_are_never_managed() {
    for (key, value) in [
        ("id", json!("301")),
        ("guild_id", json!("101")),
        ("parent_id", json!("200")),
        ("parent_id", json!("150")),
        ("parent_id", json!("251")),
        ("type", json!(11)),
        ("type", json!(4)),
        ("topic", Value::Null),
        ("topic", json!("not managed")),
        ("topic", json!("vendetta:channels:999:42:100:150:200")),
        ("topic", json!("vendetta:channels:123:43:100:150:200")),
        ("topic", json!("vendetta:channels:123:42:101:150:200")),
        ("topic", json!("vendetta:channels:123:42:100:151:200")),
        ("topic", json!("vendetta:channels:123:42:100:150:201")),
        ("topic", json!("vendetta:channels:123:42:100:150:200 extra")),
    ] {
        let server = Server::new(move |request| {
            if request.path == "/channels/300" {
                let mut metadata = conversation_metadata();
                metadata[key] = value.clone();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let rendered = client.render("private", Format::Plain).unwrap().remove(0);
        assert!(client.send(&destination(), &rendered).is_err(), "{key}");
        assert!(client.rename(&destination(), "new name").is_err(), "{key}");
        assert!(client.delete_topic(&destination()).is_err(), "{key}");
        assert!(
            client.edit(&destination(), "400", &rendered).is_err(),
            "{key}"
        );
        assert!(
            client.clear_keyboard(&destination(), "400").is_err(),
            "{key}"
        );
        assert!(
            client
                .send_image(&destination(), &Image::from_bytes(png()).unwrap(), None)
                .is_err()
        );
        client.push_event_for_test(interaction());
        client.push_event_for_test(dispatch(message("401", "300", "42", "private input")));
        assert!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .is_empty()
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }
}

#[test]
fn exact_ownership_marker_cannot_adopt_an_unbound_channel() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    server.push(
        &mut client,
        dispatch(message("401", "300", "42", "/delete")),
    );
    client.push_event_for_test(interaction());
    // Even a stored history cursor is not binding authority.
    assert!(client.poll(None, &[], &history()).unwrap().is_empty());
    assert!(
        server.requests().iter().all(|request| {
            request.method == "GET" && !request.path.starts_with("/channels/300")
        })
    );
}

#[test]
fn channel_creation_receipt_must_confirm_privacy_scope_and_name() {
    for (key, value) in [
        ("id", json!("200")),
        ("id", json!("150")),
        ("type", json!(11)),
        ("parent_id", json!("200")),
        ("parent_id", json!("150")),
        ("parent_id", json!("251")),
        ("guild_id", json!("101")),
        ("topic", json!("unrelated")),
        ("permission_overwrites", json!([])),
        ("name", json!("unrelated")),
    ] {
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/guilds/100/channels" {
                let mut created = conversation_metadata();
                created[key] = value.clone();
                Reply::json(created)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(client.create("topic", Some("250")).is_err(), "{key}");
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1, "{key}");
        assert_eq!(mutations[0].path, "/guilds/100/channels");
        assert_eq!(mutations[0].method, "POST");
    }
}

#[test]
fn uncertain_channel_create_and_delete_are_not_replayed_or_cleaned_up() {
    for failure in ["disconnect", "invalid", "server-error", "wrong-receipt"] {
        let server = Server::new(move |request| {
            if (request.method == "POST" && request.path == "/guilds/100/channels")
                || request.method == "DELETE"
            {
                match failure {
                    "disconnect" => Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    },
                    "invalid" => {
                        Reply::bytes(b"private invalid response".to_vec(), "application/json")
                    }
                    "server-error" => Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    },
                    _ => {
                        let mut metadata = conversation_metadata();
                        metadata["topic"] = json!("unrelated");
                        Reply::json(metadata)
                    }
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let error = client.create("topic", Some("250")).unwrap_err().to_string();
        assert!(!error.contains("private invalid response"));
        assert!(client.delete_topic(&destination()).is_err());
        // An absent Gateway channel event never deletes or recreates anything.
        assert!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .is_empty()
        );
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 2, "{failure}");
        assert_eq!(mutations[0].method, "POST");
        assert_eq!(mutations[0].path, "/guilds/100/channels");
        assert_eq!(mutations[1].method, "DELETE");
        assert_eq!(mutations[1].path, "/channels/300");
    }
}

#[test]
fn renamed_channel_receipt_cannot_change_ownership_or_privacy() {
    for key in [
        "id",
        "guild_id",
        "parent_id",
        "type",
        "name",
        "topic",
        "permission_overwrites",
    ] {
        let server = Server::new(move |request| {
            if request.method == "PATCH" && request.path == "/channels/300" {
                let mut metadata = conversation_metadata();
                metadata["name"] = request.json()["name"].clone();
                metadata[key] = Value::Null;
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(matches!(
            client.rename(&destination(), "new title").unwrap(),
            RenameOutcome::Uncertain
        ));
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].method, "PATCH");
    }
}

#[test]
fn rejected_renames_defer_without_blocking_messages_or_fresh_renames() {
    for (failure, expected_delay, rejected_patches) in [
        ("long", Duration::from_secs(600), 1),
        ("repeated", Duration::ZERO, 2),
        ("malformed", UNKNOWN_RATE_LIMIT_DELAY, 1),
        ("invalid-delay", UNKNOWN_RATE_LIMIT_DELAY, 1),
        ("oversized-delay", Duration::MAX, 1),
    ] {
        let mut patches = 0;
        let server = Server::new(move |request| {
            if request.method == "PATCH" && request.path == "/channels/300" {
                patches += 1;
                if patches <= rejected_patches {
                    return match failure {
                        "malformed" => Reply {
                            status: 429,
                            ..Reply::bytes(
                                b"private malformed receipt".to_vec(),
                                "application/json",
                            )
                        },
                        _ => Reply {
                            status: 429,
                            ..Reply::json(json!({
                                "retry_after": match failure {
                                    "long" => 600.0,
                                    "repeated" => 0.0,
                                    "oversized-delay" => 1e30,
                                    _ => -1.0,
                                },
                                "global": false,
                            }))
                        },
                    };
                }
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let outcome = client.rename(&destination(), "new title").unwrap();
        assert!(
            matches!(outcome, RenameOutcome::Deferred(delay) if delay == expected_delay),
            "{failure}"
        );
        let requests = server.requests();
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.method == "PATCH")
                .count(),
            rejected_patches,
            "{failure}"
        );
        let message = client
            .render("still live", Format::Plain)
            .unwrap()
            .remove(0);
        client.send(&destination(), &message).unwrap();
        assert!(matches!(
            client.rename(&destination(), "latest title").unwrap(),
            RenameOutcome::Applied
        ));
        let requests = server.requests();
        let patch = requests
            .iter()
            .find(|request| request.method == "PATCH")
            .unwrap();
        assert_eq!(patch.json()["name"], "latest-title");
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.method == "PATCH")
                .count(),
            1
        );
    }
}

#[test]
fn rename_preflight_failure_does_not_send_or_poison_a_fresh_attempt() {
    let mut failed = false;
    let server = Server::new(move |request| {
        if request.method == "GET" && request.path == "/channels/300" && !failed {
            failed = true;
            return Reply {
                status: 503,
                ..Reply::json(json!({"message": "private upstream failure"}))
            };
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let error = client
        .rename(&destination(), "new title")
        .unwrap_err()
        .to_string();
    assert!(!error.contains("private upstream failure"));
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
    assert!(matches!(
        client.rename(&destination(), "new title").unwrap(),
        RenameOutcome::Applied
    ));
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "PATCH")
            .count(),
        1
    );
}

#[test]
fn dropped_rename_receipt_is_uncertain_and_confirmed_only_by_reading() {
    let mut current = conversation_metadata();
    let server = Server::new(move |request| {
        if request.path == "/channels/300" {
            if request.method == "PATCH" {
                current["name"] = request.json()["name"].clone();
                return Reply {
                    disconnect: true,
                    ..Reply::json(Value::Null)
                };
            }
            if request.method == "GET" {
                return Reply::json(current.clone());
            }
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    assert!(matches!(
        client.rename(&destination(), "▶ Проект / 日本語").unwrap(),
        RenameOutcome::Uncertain
    ));
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "PATCH")
            .count(),
        1
    );
    assert!(
        client
            .confirm_rename(&destination(), "▶ ПРОЕКТ 日本語")
            .unwrap()
    );
    assert!(
        !client
            .confirm_rename(&destination(), "different title")
            .unwrap()
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn rename_confirmation_requires_exact_current_private_group_and_channel() {
    for (path, key) in [
        ("/channels/250", "id"),
        ("/channels/250", "permission_overwrites"),
        ("/channels/300", "id"),
        ("/channels/300", "guild_id"),
        ("/channels/300", "parent_id"),
        ("/channels/300", "topic"),
        ("/channels/300", "permission_overwrites"),
    ] {
        let server = Server::new(move |request| {
            if request.method == "GET" && request.path == path {
                let mut metadata = if path == "/channels/250" {
                    project_category()
                } else {
                    conversation_metadata()
                };
                metadata[key] = Value::Null;
                return Reply::json(metadata);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(
            client.confirm_rename(&destination(), "topic").is_err(),
            "{path} {key}"
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }
}

#[test]
fn unconfirmed_rename_response_never_replays_the_patch() {
    for failure in ["invalid", "server-error"] {
        let server = Server::new(move |request| {
            if request.method == "PATCH" && request.path == "/channels/300" {
                return if failure == "invalid" {
                    Reply::bytes(b"private invalid receipt".to_vec(), "application/json")
                } else {
                    Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    }
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(matches!(
            client.rename(&destination(), "new title").unwrap(),
            RenameOutcome::Uncertain
        ));
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.method == "PATCH")
                .count(),
            1
        );
    }
}

fn unsafe_overwrites() -> Vec<Value> {
    let mut cases = vec![Value::Null, json!({}), json!([])];
    for index in 0..3 {
        let mut missing = overwrites();
        missing.as_array_mut().unwrap().remove(index);
        cases.push(missing);
    }
    for (index, key, value) in [
        (0, "allow", json!("1024")),
        (0, "deny", json!("0")),
        (1, "type", json!(0)),
        (2, "allow", json!("0")),
        (2, "deny", json!("1024")),
        (0, "id", json!("0100")),
        (0, "type", json!("0")),
        (0, "type", json!(2)),
        (0, "allow", json!(0)),
        (0, "allow", json!(null)),
        (0, "allow", json!("")),
        (0, "allow", json!("-1")),
        (0, "allow", json!("18446744073709551616")),
        (0, "deny", json!("view_channel")),
    ] {
        let mut malformed = overwrites();
        malformed[index][key] = value;
        cases.push(malformed);
    }
    for kind in [0, 1] {
        let mut public = overwrites();
        public
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "800", "type": kind, "allow": "1024", "deny": "0"}));
        cases.push(public);
    }
    let mut duplicate = overwrites();
    let owner = duplicate[1].clone();
    duplicate.as_array_mut().unwrap().push(owner);
    cases.push(duplicate);
    let mut missing_bits = overwrites();
    missing_bits[1].as_object_mut().unwrap().remove("deny");
    cases.push(missing_bits);
    cases
}

#[test]
fn chats_category_moves_to_the_top_and_a_renamed_project_category_takes_its_name_once() {
    for (name, position, rename, first, expected) in [
        ("Project / 日本語", 0, false, false, None),
        ("Project / 日本語", 3, false, false, None),
        (
            "Project / 日本語",
            3,
            false,
            true,
            Some(json!({"position": 0})),
        ),
        ("Chats", 0, true, true, None),
        (
            "vendetta-master",
            2,
            true,
            true,
            Some(json!({"name": "Chats", "position": 0})),
        ),
        (
            "vendetta-master",
            0,
            true,
            false,
            Some(json!({"name": "Chats"})),
        ),
    ] {
        let server = Server::new(move |request| {
            let mut metadata = project_category();
            metadata["name"] = json!(name);
            metadata["position"] = json!(position);
            if request.path == "/channels/250" && request.method == "GET" {
                Reply::json(metadata)
            } else if request.path == "/channels/250" && request.method == "PATCH" {
                for (key, value) in request.json().as_object().unwrap() {
                    metadata[key] = value.clone();
                }
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let project = if rename {
            "Chats"
        } else {
            "Project / 日本語"
        };
        client.arrange_group("250", project, rename, first).unwrap();
        let mutations: Vec<_> = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect();
        match &expected {
            None => assert!(mutations.is_empty(), "{name} {position}"),
            Some(body) => {
                assert_eq!(mutations.len(), 1);
                assert_eq!(mutations[0].path, "/channels/250");
                assert_eq!(&mutations[0].json(), body);
            }
        }
    }
}

#[test]
fn a_category_rename_whose_receipt_leaves_its_scope_is_refused_without_replay() {
    let server = Server::new(|request| {
        let mut metadata = project_category();
        metadata["name"] = json!("vendetta-master");
        if request.method == "PATCH" {
            metadata["guild_id"] = json!("101");
        }
        if request.path == "/channels/250" {
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(client.arrange_group("250", "Chats", true, true).is_err());
    let mutations = server
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET")
        .count();
    assert_eq!(mutations, 1);
}

#[test]
fn the_masters_channel_moves_first_in_its_category_only_when_elsewhere() {
    for (position, moved) in [(0, false), (4, true)] {
        let server = Server::new(move |request| {
            if request.path == "/channels/300" {
                let mut metadata = conversation_metadata();
                metadata["position"] = json!(if request.method == "PATCH" {
                    0
                } else {
                    position
                });
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        client.place_first(&destination()).unwrap();
        let mutations: Vec<_> = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect();
        assert_eq!(mutations.len(), usize::from(moved));
        if moved {
            assert_eq!(mutations[0].path, "/channels/300");
            assert_eq!(mutations[0].json(), json!({"position": 0}));
        }
    }
}
