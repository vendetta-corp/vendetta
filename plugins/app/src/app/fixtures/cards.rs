//! Progress turns and interactive card client fixtures (`progress*`, `question`, `approval`, `secrets`).

use super::*;

/// A running turn as the server sends it at revision `rev`.
fn turn(rev: u64, responses: &[&str]) -> Message {
    let mut message = message("102", Some("t1"), Sender::Agent, "");
    message.format = TextFormat::Progress;
    message.responses = responses.iter().map(|text| text.to_string()).collect();
    message.rev = rev;
    crate::app_wire::derive(&mut message);
    message
}

/// The `progress` event that takes `before` to `after`, replacing the
/// responses from `from` on.
fn delta(seq: u64, before: &Message, after: &Message, from: usize) -> Value {
    let delta = wire::ProgressDelta {
        topic: after.topic.clone(),
        id: after.id.clone(),
        base: before.rev,
        rev: after.rev,
        from: from as u32,
        responses: after.responses[from..].to_vec(),
        same: after.same[from..].to_vec(),
        sources: Vec::new(),
        said: Vec::new(),
        thinking: after.thinking.clone(),
        links: after.links.clone(),
        refs: after.refs.clone(),
        edits: Vec::new(),
        edits_link: None,
        edited: 1_700_000_001_000 + seq as i64,
    };
    event(seq, wire::frame("progress", &delta))
}

/// A running turn's progress events: appending, replacing the newest
/// response, a missed event the client recovers with
/// `get_message` while it holds the next one back, then the final reply.
pub(super) fn progress() -> Value {
    let chat = topic("t1", "▶ vendetta / Fix it", Some("g1"), 0);
    let revisions = [
        turn(1, &["Looking"]),
        turn(2, &["Looking", "Found it"]),
        turn(3, &["Looking", "Found it in app.rs"]),
        turn(4, &["Looking", "Found it in app.rs", "Fixing"]),
        turn(5, &["Looking", "Found it in app.rs", "Fixing", "Testing"]),
        turn(
            6,
            &[
                "Looking",
                "Found it in app.rs",
                "Fixing",
                "Testing",
                "Passed",
            ],
        ),
        turn(
            7,
            &[
                "Looking",
                "Found it in app.rs",
                "Fixing",
                "Testing",
                "Passed",
                "Done",
            ],
        ),
    ];
    let mut copy = revisions[5].clone();
    copy.edited = Some(1_700_000_001_016);
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![chat],
            vec![
                message("101", Some("t1"), Sender::Owner, "fix it"),
                revisions[0].clone(),
            ],
        ),
        delta(11, &revisions[0], &revisions[1], 1),
        delta(12, &revisions[1], &revisions[2], 1),
        delta(13, &revisions[2], &revisions[3], 2),
        // The event from 4 to 5 never reached this client: the next one does
        // not apply, and the client asks for the message.
        delta(15, &revisions[4], &revisions[5], 4),
        // Held back while the copy is on its way, then applied to it.
        delta(16, &revisions[5], &revisions[6], 5),
        wire::frame(
            "message_copy",
            &wire::MessageCopy {
                topic: Some("t1".into()),
                id: "102".into(),
                message: Some(copy),
            },
        ),
    ];
    json!({
        "description": "A running turn's `progress` events append responses and replace the newest; one that does not apply to the held revision makes the client send `get_message`, hold later events for that message, and apply them to the `message_copy` the server answers with.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "running", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "101", "from": "owner", "text": "fix it", "history": false, "delivery": "queued"},
                    {"id": "102", "from": "agent", "text": "", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 0},
        },
        "progress": {"t1": {"102": {"rev": 7, "responses": revisions[6].responses}}},
        "requests": [{"topic": "t1", "id": "102"}],
    })
}

