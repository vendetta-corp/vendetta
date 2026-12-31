//! Unit tests for usage collection, cache parsing, and login grouping.

use super::accounts::{AccountReading, same_account};
use super::caches::{parse_claude_json, parse_limits, read_omp_limits};
use super::*;
use crate::model::ClaudeAccount;

#[test]
fn builds_agy_tiers_from_worker_limits() {
    let now = 1_800_000_000_000_i64;
    let raw = json!([
        {
            "name": "Weekly",
            "scope": "Gemini Models",
            "used_percent": 25.0,
            "window_minutes": 10080,
            "resets_at_ms": now + 86_400_000,
            "as_of_ms": now - 5_000
        },
        {
            "name": "5-hour",
            "scope": "Gemini Models",
            "used_percent": 60.0,
            "window_minutes": 300,
            "resets_at_ms": now + 3_600_000,
            "as_of_ms": now - 5_000
        },
        {
            "name": "Weekly",
            "scope": "Claude and GPT models",
            "used_percent": 0.0,
            "window_minutes": 10080,
            "as_of_ms": now - 5_000
        }
    ]);
    let parsed = agy_from_limits(parse_limits(&raw, now), vec!["Antigravity".into()]);
    assert_eq!(parsed.state, SourceState::Ready);
    assert_eq!(parsed.tiers.len(), 2);
    assert_eq!(parsed.tiers[0].name, "Claude and GPT models");
    assert_eq!(parsed.tiers[0].limits[0].used_percent, 0.0);
    assert_eq!(parsed.tiers[1].name, "Gemini Models");
    assert_eq!(parsed.tiers[1].limits.len(), 2);
    assert_eq!(parsed.tiers[1].limits[0].name, "Weekly");
    assert_eq!(parsed.tiers[1].limits[0].used_percent, 25.0);
    assert_eq!(parsed.tiers[1].limits[1].name, "5-hour");
    assert_eq!(parsed.tiers[1].limits[1].used_percent, 60.0);
}

#[test]
fn reads_claude_json_with_its_email_and_no_token() {
    let now = 1_800_000_000_000_i64;
    let later = chrono::DateTime::from_timestamp_millis(now + 3_600_000)
        .unwrap()
        .to_rfc3339();
    let raw = json!({
        "oauthAccount": {
            "accountUuid": "acc-1",
            "emailAddress": "me@example.com",
            "organizationType": "claude_max",
            "organizationRateLimitTier": "default_claude_max_20x"
        },
        "cachedUsageUtilization": {
            "accountUuid": "acc-1",
            "fetchedAtMs": now - 120_000,
            "utilization": {
                "five_hour": {"utilization": 42.0, "resets_at": later},
                "seven_day": {"utilization": 68.0, "resets_at": later}
            }
        }
    });
    let acc = parse_claude_json(&raw, now).unwrap();
    assert_eq!(acc.plan.as_deref(), Some("max 20x"));
    assert_eq!(acc.limits.len(), 2);
    assert_eq!(acc.limits[0].used_percent, 42.0);
    assert_eq!(acc.limits[1].used_percent, 68.0);
    assert_eq!(acc.email.as_deref(), Some("me@example.com"));
    assert!(!serde_json::to_string(&acc).unwrap().contains("acc-1"));
}

#[test]
fn reads_omp_limits_json_leaving_out_expired_windows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("omp-limits.json");
    let now = 10_000_i64;
    std::fs::write(
        &path,
        json!({
            "anthropic": {
                "plan": "max",
                "as_of_ms": 9_000,
                "limits": [
                    {"name": "5-hour", "window_minutes": 300, "used_percent": 35.0, "resets_at_ms": 50_000},
                    {"name": "Old", "used_percent": 90.0, "resets_at_ms": 5_000}
                ]
            }
        })
        .to_string(),
    )
    .unwrap();
    let accounts = read_omp_limits(&path, now);
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].label, "Claude");
    assert_eq!(accounts[0].limits.len(), 1);
    assert_eq!(accounts[0].limits[0].used_percent, 35.0);
}

