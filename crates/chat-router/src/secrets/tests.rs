//! Tests for secret request routing, prompts, and grant handling.

use super::*;

pub(crate) fn request(id: &str, title: &str, reason: &str, command: &str) -> SecretRequest {
    serde_json::from_value(json!({
        "id": id, "access": "read", "at_ms": 0, "expires_ms": 600_000,
        "requester": {"kind": "agent", "conversation_key": "conversation-a", "title": title,
                      "provider": "claude", "project": "vendetta"},
        "items": [{"reference": "pass://Agents/GitHub PAT/password", "provider": "Proton Pass",
                   "vault": "Agents", "title": "GitHub PAT", "kind": "login", "field": "password"}],
        "reason": reason, "command": command,
        "scopes": ["session", "once", "project", "always"],
    }))
    .unwrap()
}

fn card_text(
    request: &SecretRequest,
    decision: Option<&wire::SecretDecision>,
    now: u64,
) -> StyledText {
    let mut text = StyledText::default();
    push_card_text(&mut text, request, decision, now);
    text
}

fn coded(text: &StyledText) -> Vec<String> {
    let units: Vec<u16> = text.text.encode_utf16().collect();
    text.code
        .iter()
        .map(|&(start, end)| String::from_utf16(&units[start..end]).unwrap())
        .collect()
}

#[test]
fn shown_text_drops_direction_and_invisible_characters_and_stays_one_line() {
    assert_eq!(
        shown("pub\u{202E}lish\u{2066} v1\u{200B}.2\u{FEFF}", 200),
        "publish v1.2"
    );
    assert_eq!(
        shown("line one\n\nAllowed for this session.\r\tok", 200),
        "line one Allowed for this session. ok"
    );
    assert_eq!(
        shown("  \u{2028}spaced\u{0085} out\u{00AD} ", 200),
        "spaced out"
    );
    assert_eq!(shown("tag\u{E0041}\u{E007F}s", 200), "tags");
    assert_eq!(shown("abcdef", 4), "abcd…");
    assert_eq!(shown("ab cd", 2), "ab…");
}

#[test]
fn a_card_marks_every_outside_word_and_drops_the_command_once_settled() {
    let request = request(
        "r1",
        "@everyone Release",
        "see https://evil.example /start <@123>",
        "gh release create v1.2 \u{202E}x",
    );
    let open = card_text(&request, None, 0);
    assert_eq!(
        open.text,
        "Agent “@everyone Release” (claude, vendetta) asks for a secret\n\
         GitHub PAT · password · Agents · Proton Pass\n\
         Reason, in the agent's words: see https://evil.example /start <@123>\n\
         Command, in the agent's words: gh release create v1.2 x\n\
         Expires in 10 minutes."
    );
    assert_eq!(
        coded(&open),
        [
            "@everyone Release",
            "claude",
            "vendetta",
            "GitHub PAT",
            "password",
            "Agents",
            "Proton Pass",
            "see https://evil.example /start <@123>",
            "gh release create v1.2 x",
        ]
    );
    let allowed = wire::SecretDecision {
        state: wire::SecretState::Allowed,
        scope: Some(wire::SecretScope::Session),
        vault: None,
    };
    let settled = card_text(&request, Some(&allowed), 0);
    assert!(!settled.text.contains("gh release"));
    assert!(settled.text.ends_with("\nAllowed for this session."));
    let card = wire_card(&request, "t", 480, Some(allowed)).unwrap();
    assert_eq!(card.command, None);
    assert_eq!(card.requester.name, "@everyone Release");
    let labels: Vec<_> = card.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["This session", "Once", "Project, 8 h", "Always"]);
    assert_eq!(card.choices[2].data, "k:t:project");
    assert_eq!(card.deny, "k:t:deny");
}

#[test]
fn the_headline_quotes_the_agents_title_as_its_own_words() {
    let you = request("r2", "You", "", "");
    let text = card_text(&you, None, 0);
    assert!(
        text.text
            .starts_with("Agent “You” (claude, vendetta) asks for a secret\n"),
        "{}",
        text.text
    );
    assert_eq!(coded(&text)[0], "You");
    let mut untitled = request("r3", "", "", "");
    if let Actor::Agent(agent) = &mut untitled.requester {
        agent.title = Some("\u{202E}\u{200B} ".into());
    }
    assert!(
        card_text(&untitled, None, 0)
            .text
            .starts_with("An agent (claude, vendetta) asks")
    );
}