/// A device that missed `progress` events gets the message whole in the
/// batch after its welcome; later events apply to that copy.
pub(super) fn progress_catch_up() -> Value {
    let chat = topic("t1", "▶ vendetta / Fix it", Some("g1"), 0);
    let first = turn(1, &["Looking"]);
    let caught = turn(4, &["Looking", "Found it", "Fixing"]);
    let next = turn(5, &["Looking", "Found it", "Fixing", "Testing"]);
    let found = turn(2, &["Looking", "Found it"]);
    let fixing = turn(3, &["Looking", "Found it", "Fixing"]);
    // The server's log holds the deltas; its batch carries the hub's copy.
    let missed: Vec<Arc<String>> = [
        delta(12, &first, &found, 1),
        delta(13, &found, &fixing, 2),
        delta(14, &fixing, &caught, 3),
    ]
    .iter()
    .map(|event| Arc::new(event.to_string()))
    .collect();
    let copies = HashMap::from([(
        "message \"102\"".to_owned(),
        Some(json!({"type": "edit", "message": caught})),
    )]);
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![chat.clone()],
            vec![message("101", Some("t1"), Sender::Owner, "fix it"), first],
        ),
        wire::frame(
            "welcome",
            &wire::Welcome {
                epoch: "a".into(),
                seq: 14,
                device: "d1".into(),
                features: Features::default(),
                harnesses: Vec::new(),
                workers: Vec::new(),
                self_worker: None,
                web_base: None,
                coordinator_web: None,
                list: list_of(std::slice::from_ref(&chat)),
            },
        ),
        batch(&missed, 14, &copies),
        delta(15, &caught, &next, 3),
    ];
    json!({
        "description": "Missed `progress` events come back as one full `edit` of the message in the batch after the welcome, never as deltas to chain; the next `progress` event applies to that copy.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "running", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "101", "from": "owner", "text": "fix it", "history": false, "delivery": "queued"},
                    {"id": "102", "from": "agent", "text": "", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 0},
        },
        "progress": {"t1": {"102": {"rev": 5, "responses": next.responses}}},
    })
}

/// A two-question menu as Claude's AskUserQuestion asks it, each option
/// described, as the router shows it: one card whose page turns in place.
pub(super) fn question() -> Value {
    let native: vendetta_protocol::Question = serde_json::from_value(json!({
        "id": "0123456789abcdef0123456789abcdef",
        "questions": [
            {"id": "0", "header": "Events", "question": "Who hears about it?", "custom": true,
                "options": [{"label": "Every manager (Recommended)", "description": "Each gets it."},
                            {"label": "One lead manager", "description": "The first one gets it."}]},
            {"id": "1", "header": "Display", "question": "Where is it shown?", "custom": true,
                "options": [{"label": "Under each manager", "description": "In every team."},
                            {"label": "Under one", "description": "Listed once."}]},
        ],
    }))
    .unwrap();
    let mut draft = crate::questions::Draft::new(native, "claude").unwrap();
    let menu = |draft: &crate::questions::Draft| {
        let card = draft.card().unwrap();
        let mut message = message("201", Some("t1"), Sender::Agent, &draft.render().unwrap().0);
        message.format = TextFormat::Question;
        message.buttons = card
            .options
            .iter()
            .map(|option| {
                vec![wire::Button {
                    text: option.number.to_string(),
                    data: option.data.clone(),
                    role: None,
                }]
            })
            .chain(std::iter::once(card.actions.clone()))
            .collect();
        message.question = Some(card);
        crate::app_wire::derive(&mut message);
        message
    };
    let first = menu(&draft);
    let pick = first.question.as_ref().unwrap().options[0].data.clone();
    draft.callback(&pick).unwrap();
    let second = menu(&draft);
    let mut asking = topic("t1", "? vendetta / Plugins", Some("g1"), 0);
    asking.state = TopicState::Question;
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![topic("t1", "▶ vendetta / Plugins", Some("g1"), 0)],
            Vec::new(),
        ),
        event(11, json!({"type": "topic", "topic": asking})),
        event(12, json!({"type": "message", "message": first})),
        event(13, json!({"type": "edit", "message": second})),
    ];
    json!({
        "description": "A two-question menu arrives as one card with each option's description, and its page turns in place; `questions` holds the card each message must end with.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Plugins", "state": "question", "read": 0}],
            "messages": {
                "t1": [{"id": "201", "from": "agent", "text": second.text, "history": false}],
            },
            "queues": {},
            "unread": {"t1": 1},
        },
        "questions": {"t1": {"201": second.question}},
    })
}