#[test]
fn probes_one_agent_per_distinct_login_and_groups_claude_accounts() {
    let now = 1_800_000_000_000_i64;
    let reset_own = now + 7_200_000;
    let reset_coord = now + 10_800_000;
    let agents = json!({
        "agents": [
            {
                "id": "a1", "provider": "claude", "title": "first",
                "conversation_key": "c:a1"
            },
            {
                "id": "a1b", "provider": "claude", "title": "duplicate host agent",
                "conversation_key": "c:a1b"
            },
            {
                "id": "a2", "provider": "claude", "title": "on another computer",
                "conversation_key": "c:a2", "worker": "c2"
            },
            {
                "id": "a4", "provider": "claude", "title": "in a sandbox",
                "conversation_key": "c:a4", "sandbox": {"name": "box1"}
            },
            {
                "id": "a3", "provider": "codex", "title": "Fix HUD",
                "conversation_key": "c:a3", "person": "ana"
            }
        ]
    });
    let people = json!({
        "people": [
            {"name": "ana", "display_name": "Ana"}
        ]
    });
    let mut probed = Vec::new();
    let snapshot = assemble(
        &agents,
        Some(&people),
        AgyUsage::default(),
        |key, _| {
            probed.push(key.to_owned());
            match key {
                "c:a1" => Some(json!({
                    "provider": "claude", "plan": "max 20x",
                    "limits": [
                        {"name": "5-hour", "used_percent": 32.0, "window_minutes": 300, "resets_at_ms": reset_own, "as_of_ms": now - 5_000},
                        {"name": "weekly", "used_percent": 55.0, "window_minutes": 10080, "resets_at_ms": reset_own + 86_400_000, "as_of_ms": now - 5_000}
                    ],
                    "login": {"provider": "claude", "source": "own"}
                })),
                "c:a2" => Some(json!({
                    "provider": "claude", "plan": "max 5x",
                    "limits": [
                        {"name": "5-hour", "used_percent": 84.0, "window_minutes": 300, "resets_at_ms": reset_coord, "as_of_ms": now - 5_000}
                    ],
                    "login": {"provider": "claude", "source": "coordinator"}
                })),
                "c:a3" => Some(json!({
                    "provider": "codex", "plan": "pro",
                    "limits": [
                        {"name": "5-hour", "used_percent": 18.0, "window_minutes": 300, "resets_at_ms": reset_coord, "as_of_ms": now - 20_000}
                    ]
                })),
                _ => None,
            }
        },
        now,
    );
    // `c:a1b` was skipped because it shares `(claude, None, None, None)` with `c:a1`,
    // `c:a4` because the proxies tell the limits of the login its sandbox has.
    assert_eq!(probed, vec!["c:a1", "c:a2", "c:a3"]);
    assert_eq!(snapshot.claude_accounts.len(), 2);
    assert_eq!(snapshot.claude_accounts[0].source, AccountSource::Own);
    assert_eq!(
        snapshot.claude_accounts[1].source,
        AccountSource::Coordinator
    );
    assert_eq!(snapshot.codex.plan.as_deref(), Some("pro"));
    assert_eq!(snapshot.codex.limits.len(), 1);
}

#[test]
fn omp_and_claude_code_on_one_account_merge_into_one_card() {
    let now = 1_800_000_000_000_i64;
    let reset_5h = now + 7_200_000;
    let reset_7d = now + 3 * 86_400_000;
    let agents = json!({
        "agents": [
            {"id": "c1", "provider": "claude", "conversation_key": "k:claude"},
            {"id": "o1", "provider": "omp", "conversation_key": "k:omp"}
        ]
    });
    let snapshot = assemble(
        &agents,
        None,
        AgyUsage::default(),
        |key, _| match key {
            "k:omp" => Some(json!({
                "provider": "omp",
                "model": {"id": "claude-opus-4-6", "name": "Claude Opus", "provider": "anthropic"},
                "plan": "max",
                "limits": [
                    {"name": "5-hour", "used_percent": 47.0, "window_minutes": 300, "resets_at_ms": reset_5h, "as_of_ms": now - 5_000}
                ],
                "logins": [
                    {"provider": "claude", "source": "own"},
                    {"provider": "native", "source": "own"}
                ]
            })),
            "k:claude" => Some(json!({
                "provider": "claude",
                "plan": "max 20x",
                "limits": [
                    {"name": "5-hour", "used_percent": 39.0, "window_minutes": 300, "resets_at_ms": reset_5h, "as_of_ms": now - 60_000},
                    {"name": "weekly", "used_percent": 68.0, "window_minutes": 10080, "resets_at_ms": reset_7d, "as_of_ms": now - 60_000}
                ],
                "login": {"provider": "claude", "source": "own"}
            })),
            _ => None,
        },
        now,
    );

    assert_eq!(snapshot.claude_accounts.len(), 1);
    assert!(snapshot.omp_accounts.is_empty());
    let acc = &snapshot.claude_accounts[0];
    assert_eq!(acc.source, AccountSource::Own);
    assert_eq!(acc.plan.as_deref(), Some("max 20x"));
    assert_eq!(acc.harnesses, vec!["Claude Code", "omp"]);
    assert_eq!(acc.limits.len(), 2);
    let five_hour = acc.limits.iter().find(|l| l.name == "5-hour").unwrap();
    assert_eq!(five_hour.used_percent, 47.0);

    let built = crate::page::build(&snapshot, false, now);
    let nodes = built["nodes"].as_object().unwrap();
    assert_eq!(nodes["cards"]["children"], json!(["card:claude:0"]));
    assert_eq!(nodes["card:claude:0"]["title"], "Claude · Max 20x");
    assert_eq!(nodes["h:claude:0"]["text"], "Claude Code, omp");
}

