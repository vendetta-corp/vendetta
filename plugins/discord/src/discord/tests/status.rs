//! Status cards, the control dashboard, and private views against a loopback Discord.

use super::*;
use crate::discord::payload::{has_any_controls, has_control, prepare_edit};
use crate::discord::status::{canonical_status, status_matches};

#[test]
fn status_creation_distinguishes_preflight_deferral_and_uncertain_dispatch() {
    for case in ["rate", "disconnect", "server-error"] {
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/channels/300/messages" {
                return match case {
                    "rate" => Reply {
                        status: 429,
                        extra_headers: "Retry-After: 7200\r\n".into(),
                        ..Reply::json(json!({"retry_after": 3600, "global": false}))
                    },
                    "disconnect" => Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    },
                    _ => Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    },
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        match client
            .create_status(&destination(), &status_rendered())
            .unwrap()
        {
            StatusCreateOutcome::Deferred(delay) => {
                assert_eq!(case, "rate");
                assert!(delay >= Duration::from_secs(7200));
            }
            StatusCreateOutcome::Uncertain => assert_ne!(case, "rate"),
            StatusCreateOutcome::Created(_) => panic!("Rejected creation claimed a receipt"),
        }
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|r| r.method == "POST")
                .count(),
            1
        );
        // A second invocation while cooling down fails before dispatch.
        assert!(
            client
                .create_status(&destination(), &status_rendered())
                .is_err()
        );
        assert!(server.requests().is_empty());
    }
}

