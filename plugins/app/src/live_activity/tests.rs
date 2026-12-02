use super::*;
use vendetta_kit::live::Summary;

/// A `live` frame's report, read as the server reads it.
fn read_report(value: &Value) -> Result<Report> {
    Report::read(&serde_json::from_value(value.clone())?)
}

const NOW: i64 = 1_800_000_000_000;
const TOKEN: &str = "abababababababababababababababababababababababababababababababab";
const START: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

fn status(needs: u32, working: u32, topic: &str) -> Content {
    Content {
        title: format!("{topic} title"),
        summary: Some(Summary { needs, working }),
        topic: Some(topic.into()),
        ..Content::default()
    }
}

fn wanted(id: &str, content: Content, active: bool) -> Wanted {
    Wanted {
        id: id.into(),
        content,
        active,
        dismiss_ms: None,
    }
}

fn showing(key: &str, started_ms: i64) -> LiveTokens {
    LiveTokens {
        status: true,
        start: Some(START.into()),
        activities: vec![LiveInstance {
            key: key.into(),
            started_ms,
            token: Some(TOKEN.into()),
        }],
    }
}

fn sent(key: &str, content: Content, at_ms: i64) -> HashMap<String, Sent> {
    HashMap::from([(key.to_owned(), Sent { content, at_ms })])
}

#[test]
fn a_wanted_activity_starts_once_with_the_start_token() {
    let tokens = LiveTokens {
        start: Some(START.into()),
        ..LiveTokens::default()
    };
    let want = [wanted(STATUS, status(0, 1, "t1"), true)];
    let (pushes, next) = plan(NOW, &want, &tokens, &HashMap::new());
    assert_eq!(pushes.len(), 1);
    assert_eq!(
        (pushes[0].event, pushes[0].token.as_str()),
        (Event::Start, START)
    );
    assert_eq!(pushes[0].key, format!("status@{NOW}"));
    assert_eq!(next.activities[0].token, None);
    // Waiting for its token: no second start, no update.
    let (pushes, kept) = plan(NOW + 30_000, &want, &next, &HashMap::new());
    assert!(pushes.is_empty());
    assert_eq!(kept, next);
    // A token that never comes: it starts again after a while.
    let (pushes, _) = plan(NOW + TOKEN_WAIT_MS, &want, &next, &HashMap::new());
    assert_eq!(pushes[0].event, Event::Start);
    // Without a start token nothing starts.
    let none = LiveTokens::default();
    assert!(plan(NOW, &want, &none, &HashMap::new()).0.is_empty());
    // Nothing wanted active: nothing starts.
    let quiet = [wanted(STATUS, status(0, 0, "t1"), false)];
    assert!(plan(NOW, &quiet, &tokens, &HashMap::new()).0.is_empty());
}

#[test]
fn status_updates_coalesce_and_go_at_once_only_when_something_newly_asks() {
    let key = format!("status@{NOW}");
    let tokens = showing(&key, NOW);
    let working = status(0, 1, "t1");
    // Unchanged content is never sent again.
    let last = sent(&key, working.clone(), NOW);
    let want = [wanted(STATUS, working.clone(), true)];
    assert!(plan(NOW + 60_000, &want, &tokens, &last).0.is_empty());
    // A change within the gap waits, then goes at priority 5.
    let more = [wanted(STATUS, status(0, 2, "t2"), true)];
    assert!(plan(NOW + 5_000, &more, &tokens, &last).0.is_empty());
    let (pushes, _) = plan(NOW + STATUS_GAP_MS, &more, &tokens, &last);
    assert_eq!((pushes[0].event, pushes[0].priority), (Event::Update, 5));
    // Something newly asks: at once, priority 10.
    let asks = [wanted(STATUS, status(1, 1, "t3"), true)];
    let (pushes, _) = plan(NOW + 1_000, &asks, &tokens, &last);
    assert_eq!((pushes[0].event, pushes[0].priority), (Event::Update, 10));
    // Another chat asks first: at once too; the same one asking less is not.
    let asked = sent(&key, status(2, 0, "t3"), NOW);
    let other = [wanted(STATUS, status(2, 0, "t4"), true)];
    assert_eq!(plan(NOW + 1_000, &other, &tokens, &asked).0[0].priority, 10);
    let fewer = [wanted(STATUS, status(1, 0, "t3"), true)];
    assert!(plan(NOW + 1_000, &fewer, &tokens, &asked).0.is_empty());
}