#[test]
fn local_caches_merge_omp_anthropic_and_codex_by_login_and_keep_distinct_keys() {
    let now = 1_800_000_000_000_i64;
    let reset_own_5h = now + 7_200_000;
    let reset_own_7d = now + 3 * 86_400_000;
    let reset_coord_5h = now + 10_800_000;
    let dir = tempfile::tempdir().unwrap();
    let claude_dir = dir.path().join("claude");
    let state_dir = dir.path().join("state");
    std::fs::create_dir_all(&claude_dir).unwrap();
    std::fs::create_dir_all(&state_dir).unwrap();

    let reset_own_5h_rfc = chrono::DateTime::from_timestamp_millis(reset_own_5h)
        .unwrap()
        .to_rfc3339();
    let reset_own_7d_rfc = chrono::DateTime::from_timestamp_millis(reset_own_7d)
        .unwrap()
        .to_rfc3339();
    std::fs::write(
        claude_dir.join(".claude.json"),
        json!({
            "oauthAccount": {
                "accountUuid": "acct-own-1",
                "organizationUuid": "org-own-1",
                "organizationType": "claude_max",
                "organizationRateLimitTier": "default_claude_max_20x"
            },
            "cachedUsageUtilization": {
                "accountUuid": "acct-own-1",
                "fetchedAtMs": now - 60_000,
                "utilization": {
                    "five_hour": {"utilization": 39.0, "resets_at": reset_own_5h_rfc},
                    "seven_day": {"utilization": 61.0, "resets_at": reset_own_7d_rfc}
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    // omp-limits.json has anthropic (matching Owner's reset time, fresher reading),
    // openai-codex (merges into Codex), and openai (its own API key card).
    std::fs::write(
        state_dir.join("omp-limits.json"),
        json!({
            "anthropic": {
                "plan": "max",
                "as_of_ms": now - 5_000,
                "limits": [
                    {"window_minutes": 300, "used_percent": 44.0, "resets_at_ms": reset_own_5h}
                ]
            },
            "openai-codex": {
                "plan": "pro",
                "as_of_ms": now - 5_000,
                "limits": [
                    {"window_minutes": 300, "used_percent": 25.0, "resets_at_ms": reset_own_5h}
                ]
            },
            "openai": {
                "as_of_ms": now - 5_000,
                "limits": [
                    {"window_minutes": 43200, "used_percent": 12.0, "resets_at_ms": reset_own_7d}
                ]
            }
        })
        .to_string(),
    )
    .unwrap();

    let mut snapshot = UsageSnapshot {
        as_of_ms: now,
        claude_accounts: vec![ClaudeAccount {
            email: None,
            source: AccountSource::Coordinator,
            person: None,
            plan: Some("max 5x".into()),
            harnesses: vec!["Claude Code".into()],
            account_key: AccountKey::default(),
            limits: vec![LimitWindow {
                name: "5-hour".into(),
                scope: None,
                used_percent: 84.0,
                window_minutes: Some(300),
                resets_at_ms: Some(reset_coord_5h),
                as_of_ms: Some(now - 10_000),
            }],
        }],
        codex: CodexUsage {
            plan: Some("pro".into()),
            harnesses: vec!["Codex".into()],
            limits: vec![LimitWindow {
                name: "5-hour".into(),
                scope: None,
                used_percent: 20.0,
                window_minutes: Some(300),
                resets_at_ms: Some(reset_own_5h),
                as_of_ms: Some(now - 30_000),
            }],
        },
        ..UsageSnapshot::default()
    };

    merge_local_caches(
        &mut snapshot,
        read_claude_local(None, Some(&claude_dir), now),
        &state_dir,
        AccountSource::Own,
        None,
        &Value::Null,
        now,
    );

    assert_eq!(snapshot.claude_accounts.len(), 2);
    let own = &snapshot.claude_accounts[0];
    assert_eq!(own.source, AccountSource::Own);
    assert_eq!(own.plan.as_deref(), Some("max 20x"));
    assert_eq!(own.harnesses, vec!["Claude Code", "omp"]);
    assert_eq!(
        own.limits
            .iter()
            .find(|l| l.name == "5-hour")
            .unwrap()
            .used_percent,
        44.0
    );
    let coord = &snapshot.claude_accounts[1];
    assert_eq!(coord.source, AccountSource::Coordinator);
    assert_eq!(coord.harnesses, vec!["Claude Code"]);

    assert_eq!(snapshot.codex.harnesses, vec!["Codex", "omp"]);
    assert_eq!(snapshot.codex.limits[0].used_percent, 25.0);

    assert_eq!(snapshot.omp_accounts.len(), 1);
    assert_eq!(snapshot.omp_accounts[0].provider, "openai");
    assert_eq!(snapshot.omp_accounts[0].label, "OpenAI");
    assert_eq!(snapshot.omp_accounts[0].harnesses, vec!["omp"]);
}

#[test]
fn omp_on_coordinator_proxy_routes_to_coordinator_card_not_owner() {
    let now = 1_800_000_000_000_i64;
    let reset_own = now + 7_200_000;
    let reset_coord = now + 10_800_000;
    let dir = tempfile::tempdir().unwrap();
    let claude_dir = dir.path().join("claude");
    let state_dir = dir.path().join("state");
    std::fs::create_dir_all(&claude_dir).unwrap();
    std::fs::create_dir_all(&state_dir).unwrap();

    let reset_own_rfc = chrono::DateTime::from_timestamp_millis(reset_own)
        .unwrap()
        .to_rfc3339();
    std::fs::write(
        claude_dir.join(".claude.json"),
        json!({
            "oauthAccount": {
                "accountUuid": "acct-own-1",
                "organizationType": "claude_max",
                "organizationRateLimitTier": "default_claude_max_20x"
            },
            "cachedUsageUtilization": {
                "accountUuid": "acct-own-1",
                "fetchedAtMs": now - 10_000,
                "utilization": {
                    "five_hour": {"utilization": 22.0, "resets_at": reset_own_rfc}
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    std::fs::write(
        state_dir.join("omp-limits.json"),
        json!({
            "anthropic": {
                "plan": "max",
                "as_of_ms": now - 5_000,
                "limits": [
                    {"window_minutes": 300, "used_percent": 77.0, "resets_at_ms": reset_coord}
                ]
            }
        })
        .to_string(),
    )
    .unwrap();

    let mut snapshot = UsageSnapshot {
        as_of_ms: now,
        ..UsageSnapshot::default()
    };
    merge_local_caches(
        &mut snapshot,
        read_claude_local(None, Some(&claude_dir), now),
        &state_dir,
        AccountSource::Coordinator,
        None,
        &Value::Null,
        now,
    );

    assert_eq!(snapshot.claude_accounts.len(), 2);
    assert_eq!(snapshot.claude_accounts[0].source, AccountSource::Own);
    assert_eq!(snapshot.claude_accounts[0].harnesses, vec!["Claude Code"]);
    assert_eq!(
        snapshot.claude_accounts[1].source,
        AccountSource::Coordinator
    );
    assert_eq!(snapshot.claude_accounts[1].harnesses, vec!["omp"]);
    assert_eq!(snapshot.claude_accounts[1].limits[0].used_percent, 77.0);
}

#[test]
fn second_claude_login_without_limits_stays_separate_from_owner() {
    let now = 1_800_000_000_000_i64;
    let reset_own = now + 7_200_000;
    let agents = json!({
        "agents": [
            {"id": "c1", "provider": "claude", "conversation_key": "k:owner"},
            {"id": "o1", "provider": "omp", "conversation_key": "k:second"}
        ]
    });
    let snapshot = assemble(
        &agents,
        None,
        AgyUsage::default(),
        |key, _| match key {
            "k:owner" => Some(json!({
                "provider": "claude",
                "plan": "max 20x",
                "limits": [
                    {"name": "5-hour", "used_percent": 32.0, "window_minutes": 300, "resets_at_ms": reset_own, "as_of_ms": now - 5_000}
                ],
                "login": {"provider": "claude", "source": "own"}
            })),
            "k:second" => Some(json!({
                "provider": "omp",
                "model": {"id": "claude-opus-4-6", "name": "Claude Opus", "provider": "anthropic"},
                "plan": "max",
                "limits": [],
                "logins": [{"provider": "claude", "source": "own"}]
            })),
            _ => None,
        },
        now,
    );
    assert_eq!(snapshot.claude_accounts.len(), 2);
    assert_eq!(snapshot.claude_accounts[0].source, AccountSource::Own);
    assert_eq!(snapshot.claude_accounts[1].source, AccountSource::Own);

    // Neither having limits still merges when plans are compatible, and equal
    // non-empty plans also merge without reset times.
    let bare_a = AccountReading {
        email: None,
        source: AccountSource::Own,
        person_label: None,
        plan: Some("max 20x".into()),
        harnesses: vec!["Claude Code".into()],
        account_key: AccountKey::default(),
        limits: vec![],
    };
    let bare_b = AccountReading {
        plan: Some("max".into()),
        harnesses: vec!["omp".into()],
        ..bare_a.clone()
    };
    assert!(same_account(&bare_a, &bare_b));
    let limited_same_plan = AccountReading {
        email: None,
        limits: vec![LimitWindow {
            name: "5-hour".into(),
            scope: None,
            used_percent: 10.0,
            window_minutes: Some(300),
            resets_at_ms: Some(reset_own),
            as_of_ms: None,
        }],
        ..bare_a.clone()
    };
    assert!(same_account(&bare_a, &limited_same_plan));
}

#[test]
fn claude_grouping_is_independent_of_agent_order() {
    let now = 1_800_000_000_000_i64;
    let reset_a = now + 7_200_000;
    let reset_b = now + 10_800_000;
    let info_for = |key: &str| match key {
        "k:acct1" => Some(json!({
            "provider": "claude",
            "account_id": "acct-alpha",
            "plan": "max 20x",
            "limits": [
                {"name": "5-hour", "used_percent": 15.0, "window_minutes": 300, "resets_at_ms": reset_a}
            ],
            "login": {"provider": "claude", "source": "own"}
        })),
        "k:acct2" => Some(json!({
            "provider": "claude",
            "account_id": "acct-beta",
            "plan": "max 20x",
            "limits": [
                {"name": "5-hour", "used_percent": 65.0, "window_minutes": 300, "resets_at_ms": reset_b}
            ],
            "login": {"provider": "claude", "source": "own"}
        })),
        "k:unkeyed" => Some(json!({
            "provider": "omp",
            "model": {"id": "claude-opus-4-6", "name": "Claude Opus", "provider": "anthropic"},
            "plan": "max 20x",
            "limits": [],
            "logins": [{"provider": "claude", "source": "own"}]
        })),
        _ => None,
    };
    let forward = assemble(
        &json!({
            "agents": [
                {"id": "a1", "provider": "claude", "conversation_key": "k:acct1", "worker": "c1"},
                {"id": "a2", "provider": "claude", "conversation_key": "k:acct2", "worker": "c2"},
                {"id": "o1", "provider": "omp", "conversation_key": "k:unkeyed"}
            ]
        }),
        None,
        AgyUsage::default(),
        |key, _| info_for(key),
        now,
    );
    let reverse = assemble(
        &json!({
            "agents": [
                {"id": "a2", "provider": "claude", "conversation_key": "k:acct2", "worker": "c2"},
                {"id": "o1", "provider": "omp", "conversation_key": "k:unkeyed"},
                {"id": "a1", "provider": "claude", "conversation_key": "k:acct1", "worker": "c1"}
            ]
        }),
        None,
        AgyUsage::default(),
        |key, _| info_for(key),
        now,
    );

    assert_eq!(forward.claude_accounts.len(), 2);
    assert_eq!(forward.claude_accounts, reverse.claude_accounts);
}

const HOUR: i64 = 3_600_000;
const NOW: i64 = 1_800_000_000_000;

/// agy's weekly and 5-hour windows as `harness_limits` gives them: `(used, resets)`.
fn windows(read: i64, weekly: (f64, Option<i64>), five_hour: (f64, Option<i64>)) -> Value {
    let window = |name: &str, minutes: u64, (used, resets): (f64, Option<i64>)| {
        json!({"name": name, "scope": "Gemini Models", "used_percent": used,
            "window_minutes": minutes, "resets_at_ms": resets, "as_of_ms": read})
    };
    json!([
        window("Weekly", 10080, weekly),
        window("5-hour", 300, five_hour)
    ])
}

/// The Antigravity cards of a page as `(title, percentages)`, `here` being what
/// this computer's agy read and `answer` what `harness_limits` says.
fn agy_cards(here: &Value, answer: &Value, own: bool) -> Vec<(String, Vec<String>)> {
    let mut snapshot = UsageSnapshot {
        as_of_ms: NOW,
        agy: agy_from_limits(parse_limits(here, NOW), vec!["Antigravity".into()]),
        ..UsageSnapshot::default()
    };
    Elsewhere::of(answer, NOW).add_to(&mut snapshot);
    cards_of(&snapshot, own)
}

fn cards_of(snapshot: &UsageSnapshot, own: bool) -> Vec<(String, Vec<String>)> {
    let page = crate::page::build(snapshot, own, NOW);
    let nodes = &page["nodes"];
    let cards = nodes["cards"]["children"].as_array().into_iter().flatten();
    cards
        .map(|key| {
            let card = &nodes[key.as_str().unwrap()];
            let meters = card["children"].as_array().unwrap().iter();
            let meters = meters.map(|key| &nodes[key.as_str().unwrap()]);
            let used = meters.filter(|node| node["kind"] == "meter");
            (
                card["title"].as_str().unwrap().to_owned(),
                used.map(|node| node["text"].as_str().unwrap().to_owned())
                    .collect(),
            )
        })
        .collect()
}

fn card(title: &str, used: [&str; 2]) -> (String, Vec<String>) {
    (title.to_owned(), used.map(str::to_owned).to_vec())
}

fn elsewhere(readings: &[(&str, &Value)]) -> Value {
    let workers = readings.iter();
    let workers = workers.map(|(name, limits)| json!({"id": name, "name": name, "limits": limits}));
    json!({"workers": workers.collect::<Vec<_>>()})
}

#[test]
fn an_antigravity_login_is_told_by_its_email_first() {
    let read = |used| windows(NOW, (used, Some(NOW + 90 * HOUR)), (20.0, Some(NOW + HOUR)));
    let cards = |there: &str| {
        let mut snapshot = UsageSnapshot {
            as_of_ms: NOW,
            agy: agy_from_limits(parse_limits(&read(50.0), NOW), Vec::new()),
            ..UsageSnapshot::default()
        };
        snapshot.agy.email = Some("me@example.com".into());
        let mut answer = elsewhere(&[("attic", &read(75.0))]);
        answer["workers"][0]["email"] = json!(there);
        Elsewhere::of(&answer, NOW).add_to(&mut snapshot);
        let logins = agy::logins(&snapshot).into_iter();
        logins.map(|agy| agy.email.unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(cards("Me@example.com"), ["me@example.com"]);
    // Two whose windows happen to end together.
    assert_eq!(
        cards("work@example.com"),
        ["me@example.com", "work@example.com"]
    );
}

#[test]
fn a_login_on_another_computer_only_is_a_card_but_not_in_this_ones_own_app() {
    let there = windows(NOW, (75.0, Some(NOW + 90 * HOUR)), (20.0, Some(NOW + HOUR)));
    let answer = elsewhere(&[("attic", &there)]);
    assert_eq!(
        agy_cards(&Value::Null, &answer, false),
        [card("Antigravity", ["20%", "75%"])]
    );
    assert!(agy_cards(&Value::Null, &answer, true).is_empty());
}

#[test]
fn one_login_on_two_computers_is_one_card_with_the_higher_reading() {
    let (week, five) = (NOW + 90 * HOUR, NOW + HOUR);
    // Whichever clock is ahead.
    for (here_at, there_at) in [(NOW - 240_000, NOW), (NOW, NOW - 240_000)] {
        let here = windows(here_at, (60.0, Some(week)), (95.0, Some(five)));
        let there = windows(
            there_at,
            (75.0, Some(week + 1_000)),
            (10.0, Some(five - 1_000)),
        );
        let answer = elsewhere(&[("attic", &there)]);
        assert_eq!(
            agy_cards(&here, &answer, false),
            [card("Antigravity", ["95%", "75%"])]
        );
        assert_eq!(
            agy_cards(&here, &answer, true),
            [card("Antigravity", ["95%", "60%"])]
        );
    }
    // Read unused by a clock a little ahead, just before its first use there.
    let begun = windows(
        NOW - 200_000,
        (61.0, Some(week)),
        (5.0, Some(NOW + 5 * HOUR - 200_000)),
    );
    let unused = windows(NOW, (60.0, Some(week)), (0.0, None));
    for (here, there) in [(&begun, &unused), (&unused, &begun)] {
        assert_eq!(
            agy_cards(here, &elsewhere(&[("attic", there)]), false),
            [card("Antigravity", ["5%", "61%"])]
        );
    }
}

#[test]
fn two_logins_are_two_cards_and_name_no_computer() {
    let here = windows(NOW, (60.0, Some(NOW + 90 * HOUR)), (0.0, None));
    let there = windows(NOW, (75.0, Some(NOW + 50 * HOUR)), (20.0, Some(NOW + HOUR)));
    let answer = elsewhere(&[("attic", &there), ("barn", &there)]);
    let theirs = card("Antigravity 2", ["20%", "75%"]);
    assert_eq!(
        agy_cards(&here, &answer, false),
        [card("Antigravity", ["0%", "60%"]), theirs]
    );

    // One login has used nothing while the other's window has run for hours.
    let unused = windows(NOW, (0.0, None), (0.0, None));
    assert_eq!(
        agy_cards(&unused, &elsewhere(&[("attic", &there)]), false).len(),
        2
    );
}

#[test]
fn a_reading_that_fits_no_card_or_two_is_a_card_of_its_own() {
    let (week, five) = (NOW + 90 * HOUR, NOW + HOUR);
    let read = |weekly, five_hour| parse_limits(&windows(NOW, weekly, five_hour), NOW);
    let of = |computer: &str, harness: &str, limits: Vec<LimitWindow>| AgyReading {
        computer: computer.into(),
        harness: harness.into(),
        email: None,
        limits,
    };
    let shown = |agy_elsewhere: Vec<AgyReading>| {
        let snapshot = UsageSnapshot {
            as_of_ms: NOW,
            agy: agy_from_limits(
                read((60.0, Some(week)), (10.0, Some(five))),
                vec!["Antigravity".into()],
            ),
            agy_elsewhere,
            ..UsageSnapshot::default()
        };
        cards_of(&snapshot, false)
    };
    // omp on another computer, its pools named otherwise.
    let mut omp = read((33.0, Some(week)), (44.0, Some(five)));
    omp.iter_mut()
        .for_each(|limit| limit.scope = Some("gemini-pro".into()));
    assert_eq!(
        shown(vec![of("attic", "omp", omp.clone())]),
        [
            card("Antigravity", ["10%", "60%"]),
            card("Antigravity 2", ["44%", "33%"])
        ]
    );
    // That computer's agy is on a card: the same login's.
    let same = read((60.0, Some(week)), (10.0, Some(five)));
    assert_eq!(
        shown(vec![
            of("attic", "Antigravity", same.clone()),
            of("attic", "omp", omp)
        ]),
        [card("Antigravity", ["10%", "60%"])]
    );
    // Its only window is in both logins.
    let weekly = |limits: Vec<LimitWindow>| limits.into_iter().take(1).collect::<Vec<_>>();
    let other = read((60.0, Some(week)), (10.0, Some(five + HOUR)));
    let cards = shown(vec![
        of("attic", "Antigravity", other),
        of("barn", "Antigravity", weekly(same)),
    ]);
    assert_eq!(cards.len(), 3, "{cards:?}");
}

#[test]
fn a_computer_that_read_nothing_yet_is_waited_for_and_no_zero() {
    let answer = elsewhere(&[("attic", &json!([]))]);
    assert!(agy_cards(&Value::Null, &answer, false).is_empty());
    assert!(Elsewhere::of(&answer, NOW).awaited());
    // Away, or too old to say: not there at all.
    assert!(!Elsewhere::of(&elsewhere(&[]), NOW).awaited());
    assert!(agy_cards(&Value::Null, &elsewhere(&[]), false).is_empty());
}

/// A window's name, percent and time.
type Shown = (String, f64, Option<i64>);

/// The cards of a computer signed in to `max 20x` by itself, with `infos` as what
/// its agents say and `sources` as what the proxies heard: whose, plan, and each
/// window with its percent and time.
fn claude_cards(
    infos: &[Value],
    sources: &Value,
    now: i64,
) -> Vec<(AccountSource, Option<String>, Vec<Shown>)> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".claude.json"),
        json!({"oauthAccount": {
            "accountUuid": "acct",
            "organizationType": "claude_max",
            "organizationRateLimitTier": "default_claude_max_20x"
        }})
        .to_string(),
    )
    .unwrap();
    let agents: Vec<Value> = (0..infos.len())
        .map(|at| {
            json!({"id": at.to_string(), "provider": "claude",
                "conversation_key": at.to_string(), "worker": at.to_string()})
        })
        .collect();
    let mut snapshot = assemble(
        &json!({"agents": agents}),
        None,
        AgyUsage::default(),
        |key, _| Some(infos[key.parse::<usize>().unwrap()].clone()),
        now,
    );
    merge_local_caches(
        &mut snapshot,
        read_claude_local(None, Some(dir.path()), now),
        dir.path(),
        AccountSource::Own,
        None,
        sources,
        now,
    );
    (snapshot.claude_accounts.into_iter())
        .map(|account| {
            let limits = account.limits.into_iter();
            let limits = limits.map(|l| (l.name, l.used_percent, l.as_of_ms));
            (account.source, account.plan, limits.collect())
        })
        .collect()
}

#[test]
fn the_proxys_limits_are_the_coordinators_card_over_an_idle_agents_older_reading() {
    let now = 1_800_000_000_000_i64;
    let weekly = |used: f64, at: Value| {
        json!({"name": "weekly", "used_percent": used, "window_minutes": 10080,
            "resets_at_ms": now + 86_400_000, "as_of_ms": at})
    };
    let five_hour = json!({"name": "5-hour", "used_percent": 30.0, "window_minutes": 300,
        "resets_at_ms": now + 3_600_000, "as_of_ms": now});
    let agent = |limits: Value| {
        json!({"plan": "max 20x", "limits": limits,
            "login": {"provider": "claude", "source": "coordinator"}})
    };
    let sources = json!({"own": {"present": true}, "coordinator": {
        "present": true, "limits": [five_hour, weekly(42.0, json!(now))]}});
    let both = vec![
        ("5-hour".to_owned(), 30.0, Some(now)),
        ("weekly".to_owned(), 42.0, Some(now)),
    ];
    let max = Some("max 20x".to_owned());
    // One that says nothing, and two whose readings are undated.
    let infos = [
        agent(json!([])),
        agent(json!([weekly(1.0, Value::Null)])),
        agent(json!([weekly(10.0, Value::Null)])),
    ];
    let mut cards = claude_cards(&infos, &sources, now);
    cards[0].2.sort_by_key(|limit| limit.0.clone());
    assert_eq!(
        cards,
        [(AccountSource::Coordinator, max.clone(), both.clone())]
    );
    // With no agent open the login's limits are known all the same.
    let cards = claude_cards(&[], &sources, now);
    assert_eq!(cards, [(AccountSource::Coordinator, None, both)]);
}

#[test]
fn a_login_nobody_uses_has_no_card_and_one_in_use_has_its_proxys_limits() {
    let now = 1_800_000_000_000_i64;
    assert_eq!(claude_cards(&[], &Value::Null, now), []);
    let max = Some("max 20x".to_owned());
    // In use, with nothing read yet: a card, which says that.
    let own = json!({"plan": "max 20x", "limits": [],
        "login": {"provider": "claude", "source": "own"}});
    let cards = claude_cards(&[own], &Value::Null, now);
    assert_eq!(cards, [(AccountSource::Own, max.clone(), vec![])]);
    // Only a sandbox uses it: its proxy heard the limits. A window that reset is gone.
    let sources = json!({"own": {"limits": [
        {"name": "5-hour", "used_percent": 90.0, "window_minutes": 300, "resets_at_ms": now - 1, "as_of_ms": now},
        {"name": "weekly", "used_percent": 7.0, "window_minutes": 10080, "resets_at_ms": now + 1, "as_of_ms": now},
    ]}});
    let cards = claude_cards(&[], &sources, now);
    let weekly = vec![("weekly".to_owned(), 7.0, Some(now))];
    assert_eq!(cards, [(AccountSource::Own, max, weekly)]);
    // One synced from another computer isn't this one's.
    let mut synced = sources;
    synced["own"]["synced"] = json!("follower");
    assert_eq!(claude_cards(&[], &synced, now), []);
}

#[test]
fn one_subscription_is_one_card_whoevers_login_it_was_read_as() {
    let now = 1_800_000_000_000_i64;
    let window = |name: &str, minutes: u64, used: f64, resets: i64| {
        json!({"name": name, "used_percent": used, "window_minutes": minutes,
            "resets_at_ms": now + resets, "as_of_ms": now})
    };
    let mark = vendetta_protocol::relayed::account_mark;
    let own = json!({"plan": "max 20x", "limits": [window("5-hour", 300, 12.0, HOUR)],
        "login": {"provider": "claude", "source": "own"}});
    let heard = |account: Option<&str>, resets: i64| {
        json!({"coordinator": {"account": account.map(mark),
            "limits": [window("weekly", 10080, 42.0, 9 * HOUR), window("5-hour", 300, 30.0, resets)]}})
    };
    let cards = |infos: &[Value], sources: &Value| {
        let cards = claude_cards(infos, sources, now).into_iter();
        let cards = cards.map(|(_, plan, mut limits)| {
            limits.sort_by(|a, b| a.0.cmp(&b.0));
            (plan, limits.iter().map(|limit| limit.1).collect::<Vec<_>>())
        });
        cards.collect::<Vec<_>>()
    };
    let infos = std::slice::from_ref(&own);
    let max = Some("max 20x".to_owned());
    // The same account; its windows' ends tell where it isn't named.
    for sources in [heard(Some("acct"), HOUR), heard(None, HOUR)] {
        let shown = cards(infos, &sources);
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].0, max);
        assert_eq!(shown[0].1.len(), 2);
    }
    // Nobody uses this computer's own, but it is the coordinator's: its plan is known.
    let shown = cards(&[], &heard(Some("acct"), HOUR));
    assert_eq!(shown, [(max.clone(), vec![30.0, 42.0])]);
    // Nothing read of one of them yet, and no account named.
    let mut bare = own.clone();
    bare["limits"] = json!([]);
    assert_eq!(
        cards(&[bare], &heard(None, HOUR)),
        [(max.clone(), vec![30.0, 42.0])]
    );
    // Two accounts are two, even with windows that end together.
    for sources in [heard(Some("other"), HOUR), heard(None, 2 * HOUR)] {
        let shown = cards(infos, &sources);
        assert_eq!(shown, [(max.clone(), vec![12.0]), (None, vec![30.0, 42.0])]);
    }
}