#[test]
fn status_create_whitelists_native_panels_and_never_pins() {
    let server = Server::new(|request| {
        if request.method == "POST" && request.path == "/channels/300/messages" {
            return Reply::json(status_receipt(&request.json()));
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let mut rendered = status_rendered();
    rendered.payload["attachments"] = json!([{"id": "foreign"}]);
    rendered.payload["message_reference"] = json!({"message_id": "900"});
    rendered.payload["embeds"] = json!([{"url": "https://evil.example"}]);
    assert!(
        matches!(client.create_status(&destination(), &rendered).unwrap(),
            StatusCreateOutcome::Created(id) if id == "400")
    );
    let requests = server.requests();
    let writes: Vec<_> = requests.iter().filter(|r| r.method != "GET").collect();
    assert_eq!(writes.len(), 1);
    let sent = writes[0].json();
    assert_eq!(sent["flags"], components::FLAG | 4 | 4096);
    assert_eq!(sent["allowed_mentions"], json!({"parse": []}));
    assert!(sent.get("attachments").is_none());
    assert!(sent.get("message_reference").is_none());
    assert!(sent.get("embeds").is_none());
    for (pointer, value) in [
        (
            "/components/0/components/0/content",
            json!("x".repeat(4001)),
        ),
        (
            "/components/0/components/1/components/0/label",
            json!("x".repeat(81)),
        ),
        (
            "/components/0/components/1/components/0/url",
            json!("https://discord.com/channels/999/300"),
        ),
        (
            "/components/0/components/1/components/1/custom_id",
            json!("s:bad:stop"),
        ),
    ] {
        let mut bad = status_rendered();
        *bad.payload.pointer_mut(pointer).unwrap() = value;
        assert!(client.create_status(&destination(), &bad).is_err());
    }
    assert!(server.requests().is_empty());
}

#[test]
fn dashboard_receipt_trimming_does_not_lose_creation_or_repeat_edits() {
    use crate::{StatusEntry, StatusKind, presentation};
    let stored = Arc::new(Mutex::new(None::<Value>));
    let received = stored.clone();
    let server = Server::new(move |request| {
        if request.method == "POST" && request.path == "/channels/200/messages" {
            let payload = request.json();
            let mut receipt = message("400", "200", "123", "");
            receipt["components"] = payload["components"].clone();
            receipt["flags"] = payload["flags"].clone();
            receipt["components"][0]["id"] = json!(42);
            let text = receipt["components"][0]["components"][0]["content"]
                .as_str()
                .unwrap()
                .trim()
                .to_owned();
            receipt["components"][0]["components"][0]["content"] = json!(text);
            receipt["pinned"] = json!(true);
            *received.lock() = Some(receipt.clone());
            return Reply::json(receipt);
        }
        if request.method == "GET" && request.path == "/channels/200/messages/400" {
            return Reply::json(received.lock().clone().unwrap());
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let rendered = presentation::dashboard(
        &[StatusEntry {
            project: "project".into(),
            project_id: None,
            detail: None,
            title: "Conversation".into(),
            provider: "omp".into(),
            kind: StatusKind::Ready,
            updated_ms: 0,
            channel_url: "https://discord.com/channels/100/300".into(),
            latest_url: None,
            control_token: None,
            can_stop: false,
            managed_by: None,
        }],
        &crate::DashboardHealth {
            observed_ms: 0,
            available: true,
        },
    )
    .remove(0);
    assert_eq!(
        client.create_status(&root(), &rendered).unwrap(),
        StatusCreateOutcome::Created("400".into())
    );
    assert!(client.reconcile_status(&root(), "400", &rendered).unwrap());
    let writes: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET")
        .collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].method, "POST");
}

#[test]
fn status_reconcile_updates_once_and_canonical_defaults_do_not_reedit() {
    let mut stored = status_receipt(&status_rendered().payload);
    stored["components"][0]["components"][0]["content"] = json!("Old status");
    stored["pinned"] = json!(false);
    let server =
        Server::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/channels/300/messages/400") => Reply::json(stored.clone()),
                ("PATCH", "/channels/300/messages/400") => {
                    stored = status_receipt(&request.json());
                    stored["pinned"] = json!(false);
                    Reply::json(stored.clone())
                }
                ("PUT", "/channels/300/messages/pins/400") => {
                    stored["pinned"] = json!(true);
                    Reply {
                        status: 204,
                        ..Reply::json(Value::Null)
                    }
                }
                _ => ordinary_reply(request),
            },
        );
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
    assert_eq!(requests.iter().filter(|r| r.method == "PUT").count(), 1);
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    assert!(server.requests().iter().all(|r| r.method == "GET"));
}

#[test]
fn status_uncertain_edit_recovers_by_read_without_replaying_patch() {
    let mut stored = status_receipt(&status_rendered().payload);
    stored["components"][0]["components"][0]["content"] = json!("Old");
    let server =
        Server::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/channels/300/messages/400") => Reply::json(stored.clone()),
                ("PATCH", "/channels/300/messages/400") => {
                    stored = status_receipt(&request.json());
                    Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    }
                }
                _ => ordinary_reply(request),
            },
        );
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .is_err()
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|r| r.method == "PATCH")
            .count(),
        1
    );
    client.status_after.set(None);
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    assert!(server.requests().iter().all(|r| r.method == "GET"));
}

#[test]
fn status_creation_rejects_forged_or_divergent_receipts_without_pinning() {
    for case in ["author", "channel", "guild", "content", "hidden", "webhook"] {
        // A checked but divergent receipt is still an uncertain creation.
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/channels/300/messages" {
                let mut receipt = status_receipt(&request.json());
                match case {
                    "author" => receipt["author"]["id"] = json!("42"),
                    "channel" => receipt["channel_id"] = json!("301"),
                    "guild" => receipt["guild_id"] = json!("999"),
                    "content" => {
                        receipt["components"][0]["components"][0]["content"] =
                            json!("Other message")
                    }
                    "hidden" => receipt["flags"] = json!(4),
                    "webhook" => receipt["webhook_id"] = json!("123"),
                    _ => unreachable!(),
                }
                return Reply::json(receipt);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(matches!(
            client
                .create_status(&destination(), &status_rendered())
                .unwrap(),
            StatusCreateOutcome::Uncertain
        ));
        let requests = server.requests();
        assert_eq!(requests.iter().filter(|r| r.method == "POST").count(), 1);
        assert!(!requests.iter().any(|r| r.method == "PUT"));
    }
}