#[test]
fn an_ask_and_a_confirmation_say_what_the_owner_types_or_confirms() {
    let mut ask = request("r4", "Release", "sign in", "gh auth login");
    ask.access = Access::Ask;
    ask.items.clear();
    ask.scopes = vec![Scope::Once];
    ask.ask = Some(contract::AskTarget {
        label: "GitHub\u{202E} 2FA code".into(),
        origin: Some("https://github.com".into()),
    });
    let text = card_text(&ask, None, 0);
    assert!(
        text.text.starts_with(
            "Agent “Release” (claude, vendetta) asks you for a value: GitHub 2FA code\n\
             To type into https://github.com\n"
        ),
        "{}",
        text.text
    );
    assert!(coded(&text).contains(&"GitHub 2FA code".to_owned()));
    let card = wire_card(&ask, "t", 480, None).unwrap();
    assert_eq!(card.access, wire::SecretAccess::Ask);
    assert_eq!(card.ask.as_ref().unwrap().label, "GitHub 2FA code");
    let labels: Vec<_> = card.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["Send"]);
    let sent = wire::SecretDecision {
        state: wire::SecretState::Allowed,
        scope: Some(wire::SecretScope::Once),
        vault: None,
    };
    assert!(card_text(&ask, Some(&sent), 0).text.ends_with("\nSent."));

    let mut confirm = request("r5", "Release", "", "");
    confirm.access = Access::Confirm;
    confirm.items.clear();
    confirm.scopes = vec![Scope::Once];
    confirm.confirm = Some(contract::ConfirmTarget {
        subject: contract::ConfirmSubject::Secrets,
        title: "config's secrets".into(),
        hash: "h".into(),
        changes: vec![contract::ConfigChange {
            title: "pass://Builds".into(),
            detail: "Agents see this vault".into(),
        }],
    });
    let text = card_text(&confirm, None, 0);
    assert!(
        text.text.contains(
            "asks you to confirm config's secrets\npass://Builds: Agents see this vault\n"
        ),
        "{}",
        text.text
    );
    let card = wire_card(&confirm, "t", 480, None).unwrap();
    assert_eq!(
        card.confirm.unwrap().changes[0].detail,
        "Agents see this vault"
    );
    assert_eq!(card.choices[0].label, "Confirm");
    assert!(
        card_text(&confirm, Some(&sent), 0)
            .text
            .ends_with("\nConfirmed.")
    );

    // A row as long as `vendetta-secrets` makes them, including a long
    // dotted key title (> MAX_NAME), reaches the app whole.
    let mut launch = confirm.clone();
    let long_title = format!(
        "plugins.git-proxy.hosts.\"{}.example.dev\".token.command (new, continued)",
        "a".repeat(80)
    );
    assert!(long_title.len() > MAX_NAME);
    let detail = "\\u{200b}".repeat(25);
    assert_eq!(detail.len(), MAX_WORDS);
    let changes = vec![
        contract::ConfigChange {
            title: long_title.clone(),
            detail: detail.clone(),
        };
        200
    ];
    launch.confirm.as_mut().unwrap().changes = changes;
    let changes = wire_card(&launch, "t", 480, None).unwrap().confirm.unwrap();
    assert_eq!(changes.changes.len(), 200);
    assert!(
        changes
            .changes
            .iter()
            .all(|change| change.title == long_title && change.detail == detail)
    );

    // A command an agent asked to run is a command: Allow, and Allowed.
    let mut command = confirm.clone();
    command.confirm.as_mut().unwrap().subject = contract::ConfirmSubject::Command;
    command.confirm.as_mut().unwrap().title = "running workflow_remove".into();
    let card = wire_card(&command, "t", 480, None).unwrap();
    assert!(card.confirm.unwrap().command);
    assert_eq!(card.choices[0].label, "Allow");
    assert!(
        card_text(&command, Some(&sent), 0)
            .text
            .ends_with("\nAllowed.")
    );
}