/// Permission dialogs in a row as the app transport shows them: one
/// answered in place, one closed in the terminal, one still open.
pub(super) fn approval() -> Value {
    let card = |id: &str, approval: wire::Approval| {
        let mut message = message(id, Some("t1"), Sender::Agent, "Approval needed");
        message.format = TextFormat::Plain;
        message.buttons = vec![vec![
            wire::Button {
                text: "Allow once".into(),
                data: format!("a:{id}:allow"),
                role: None,
            },
            wire::Button {
                text: "Deny".into(),
                data: format!("a:{id}:deny"),
                role: Some(wire::ButtonRole::Cancel),
            },
        ]];
        message.approval = Some(approval);
        crate::app_wire::derive(&mut message);
        message
    };
    let bash = wire::Approval {
        tool: "Bash".into(),
        title: Some("List the call sites".into()),
        code: Some("rg -n 'call\\(' src |\n  sort".into()),
        path: None,
        old: None,
        new: None,
        args: None,
        partial: false,
        plan: false,
        reason: Some("This requires explicit approval.".into()),
        agent: None,
        terminal: false,
        decision: None,
        answerable: Some(wire::Answerable::NOW),
    };
    let edit = wire::Approval {
        tool: "Edit".into(),
        title: None,
        code: None,
        path: Some("/src/a.rs".into()),
        old: Some("let a = 1;".into()),
        new: Some("let a = 2;".into()),
        args: None,
        partial: false,
        plan: false,
        reason: None,
        agent: None,
        terminal: false,
        decision: None,
        answerable: Some(wire::Answerable::NOW),
    };
    let first = card("301", bash.clone());
    let mut allowed = first.clone();
    allowed.buttons.clear();
    allowed.approval.as_mut().unwrap().decision = Some(wire::ApprovalDecision::Allowed);
    allowed.rev = 2;
    let second = card("302", edit.clone());
    let third = card("303", bash);
    let mut asking = topic("t1", "⚠ vendetta / Survey", Some("g1"), 0);
    asking.state = TopicState::Approval;
    let exited = wire::Answerable::message(wire::UnanswerableReason::Exited);
    let mut closed = second.approval.clone().unwrap();
    closed.decision = Some(wire::ApprovalDecision::Closed);
    closed.answerable = Some(exited.clone());
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![topic("t1", "▶ vendetta / Survey", Some("g1"), 0)],
            Vec::new(),
        ),
        event(11, json!({"type": "topic", "topic": asking})),
        event(12, json!({"type": "message", "message": first})),
        event(13, json!({"type": "edit", "message": allowed})),
        event(14, json!({"type": "message", "message": second})),
        event(
            15,
            json!({"type": "buttons_cleared", "topic": "t1", "id": "302", "answerable": exited}),
        ),
        event(16, json!({"type": "message", "message": third})),
    ];
    json!({
        "description": "Approvals in a row: one answered in place by an edit, one closed by `buttons_cleared` when its agent exited, which a message still answers, one open; `approvals` holds the card each must end with.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Survey", "state": "approval", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "301", "from": "agent", "text": "Approval needed", "history": false},
                    {"id": "302", "from": "agent", "text": "Approval needed", "history": false},
                    {"id": "303", "from": "agent", "text": "Approval needed", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 3},
        },
        "approvals": {"t1": {
            "301": allowed.approval,
            "302": closed,
            "303": third.approval,
        }},
    })
}