#[test]
fn agent_updates_go_at_priority_10_at_most_every_5_seconds() {
    let key = format!("agent:coach@{NOW}");
    let tokens = showing(&key, NOW);
    let set = |n: u32| Content {
        title: "Squats".into(),
        subtitle: Some(format!("Set {n} of 5")),
        ..Content::default()
    };
    let last = sent(&key, set(3), NOW);
    let want = [wanted("agent:coach", set(4), true)];
    assert!(plan(NOW + 4_000, &want, &tokens, &last).0.is_empty());
    let (pushes, _) = plan(NOW + AGENT_GAP_MS, &want, &tokens, &last);
    assert_eq!((pushes[0].event, pushes[0].priority), (Event::Update, 10));
}

#[test]
fn activities_end_with_their_dismissal_and_restart_before_8_hours() {
    let key = format!("agent:coach@{NOW}");
    let tokens = showing(&key, NOW);
    let mut ended = wanted(
        "agent:coach",
        Content {
            title: "Done".into(),
            ..Content::default()
        },
        false,
    );
    ended.dismiss_ms = Some(NOW + 300_000);
    let (pushes, next) = plan(NOW + 10, &[ended], &tokens, &HashMap::new());
    assert_eq!(
        (pushes[0].event, pushes[0].dismiss_ms),
        (Event::End, Some(NOW + 300_000))
    );
    assert!(next.activities.is_empty());
    // One the worker no longer lists ends at once.
    let (pushes, next) = plan(NOW + 10, &[], &tokens, &HashMap::new());
    assert_eq!(
        (pushes[0].event, pushes[0].dismiss_ms),
        (Event::End, Some(NOW + 10))
    );
    assert!(next.activities.is_empty());
    // Past 7 h 45 min: end now, and start a new one.
    let want = [wanted(
        "agent:coach",
        Content {
            title: "Squats".into(),
            ..Content::default()
        },
        true,
    )];
    let (pushes, next) = plan(NOW + ROTATE_MS, &want, &tokens, &HashMap::new());
    let events: Vec<_> = pushes.iter().map(|push| push.event).collect();
    assert_eq!(events, [Event::End, Event::Start]);
    assert_eq!(next.activities.len(), 1);
    assert_eq!(
        next.activities[0].key,
        format!("agent:coach@{}", NOW + ROTATE_MS)
    );
}

#[test]
fn the_status_activity_is_always_on_and_restarts_when_gone() {
    let quiet = crate::app::live::StatusLive {
        content: status(0, 0, "t1"),
    };
    let want = status_wanted(quiet);
    assert!(want.active);
    // Nothing running on the phone: it starts, quiet or not.
    let tokens = LiveTokens {
        start: Some(START.into()),
        ..LiveTokens::default()
    };
    let (pushes, _) = plan(NOW, std::slice::from_ref(&want), &tokens, &HashMap::new());
    assert_eq!(pushes[0].event, Event::Start);
    // Showing and unchanged: nothing is sent, and it never ends on quiet.
    let key = format!("status@{NOW}");
    let showing = showing(&key, NOW);
    let last = sent(&key, want.content.clone(), NOW);
    assert!(
        plan(
            NOW + 3_600_000,
            std::slice::from_ref(&want),
            &showing,
            &last
        )
        .0
        .is_empty()
    );
}

#[test]
fn payloads_follow_apples_live_activity_format() {
    let start = Push {
        event: Event::Start,
        key: format!("status@{NOW}"),
        token: START.into(),
        priority: 10,
        content: status(1, 2, "t1"),
        dismiss_ms: None,
    };
    let value: Value = serde_json::from_str(&payload(&start, NOW)).unwrap();
    let aps = &value["aps"];
    assert_eq!(aps["event"], "start");
    assert_eq!(aps["timestamp"], NOW / 1000);
    assert_eq!(aps["attributes-type"], "VendettaActivity");
    assert_eq!(
        aps["attributes"],
        json!({"kind": "status", "key": format!("status@{NOW}")})
    );
    assert_eq!(aps["input-push-token"], 1);
    assert_eq!(aps["alert"]["title"], "t1 title");
    assert!(aps["alert"].get("sound").is_none() && aps.get("sound").is_none());
    assert_eq!(
        aps["content-state"],
        serde_json::to_value(status(1, 2, "t1")).unwrap()
    );
    assert_eq!(aps["stale-date"], (NOW + STALE_MS) / 1000);
    assert_eq!(aps["relevance-score"], 50);
    let end = Push {
        event: Event::End,
        key: format!("agent:coach@{NOW}"),
        dismiss_ms: Some(NOW + 60_000),
        ..start
    };
    let value: Value = serde_json::from_str(&payload(&end, NOW)).unwrap();
    let aps = &value["aps"];
    assert_eq!(aps["event"], "end");
    assert_eq!(aps["dismissal-date"], (NOW + 60_000) / 1000);
    assert_eq!(aps["relevance-score"], 100);
    for absent in ["attributes", "alert", "stale-date", "input-push-token"] {
        assert!(aps.get(absent).is_none(), "{absent}");
    }
    assert!(payload(&end, NOW).len() < 4096);
}