#[test]
fn status_aggregate_limits_and_dashboard_action_policy_are_enforced() {
    let mut rendered = status_rendered();
    rendered.payload["components"][0]["components"][0]["content"] = json!("x".repeat(3999));
    assert!(canonical_status(&rendered.payload, "100").is_err());
    let mut rendered = status_rendered();
    rendered.payload["components"][0]["components"][2]["content"] =
        json!(components::DASHBOARD_MARKER);
    assert!(canonical_status(&rendered.payload, "100").is_err());
    rendered.payload["components"][0]["components"][1]["components"][1]["custom_id"] =
        json!("d:refresh");
    assert!(canonical_status(&rendered.payload, "100").is_ok());
    rendered.payload["components"][0]["components"][0]["content"] =
        json!("[Session](https://evil.example/)");
    assert!(canonical_status(&rendered.payload, "100").is_err());
}

#[test]
fn status_missing_is_distinct_from_forbidden_and_scope_failures() {
    for code in [403, 404] {
        let server = Server::new(move |request| {
            if request.path == "/channels/300/messages/400" {
                return Reply {
                    status: code,
                    ..Reply::json(Value::Null)
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let result = client.reconcile_status(&destination(), "400", &status_rendered());
        if code == 404 {
            assert!(!result.unwrap());
        } else {
            assert!(result.unwrap_err().is::<RejectedScope>());
        }
        assert!(server.requests().iter().all(|r| r.method == "GET"));
    }
    for (path, pointer, replacement) in [
        ("/channels/300/messages/400", "/author/id", json!("42")),
        ("/channels/300/messages/400", "/id", json!("401")),
        ("/channels/300/messages/400", "/guild_id", json!("999")),
        ("/channels/300", "/parent_id", json!("999")),
        ("/channels/300", "/permission_overwrites", json!([])),
        ("/channels/250", "/guild_id", json!("999")),
    ] {
        let server = Server::new(move |request| {
            if request.path == path {
                let mut value = if path.contains("/messages/") {
                    status_receipt(&status_rendered().payload)
                } else if path == "/channels/250" {
                    project_category()
                } else {
                    conversation_metadata()
                };
                value[pointer.trim_start_matches('/')] = replacement.clone();
                if pointer == "/author/id" {
                    value["author"]["id"] = replacement.clone();
                }
                return Reply::json(value);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap_err()
                .is::<RejectedScope>()
        );
        assert!(server.requests().iter().all(|r| r.method == "GET"));
    }
}

#[test]
fn exhausted_read_bucket_does_not_starve_status_edits_or_repeat_unchanged_edits() {
    let mut current = message("400", "300", "123", "Historical status");
    current["embeds"] = json!([{"footer": {"text": "Vendetta agent status"}}]);
    current["flags"] = json!(4096);
    current["pinned"] = json!(true);
    let server =
        Server::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/channels/300/messages/400") => Reply {
                    extra_headers: "X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset-After: 3600\r\n"
                        .into(),
                    ..Reply::json(current.clone())
                },
                ("PATCH", "/channels/300/messages/400") => {
                    current = status_receipt(&request.json());
                    Reply::json(current.clone())
                }
                _ => ordinary_reply(request),
            },
        );
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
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
            .reconcile_status(&destination(), "400", &status_rendered())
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
fn unrepresentable_status_delay_suspends_cosmetics_without_blocking_channel_access() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    server.requests();
    client.defer_status(Duration::MAX);
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .is_err()
    );
    assert!(server.requests().is_empty());
    assert!(client.pin(&destination(), false).is_ok());
}

#[test]
fn status_long_rate_limits_defer_ticks_without_blocking_core_delivery() {
    let server = Server::new(|request| {
        if request.path == "/channels/300/messages/400" && request.method == "GET" {
            return Reply {
                status: 429,
                extra_headers: "Retry-After: 7200\r\n".into(),
                ..Reply::json(json!({"retry_after": 3600, "global": false}))
            };
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap_err()
            .is::<RateLimited>()
    );
    assert!(
        client
            .status_after
            .get()
            .unwrap()
            .saturating_duration_since(Instant::now())
            > Duration::from_secs(7100)
    );
    server.requests();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .is_err()
    );
    assert!(
        client
            .create_status(&destination(), &status_rendered())
            .is_err()
    );
    assert!(server.requests().is_empty());
    assert!(client.pin(&destination(), false).is_ok());
    assert!(!server.requests().is_empty());
}

#[test]
fn status_callbacks_require_current_native_control_and_verified_owner_scope() {
    for case in ["valid", "stale", "nonowner", "spoofed", "guild", "privacy"] {
        let server = Server::new(move |request| {
            if request.path == "/channels/300/messages/400" {
                let mut current = status_receipt(&status_rendered().payload);
                if case == "stale" {
                    current["components"] = json!([]);
                }
                if case == "spoofed" {
                    current["author"]["id"] = json!("42");
                }
                return Reply::json(current);
            }
            if case == "privacy" && request.path == "/channels/300" {
                let mut metadata = conversation_metadata();
                metadata["permission_overwrites"] = json!([]);
                return Reply::json(metadata);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let mut event = interaction();
        event["d"]["message"] = status_receipt(&status_rendered().payload);
        event["d"]["data"]["custom_id"] = json!("s:0123456789abcdef0123456789abcdef:refresh");
        if case == "nonowner" {
            event["d"]["member"]["user"]["id"] = json!("43");
        }
        if case == "guild" {
            event["d"]["guild_id"] = json!("999");
        }
        let incoming = client.decode(&event, &destination(), false).unwrap();
        assert_eq!(incoming.is_some(), case == "valid");
        if let Some(incoming) = incoming {
            assert!(incoming.text.is_none());
            assert_eq!(
                incoming.callback.unwrap().data,
                "s:0123456789abcdef0123456789abcdef:refresh"
            );
        }
        assert!(server.requests().iter().all(|r| r.method == "GET"));
    }
}

#[test]
fn legacy_status_upgrades_same_id_and_never_removes_v2_or_prior_flags() {
    let mut current = message("400", "300", "123", "Historical status");
    current["embeds"] = json!([{"footer": {"text": "Vendetta agent status"}}]);
    current["flags"] = json!(4096);
    current["pinned"] = json!(true);
    let server = Server::new(move |request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/channels/300/messages/400") => Reply::json(current.clone()),
            ("PATCH", "/channels/300/messages/400") => {
                let sent = request.json();
                if sent.get("sticker_ids").is_some() {
                    return Reply {
                        status: 403,
                        ..Reply::json(
                            json!({"code":50080,"message":"Cannot edit stickers within a message"}),
                        )
                    };
                }
                assert_eq!(sent["flags"], components::FLAG | 4096 | 4);
                assert!(sent["content"].is_null());
                assert_eq!(sent["embeds"], json!([]));
                current = status_receipt(&sent);
                Reply::json(current.clone())
            }
            _ => ordinary_reply(request),
        }
    });
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
    assert!(requests.iter().all(|r| r.method != "POST"));
    let mut edit = status_rendered().payload;
    prepare_edit(&mut edit, &json!({"flags": components::FLAG | 4096}));
    assert_eq!(edit["flags"], components::FLAG | 4096 | 4);
    assert!(edit.get("content").is_none());
}

#[test]
fn recursive_receipt_normalization_preserves_actions_and_visible_state() {
    let panel = dashboard_panel(components::DASHBOARD_MARKER);
    let mut receipt = panel.payload.clone();
    receipt["components"][0]["id"] = json!(19);
    receipt["components"][0]["spoiler"] = json!(false);
    receipt["components"][0]["components"][0]["content"] = json!(" \n## Dashboard\nReady\n ");
    receipt["components"][0]["components"][1]["id"] = json!(25);
    receipt["components"][0]["components"][1]["components"][0]["disabled"] = json!(false);
    receipt["components"][0]["components"][2]["components"][0]["min_values"] = json!(1);
    receipt["components"][0]["components"][2]["components"][0]["max_values"] = json!(1);
    receipt["components"][0]["components"][2]["components"][0]["options"][0]["default"] =
        json!(false);
    assert!(status_matches(&receipt, &panel.payload, "100"));
    assert!(has_control(
        &receipt,
        presentation::DASHBOARD_SELECT_ID,
        "d:view:p250:0"
    ));
    assert!(!has_control(
        &receipt,
        presentation::DASHBOARD_SELECT_ID,
        "d:view:p999:0"
    ));
    receipt["components"][0]["components"][2]["components"][0]["options"][0]["value"] =
        json!("d:view:p250:1");
    assert!(!status_matches(&receipt, &panel.payload, "100"));
    receipt["components"][0]["components"][0]["content"] = json!("Unavailable");
    assert!(!status_matches(&receipt, &panel.payload, "100"));
}

#[test]
fn private_views_require_fresh_origin_receipt_owner_scope_and_live_controls() {
    for case in [
        "valid",
        "changed",
        "foreign-author",
        "foreign-webhook",
        "missing",
        "expired",
        "unknown",
        "nonowner",
    ] {
        let server = Server::new(move |request| {
            if request.path == "/webhooks/123/origin-token/messages/800" {
                let mut receipt = view_receipt();
                match case {
                    "changed" => {
                        receipt["components"][0]["components"][2]["components"][0]["options"][0]["value"] =
                            json!("d:view:p999:0")
                    }
                    "foreign-author" => receipt["author"]["id"] = json!("42"),
                    "foreign-webhook" => receipt["webhook_id"] = json!("999"),
                    "missing" => {
                        return Reply {
                            status: 404,
                            ..Reply::json(Value::Null)
                        };
                    }
                    _ => {}
                }
                return Reply::json(receipt);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        if case != "unknown" {
            client.views.insert(
                "800".into(),
                PrivateView {
                    token: "origin-token".into(),
                    expires: if case == "expired" {
                        Instant::now() - Duration::from_secs(1)
                    } else {
                        Instant::now() + MEMORY_LIFETIME
                    },
                    receipt: view_receipt(),
                },
            );
        }
        let mut event = dashboard_event(view_receipt());
        if case == "nonowner" {
            event["d"]["member"]["user"]["id"] = json!("43");
        }
        let incoming = client.decode(&event, &root(), false).unwrap();
        assert_eq!(incoming.is_some(), case == "valid", "{case}");
        assert_eq!(client.is_private_view("700"), case == "valid", "{case}");
        assert!(!client.is_private_view("800"));
        let requests = server.requests();
        assert!(
            requests
                .iter()
                .all(|r| !r.path.contains("/channels/200/messages/800"))
        );
        for request in requests.iter().filter(|r| r.path.starts_with("/webhooks/")) {
            assert!(
                !request
                    .headers
                    .to_ascii_lowercase()
                    .contains("authorization:")
            );
            if request.method == "POST" {
                assert_eq!(request.json()["flags"], components::FLAG | 4 | 64);
                assert!(!has_any_controls(&request.json()));
            }
        }
        if case != "valid" && case != "nonowner" {
            assert!(client.decode(&event, &root(), false).unwrap().is_none());
            assert!(server.requests().iter().all(|r| r.method != "POST"));
        }
    }
}

#[test]
fn private_view_followup_consumed_before_uncertain_response_and_feedback_is_bounded() {
    let server = Server::new(|request| {
        if request.method == "GET" && request.path == "/channels/200/messages/400" {
            let mut receipt = message("400", "200", "123", "");
            let panel = dashboard_panel(components::DASHBOARD_MARKER);
            receipt["components"] = panel.payload["components"].clone();
            receipt["flags"] = panel.payload["flags"].clone();
            return Reply::json(receipt);
        }
        if request.method == "POST" && request.path.starts_with("/webhooks/") {
            return Reply {
                disconnect: true,
                ..Reply::json(Value::Null)
            };
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let mut source = view_receipt();
    source["id"] = json!("400");
    source.as_object_mut().unwrap().remove("webhook_id");
    source["flags"] = json!(components::FLAG);
    source["components"] =
        dashboard_panel(components::DASHBOARD_MARKER).payload["components"].clone();
    assert!(
        client
            .decode(&dashboard_event(source.clone()), &root(), false)
            .unwrap()
            .is_some()
    );
    let view = dashboard_panel(components::VIEW_MARKER);
    assert!(client.answer_view("700", &view).is_err());
    assert!(client.answer_view("700", &view).is_err());
    assert!(
        client
            .decode(&dashboard_event(source), &root(), false)
            .unwrap()
            .is_none()
    );
    assert!(client.views.is_empty());
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|r| r.method == "POST")
            .count(),
        1
    );
    for id in 1..MAX_CALLBACKS {
        client
            .view_feedback
            .insert(id.to_string(), Instant::now() + MEMORY_LIFETIME);
    }
    client.reject_view("999", "not-used");
    assert_eq!(client.view_feedback.len(), MAX_CALLBACKS);
    assert!(server.requests().is_empty());
}

#[test]
fn private_view_navigation_reuses_origin_receipt_even_at_capacity() {
    let mut saved = view_receipt();
    let server = Server::new(move |request| {
        if request.method == "GET" && request.path == "/channels/200/messages/400" {
            let mut receipt = message("400", "200", "123", "");
            let panel = dashboard_panel(components::DASHBOARD_MARKER);
            receipt["components"] = panel.payload["components"].clone();
            receipt["flags"] = panel.payload["flags"].clone();
            return Reply::json(receipt);
        }
        if request.path == "/webhooks/123/private-interaction-token"
            || request.path == "/webhooks/123/private-interaction-token/messages/800"
        {
            if matches!(request.method.as_str(), "POST" | "PATCH") {
                let payload = request.json();
                saved["components"] = payload["components"].clone();
                saved["flags"] = payload["flags"].clone();
            }
            return Reply::json(saved.clone());
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let mut source = message("400", "200", "123", "");
    source["components"] =
        dashboard_panel(components::DASHBOARD_MARKER).payload["components"].clone();
    source["flags"] = json!(components::FLAG);
    assert!(
        client
            .decode(&dashboard_event(source.clone()), &root(), false)
            .unwrap()
            .is_some()
    );
    client
        .answer_view("700", &dashboard_panel(components::VIEW_MARKER))
        .unwrap();
    let mut next = dashboard_event(view_receipt());
    next["d"]["id"] = json!("701");
    next["d"]["token"] = json!("next-interaction-token");
    assert!(client.decode(&next, &root(), false).unwrap().is_some());
    assert!(client.is_private_view("701"));
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "POST").count(), 1);
    for index in 1..MAX_CALLBACKS {
        client.views.insert(
            (1000 + index).to_string(),
            PrivateView {
                token: "unused-origin".into(),
                expires: Instant::now() + MEMORY_LIFETIME,
                receipt: view_receipt(),
            },
        );
    }
    let mut filtered = dashboard_panel(components::VIEW_MARKER);
    filtered.payload["components"][0]["components"][0]["content"] =
        json!("## Ready agents\nOnly the ready conversations.");
    client.answer_view("701", &filtered).unwrap();
    let updated = client.source_message(&root(), "800").unwrap();
    assert_eq!(
        components::text_content(&updated),
        components::text_content(&filtered.payload)
    );
    assert_eq!(client.views.len(), MAX_CALLBACKS);
    let requests = server.requests();
    assert!(
        requests.iter().any(|r| r.method == "PATCH"
            && r.path == "/webhooks/123/private-interaction-token/messages/800")
    );
    assert!(
        requests
            .iter()
            .all(|r| r.method != "POST" && !r.path.contains("next-interaction-token/messages/800"))
    );
    let mut fresh = dashboard_event(source);
    fresh["d"]["id"] = json!("702");
    assert!(client.decode(&fresh, &root(), false).unwrap().is_some());
    assert!(client.answer_view("702", &filtered).is_err());
    assert!(server.requests().iter().all(|r| r.method == "GET"));
    for view in client.views.values_mut() {
        view.expires = Instant::now() - Duration::from_secs(1);
    }
    client.expire_memory();
    assert!(client.views.is_empty());
}

#[test]
fn uncertain_private_view_edit_retires_its_controls_without_replay() {
    let server = Server::new(|request| {
        if request.path == "/webhooks/123/private-interaction-token/messages/800" {
            return Reply {
                disconnect: request.method == "PATCH",
                ..Reply::json(view_receipt())
            };
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    client.views.insert(
        "800".into(),
        PrivateView {
            token: "private-interaction-token".into(),
            expires: Instant::now() + MEMORY_LIFETIME,
            receipt: view_receipt(),
        },
    );
    let event = dashboard_event(view_receipt());
    assert!(client.decode(&event, &root(), false).unwrap().is_some());
    assert!(
        client
            .answer_view("700", &dashboard_panel(components::VIEW_MARKER))
            .is_err()
    );
    assert!(!client.views.contains_key("800"));
    assert!(client.decode(&event, &root(), false).unwrap().is_none());
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
    assert!(requests.iter().all(|r| r.method != "POST"));
}

fn status_rendered() -> Rendered {
    let mut rendered = components::message(vec![components::container(
        vec![
            components::text("## Synthetic session\nRunning"),
            json!({"type": 1, "components": [
                {"type": 2, "style": 5, "label": "Latest", "url": "https://discord.com/channels/100/300/399"},
                {"type": 2, "style": 2, "label": "Refresh", "custom_id": "s:0123456789abcdef0123456789abcdef:refresh"}
            ]}),
            components::text(components::AGENT_MARKER),
        ],
        Some(123),
    )]);
    rendered.payload["_vendetta_status"] = json!(true);
    rendered
}

fn status_receipt(payload: &Value) -> Value {
    let mut receipt = message("400", "300", "123", "Agent status");
    for key in ["content", "embeds", "components", "flags"] {
        if let Some(value) = payload.get(key) {
            receipt[key] = value.clone();
        }
    }
    receipt["components"][0]["id"] = json!(1);
    receipt["components"][0]["spoiler"] = json!(false);
    receipt["components"][0]["components"][0]["id"] = json!(2);
    receipt["components"][0]["components"][1]["components"][1]["disabled"] = json!(false);
    receipt["pinned"] = json!(true);
    receipt
}

fn dashboard_panel(marker: &str) -> Rendered {
    let mut panel = components::message(vec![components::container(
        vec![
            components::text("## Dashboard\nReady"),
            json!({"type": 1, "components": [
                {"type": 2, "style": 2, "label": "Refresh", "custom_id": "d:refresh"}
            ]}),
            json!({"type": 1, "components": [{
                "type": 3, "custom_id": presentation::DASHBOARD_SELECT_ID,
                "options": [{"label": "Project /one", "value": "d:view:p250:0"}]
            }]}),
            components::text(marker),
        ],
        Some(123),
    )]);
    panel.payload["_vendetta_status"] = json!(true);
    panel
}

fn view_receipt() -> Value {
    let mut receipt = message("800", "200", "123", "");
    receipt["components"] = dashboard_panel(components::VIEW_MARKER).payload["components"].clone();
    receipt["flags"] = json!(components::FLAG | 4 | 64);
    receipt["webhook_id"] = json!("123");
    receipt
}

fn dashboard_event(source: Value) -> Value {
    let mut event = interaction();
    event["d"]["channel_id"] = json!("200");
    event["d"]["message"] = source;
    event["d"]["data"] = json!({"component_type": 3,
            "custom_id": presentation::DASHBOARD_SELECT_ID, "values": ["d:view:p250:0"]});
    event
}