/// Secret request cards as the app transport shows them: a read allowed in
/// place, a save allowed into the vault the owner picked, one closed by
/// `buttons_cleared`, and one that expired. A settled card drops its command.
pub(super) fn secrets() -> Value {
    let button = |text: &str, data: &str| wire::Button {
        text: text.into(),
        data: data.into(),
        role: wire::button_role(text, data),
    };
    let choice = |scope, label: &str, data: String| wire::SecretChoice {
        scope,
        label: label.into(),
        data,
    };
    let requester = wire::SecretRequester {
        name: "Release".into(),
        provider: Some("claude".into()),
        project: Some("vendetta".into()),
        sandbox: None,
        worker: None,
        person: None,
        computers: None,
    };
    let card = |id: &str, text: &str, secret: wire::SecretCard| {
        let mut message = message(id, Some("t1"), Sender::Agent, text);
        message.format = TextFormat::Plain;
        message.buttons = vec![
            secret
                .choices
                .iter()
                .map(|c| button(&c.label, &c.data))
                .collect(),
            vec![button("Deny", &secret.deny)],
        ];
        message.secret = Some(secret);
        message
    };
    let settle = |open: &Message, line: &str, decision: wire::SecretDecision, rev: u64| {
        let mut settled = open.clone();
        settled.buttons.clear();
        let text: Vec<&str> = open
            .text
            .lines()
            .filter(|line| !line.starts_with("Command") && !line.starts_with("Expires"))
            .collect();
        settled.text = format!("{}\n{line}", text.join("\n"));
        let secret = settled.secret.as_mut().unwrap();
        secret.command = None;
        secret.decision = Some(decision);
        settled.rev = rev;
        settled
    };
    let read = |id: &str, token: &str, request: &str| {
        let choices = vec![
            choice(
                wire::SecretScope::Session,
                "This session",
                format!("k:{token}:session"),
            ),
            choice(wire::SecretScope::Once, "Once", format!("k:{token}:once")),
            choice(
                wire::SecretScope::Project,
                "Project, 8 h",
                format!("k:{token}:project"),
            ),
            choice(
                wire::SecretScope::Always,
                "Always",
                format!("k:{token}:always"),
            ),
        ];
        card(
            id,
            "Agent “Release” (claude, vendetta) asks for a secret\nGitHub PAT · password · Agents · Proton Pass\nReason, in the agent's words: publish v1.2\nCommand, in the agent's words: gh release create v1.2\nExpires in 10 minutes.",
            wire::SecretCard {
                request: request.into(),
                access: wire::SecretAccess::Read,
                requester: requester.clone(),
                items: vec![wire::SecretItem {
                    reference: "pass://Agents/GitHub PAT/password".into(),
                    provider: "Proton Pass".into(),
                    vault: "Agents".into(),
                    title: "GitHub PAT".into(),
                    kind: "login".into(),
                    field: "password".into(),
                }],
                save: None,
                ask: None,
                confirm: None,
                reason: Some("publish v1.2".into()),
                command: Some("gh release create v1.2".into()),
                expires_ms: Some(1_700_000_600_000),
                choices,
                deny: format!("k:{token}:deny"),
                decision: None,
            },
        )
    };
    let first = read("401", "t401", "r1");
    let allowed = settle(
        &first,
        "Allowed for this session.",
        wire::SecretDecision {
            state: wire::SecretState::Allowed,
            scope: Some(wire::SecretScope::Session),
            vault: None,
        },
        2,
    );
    let save = card(
        "402",
        "Agent “Release” (claude, vendetta) asks to save a secret\nCloudflare deploy · password · to Agents · Proton Pass\nReason, in the agent's words: keep the deploy token\nExpires in 10 minutes.",
        wire::SecretCard {
            request: "r2".into(),
            access: wire::SecretAccess::Save,
            requester: requester.clone(),
            items: Vec::new(),
            save: Some(wire::SecretSave {
                provider: "Proton Pass".into(),
                title: "Cloudflare deploy".into(),
                fields: vec!["password".into()],
                vault: "v1".into(),
                vaults: vec![
                    wire::SecretVault {
                        id: "v1".into(),
                        name: "Agents".into(),
                    },
                    wire::SecretVault {
                        id: "v2".into(),
                        name: "Work".into(),
                    },
                ],
            }),
            ask: None,
            confirm: None,
            reason: Some("keep the deploy token".into()),
            command: None,
            expires_ms: Some(1_700_000_600_000),
            choices: vec![
                choice(
                    wire::SecretScope::Session,
                    "This session",
                    "k:t402:session".into(),
                ),
                choice(wire::SecretScope::Once, "Once", "k:t402:once".into()),
                choice(
                    wire::SecretScope::Project,
                    "Project, 8 h",
                    "k:t402:project".into(),
                ),
            ],
            deny: "k:t402:deny".into(),
            decision: None,
        },
    );
    let saved = settle(
        &save,
        "Allowed once, saved to Work.",
        wire::SecretDecision {
            state: wire::SecretState::Allowed,
            scope: Some(wire::SecretScope::Once),
            vault: Some("Work".into()),
        },
        2,
    );
    let third = read("403", "t403", "r3");
    let mut closed = third.secret.clone().unwrap();
    closed.decision = Some(wire::SecretDecision {
        state: wire::SecretState::Closed,
        scope: None,
        vault: None,
    });
    let fourth = read("404", "t404", "r4");
    let expired = settle(
        &fourth,
        "Expired undecided.",
        wire::SecretDecision {
            state: wire::SecretState::Expired,
            scope: None,
            vault: None,
        },
        3,
    );
    let frames = vec![
        snapshot(
            "s",
            20,
            vec![topic("t1", "▶ vendetta / Release", Some("g1"), 0)],
            Vec::new(),
        ),
        event(21, json!({"type": "message", "message": first})),
        event(22, json!({"type": "edit", "message": allowed})),
        event(23, json!({"type": "message", "message": save})),
        event(24, json!({"type": "edit", "message": saved})),
        event(25, json!({"type": "message", "message": third})),
        event(
            26,
            json!({"type": "buttons_cleared", "topic": "t1", "id": "403"}),
        ),
        event(27, json!({"type": "message", "message": fourth})),
        event(28, json!({"type": "edit", "message": expired})),
    ];
    let line = |message: &Message| json!({"id": message.id, "from": "agent", "text": message.text, "history": false});
    json!({
        "description": "Secret request cards: a read allowed in place by an edit, a save allowed into the vault the owner picked, one closed by `buttons_cleared`, one expired; a settled card drops its command; `secrets` holds the card each must end with.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Release", "state": "running", "read": 0}],
            "messages": {"t1": [line(&allowed), line(&saved), line(&third), line(&expired)]},
            "queues": {},
            "unread": {"t1": 4},
        },
        "secrets": {"t1": {
            "401": allowed.secret,
            "402": saved.secret,
            "403": closed,
            "404": expired.secret,
        }},
    })
}