#[test]
fn reports_replace_the_devices_list_but_keep_fresh_starts() {
    let held = LiveTokens {
        status: true,
        start: Some(START.into()),
        activities: vec![
            LiveInstance {
                key: format!("status@{NOW}"),
                started_ms: NOW,
                token: None,
            },
            LiveInstance {
                key: "agent:a@1".into(),
                started_ms: 1,
                token: Some(TOKEN.into()),
            },
        ],
    };
    let report = read_report(&json!({
        "start": START.to_uppercase(),
        "activities": [{"key": "agent:b@1700000000000", "token": TOKEN}],
    }))
    .unwrap();
    assert_eq!(
        report.describe(),
        "start token present, 1 activities (1 with update tokens), status on"
    );
    assert!(report.registered().start);
    let merged = report.merge(held, NOW + 1_000);
    assert!(merged.status);
    assert_eq!(merged.start.as_deref(), Some(START));
    let keys: Vec<_> = merged
        .activities
        .iter()
        .map(|a| (a.key.as_str(), a.started_ms))
        .collect();
    assert_eq!(
        keys,
        [
            ("agent:b@1700000000000", 1_700_000_000_000),
            (format!("status@{NOW}").as_str(), NOW)
        ]
    );
    for bad in [
        json!({"start": "zz"}),
        json!({"activities": [{"key": "nokey"}]}),
        json!({"activities": [{"key": "a@1", "token": "short"}]}),
    ] {
        assert!(read_report(&bad).is_err(), "{bad}");
    }
}

#[test]
fn reports_carry_the_status_switch_and_log_what_ios_says_without_tokens() {
    let report = read_report(&json!({
        "start": START,
        "activities": [],
        "status": false,
        "info": {"os": "26.1", "enabled": true, "frequent": false, "start_token_seen": true,
                 "request": "failed: ActivityAuthorizationError 2", "secret": "never logged"},
    }))
    .unwrap();
    let line = report.describe();
    assert_eq!(
        line,
        "start token present, 0 activities (0 with update tokens), status off, os 26.1, enabled true, \
         frequent false, start_token_seen true, request failed: ActivityAuthorizationError 2"
    );
    assert!(!line.contains(START) && !line.contains("never logged"));
    assert!(!report.registered().status);
    assert!(!report.merge(LiveTokens::default(), NOW).status);
}

#[test]
fn a_device_with_the_status_switch_off_gets_its_status_activity_ended() {
    let key = format!("status@{NOW}");
    let mut tokens = showing(&key, NOW);
    tokens.status = false;
    let wanted = [
        status_wanted(crate::app::live::StatusLive {
            content: status(1, 0, "t1"),
        }),
        wanted(
            "agent:coach",
            Content {
                title: "Squats".into(),
                ..Content::default()
            },
            true,
        ),
    ];
    let mine = for_device(&wanted, &tokens);
    assert_eq!(
        mine.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(),
        ["agent:coach"]
    );
    let (pushes, next) = plan(NOW + 10, &mine, &tokens, &HashMap::new());
    let events: Vec<_> = pushes
        .iter()
        .map(|p| (p.event, p.key.split('@').next().unwrap().to_owned()))
        .collect();
    assert_eq!(
        events,
        [
            (Event::End, "status".into()),
            (Event::Start, "agent:coach".into())
        ]
    );
    assert!(
        next.activities
            .iter()
            .all(|a| !a.key.starts_with("status@"))
    );
}

#[test]
fn after_a_notice_a_status_change_goes_without_its_gap() {
    let key = format!("status@{NOW}");
    let tokens = showing(&key, NOW);
    let last = sent(&key, status(0, 2, "t1"), NOW);
    let fewer = [wanted(STATUS, status(0, 1, "t1"), true)];
    assert!(plan(NOW + 3_000, &fewer, &tokens, &last).0.is_empty());
    let (pushes, _) = plan_prompt(NOW + 3_000, &fewer, &tokens, &last, true);
    assert_eq!((pushes[0].event, pushes[0].priority), (Event::Update, 5));
}

fn with_usage(mut content: Content, usage: &[(&str, u32)]) -> Content {
    content.usage = usage
        .iter()
        .map(|(name, left)| kit::Usage {
            name: name.split(' ').next().unwrap().into(),
            left: *left,
            window: name.split(' ').nth(1).unwrap_or("wk").into(),
            resets: Some(NOW + 3_600_000),
        })
        .collect();
    content
}

#[test]
fn usage_alone_pushes_only_when_it_crosses_twenty_or_ten_percent() {
    let key = format!("status@{NOW}");
    let tokens = showing(&key, NOW);
    let later = NOW + 10 * 60_000;
    let last = sent(&key, with_usage(status(0, 1, "t1"), &[("Claude", 62)]), NOW);
    let plan_for = |usage: &[(&str, u32)]| {
        let want = [wanted(STATUS, with_usage(status(0, 1, "t1"), usage), true)];
        plan(later, &want, &tokens, &last).0
    };
    // Drifting within a band, or a provider appearing with plenty left: nothing.
    assert!(plan_for(&[("Claude", 41)]).is_empty());
    // Each window is its own: the 5-hour one dropping low beside a full week pushes.
    assert!(plan_for(&[("Claude", 62), ("Claude 5h", 50)]).is_empty());
    assert_eq!(plan_for(&[("Claude", 62), ("Claude 5h", 12)]).len(), 1);
    assert!(plan_for(&[("Claude", 20), ("Codex", 90)]).is_empty());
    // Under 20%, under 10%, or a low provider coming in: one low-priority push.
    for crossed in [
        &[("Claude", 19)][..],
        &[("Claude", 9)],
        &[("Claude", 62), ("Codex", 15)],
    ] {
        let pushes = plan_for(crossed);
        assert_eq!((pushes.len(), pushes[0].priority), (1, 5), "{crossed:?}");
        assert_eq!(pushes[0].content.usage.len(), crossed.len());
    }
    // From low back up, as a window resets: the colour clears.
    let low = sent(&key, with_usage(status(0, 1, "t1"), &[("Claude", 12)]), NOW);
    let reset = [wanted(
        STATUS,
        with_usage(status(0, 1, "t1"), &[("Claude", 100)]),
        true,
    )];
    assert_eq!(plan(later, &reset, &tokens, &low).0.len(), 1);
    let lower = [wanted(
        STATUS,
        with_usage(status(0, 1, "t1"), &[("Claude", 10)]),
        true,
    )];
    assert!(plan(later, &lower, &tokens, &low).0.is_empty());
    // Anything else changing carries the newest figures, within its gap.
    let busier = [wanted(
        STATUS,
        with_usage(status(0, 2, "t1"), &[("Claude", 41)]),
        true,
    )];
    let pushes = plan(later, &busier, &tokens, &last).0;
    assert_eq!(pushes[0].content.usage[0].left, 41);
}

#[test]
fn a_full_status_with_usage_fits_apples_limit() {
    let mut content = status(9, 99, "t-0123456789abcdef0123456789abcdef");
    content.title = "x".repeat(kit::MAX_TITLE);
    content.subtitle = Some("y".repeat(kit::MAX_SUBTITLE));
    content.icon = Some("questionmark.bubble".into());
    content.tone = Some(kit::Tone::Ask);
    content.projects = (0..kit::MAX_PROJECTS)
        .map(|n| kit::ProjectRow {
            name: format!("{n}{}", "p".repeat(kit::MAX_PROJECT_NAME - 1)),
            color: Some(11),
            needs: 99,
            working: 99,
        })
        .collect();
    content.more = Some(99);
    content.usage = vec![
        kit::Usage {
            name: "c".repeat(kit::MAX_USAGE_NAME),
            left: 100,
            window: "w".repeat(kit::MAX_USAGE_WINDOW),
            resets: Some(NOW + 7 * 86_400_000),
        };
        kit::MAX_USAGE
    ];
    kit::validate(&content, NOW).unwrap();
    let start = Push {
        event: Event::Start,
        key: format!("status@{NOW}"),
        token: START.into(),
        priority: 10,
        content,
        dismiss_ms: None,
    };
    assert!(payload(&start, NOW).len() < 4096);
}
