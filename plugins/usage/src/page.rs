//! Builds the Usage plugin UI page (`usage`) and its throttled `nav` contribution:
//! one card per login with its windows as meters, a Refresh button, and the
//! "As of" timestamp.

use crate::collect::agy_logins;
use crate::format;
use crate::model::{AgyUsage, ClaudeAccount, CodexUsage, LimitWindow, OmpAccount, UsageSnapshot};
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

pub const PAGE: &str = "usage";
/// What this computer's own app reads in its place (`ui_page`): without the
/// Antigravity of the other computers.
pub const OWN: &str = "usage-own";
const MAX_KEY: usize = 200;
const WARN_PCT: f64 = 80.0;
const ALARM_PCT: f64 = 95.0;

fn node_key(prefix: &str, name: &str) -> String {
    let key = format!("{prefix}:{name}");
    if key.len() <= MAX_KEY && !key.chars().any(char::is_control) {
        return key;
    }
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in name.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{prefix}#{hash:016x}")
}

fn limit_tone(used_percent: f64) -> Option<&'static str> {
    if used_percent >= ALARM_PCT {
        Some("alarm")
    } else if used_percent >= WARN_PCT {
        Some("ask")
    } else {
        None
    }
}

fn with_tone(mut node: Value, tone: Option<&str>) -> Value {
    if let Some(tone) = tone {
        node["tone"] = json!(tone);
    }
    node
}

fn limit_label(limit: &LimitWindow, prefix: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(p) = prefix.filter(|p| !p.is_empty()) {
        parts.push(p.to_owned());
    }
    parts.push(format::plan_name(&limit.name));
    if let Some(scope) = &limit.scope
        && !parts.iter().any(|p| p == scope)
    {
        parts.push(scope.clone());
    }
    parts.join(" · ")
}

/// A reading older than this says when it was read.
const FRESH_MS: i64 = 2 * 60_000;

/// When the window resets, and an old reading's time.
fn limit_caption(limit: &LimitWindow, now_ms: i64) -> Option<String> {
    let resets = limit.resets_at_ms.map(|resets| {
        let label = format::resets_in(resets, now_ms);
        let clock = format::clock(resets, now_ms);
        if !clock.is_empty() && resets > now_ms {
            format!("{label} ({clock})")
        } else {
            label
        }
    });
    // The moment rather than "3m ago", which would be a new page each minute.
    let read = match limit.as_of_ms {
        Some(at) if now_ms - at <= FRESH_MS => None,
        Some(at) => Some(format!("as of {}", format::clock(at, now_ms))),
        None => Some("age unknown".to_owned()),
    };
    let parts: Vec<String> = resets.into_iter().chain(read).collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn meter(title: &str, used_percent: f64, caption: Option<String>, tone: Option<&str>) -> Value {
    let mut node = json!({
        "kind": "meter",
        "title": title,
        "value": format::round3(used_percent / 100.0),
        "text": format::percent(used_percent),
    });
    if let Some(caption) = caption {
        node["caption"] = json!(caption);
    }
    with_tone(node, tone)
}

fn login_icon_provider(provider: &str) -> &'static str {
    match provider.trim().to_ascii_lowercase().as_str() {
        "claude" | "anthropic" => "claude",
        "agy" | "google-antigravity" => "agy",
        "codex" | "openai" | "openai-codex" => "codex",
        "opencode" => "opencode",
        _ => "omp",
    }
}

fn harnesses_caption(title: &str, harnesses: &[String]) -> Option<String> {
    if harnesses.is_empty() {
        return None;
    }
    if harnesses.len() == 1 {
        let single = harnesses[0].trim();
        let prefix = title.split(" · ").next().unwrap_or(title).trim();
        if prefix.eq_ignore_ascii_case(single) {
            return None;
        }
    }
    Some(harnesses.join(", "))
}

fn card(
    nodes: &mut Map<String, Value>,
    key: String,
    provider: &str,
    title: String,
    harnesses_key: String,
    harnesses: &[String],
    mut children: Vec<String>,
) -> String {
    let mut card_children = Vec::new();
    if let Some(caption) = harnesses_caption(&title, harnesses) {
        nodes.insert(
            harnesses_key.clone(),
            json!({
                "kind": "text",
                "style": "caption",
                "tone": "muted",
                "text": caption,
            }),
        );
        card_children.push(harnesses_key);
    }
    if children.is_empty() {
        let empty_key = format!("{key}:empty");
        nodes.insert(
            empty_key.clone(),
            json!({
                "kind": "text",
                "style": "caption",
                "tone": "muted",
                "text": "Not known yet: they come with the next answer",
            }),
        );
        card_children.push(empty_key);
    } else {
        card_children.append(&mut children);
    }
    nodes.insert(
        key.clone(),
        json!({
            "kind": "section",
            "style": "card",
            "provider": provider,
            "title": title,
            "children": card_children,
        }),
    );
    key
}

fn sort_limits(limits: &mut [LimitWindow]) {
    limits.sort_by_key(|l| {
        (
            l.scope.is_some(),
            l.window_minutes.unwrap_or(u64::MAX),
            l.name.clone(),
        )
    });
}

fn build_claude_cards(
    nodes: &mut Map<String, Value>,
    accounts: &[ClaudeAccount],
    now_ms: i64,
    cards: &mut Vec<String>,
) {
    for (idx, account) in accounts.iter().enumerate() {
        let mut limits = account.limits.clone();
        sort_limits(&mut limits);
        let title = match account.plan.as_deref() {
            Some(plan) => format!("Claude · {} · {}", account.label, format::plan_name(plan)),
            None => format!("Claude · {}", account.label),
        };
        let mut children = Vec::with_capacity(limits.len());
        for (l_idx, limit) in limits.iter().enumerate() {
            let m_key = format!("m:claude:{idx}:{l_idx}");
            nodes.insert(
                m_key.clone(),
                meter(
                    &limit_label(limit, None),
                    limit.used_percent,
                    limit_caption(limit, now_ms),
                    limit_tone(limit.used_percent),
                ),
            );
            children.push(m_key);
        }
        cards.push(card(
            nodes,
            node_key("card:claude", &account.id),
            "claude",
            title,
            format!("h:claude:{idx}"),
            &account.harnesses,
            children,
        ));
    }
}

fn build_agy_card(
    nodes: &mut Map<String, Value>,
    login: usize,
    title: String,
    agy: &AgyUsage,
    now_ms: i64,
    cards: &mut Vec<String>,
) {
    let of = match login {
        0 => String::new(),
        login => format!(":login{login}"),
    };
    let mut children = Vec::new();
    for (t_idx, tier) in agy.tiers.iter().enumerate() {
        let mut limits = tier.limits.clone();
        limits.sort_by_key(|l| (l.window_minutes.unwrap_or(u64::MAX), l.name.clone()));
        for (l_idx, limit) in limits.iter().enumerate() {
            let m_key = format!("m:agy{of}:{t_idx}:{l_idx}");
            nodes.insert(
                m_key.clone(),
                meter(
                    &limit_label(limit, Some(&tier.name)),
                    limit.used_percent,
                    limit_caption(limit, now_ms),
                    limit_tone(limit.used_percent),
                ),
            );
            children.push(m_key);
        }
    }
    if children.is_empty() {
        return;
    }
    cards.push(card(
        nodes,
        format!("card:agy{of}"),
        "agy",
        title,
        format!("h:agy{of}"),
        &agy.harnesses,
        children,
    ));
}

/// One card a login, named by its computers when there are several.
fn build_agy_cards(
    nodes: &mut Map<String, Value>,
    snapshot: &UsageSnapshot,
    own: bool,
    now_ms: i64,
    cards: &mut Vec<String>,
) {
    if own || snapshot.agy_elsewhere.is_empty() {
        build_agy_card(nodes, 0, "Antigravity".into(), &snapshot.agy, now_ms, cards);
        return;
    }
    let logins = agy_logins(snapshot);
    let several = logins.len() > 1;
    for (login, (computers, agy)) in logins.iter().enumerate() {
        // One whose name isn't known yet goes unnamed.
        let named = computers.iter().filter(|name| !name.is_empty());
        let named: Vec<&str> = named.map(String::as_str).collect();
        let title = match several && !named.is_empty() {
            true => format!("Antigravity · {}", named.join(", ")),
            false => "Antigravity".to_owned(),
        };
        build_agy_card(nodes, login, title, agy, now_ms, cards);
    }
}

fn build_codex_card(
    nodes: &mut Map<String, Value>,
    codex: &CodexUsage,
    now_ms: i64,
    cards: &mut Vec<String>,
) {
    if codex.limits.is_empty() && codex.plan.is_none() {
        return;
    }
    let mut limits = codex.limits.clone();
    sort_limits(&mut limits);
    let title = match codex.plan.as_deref() {
        Some(plan) => format!("Codex · {}", format::plan_name(plan)),
        None => "Codex".into(),
    };
    let mut children = Vec::with_capacity(limits.len());
    for (l_idx, limit) in limits.iter().enumerate() {
        let m_key = format!("m:codex:{l_idx}");
        nodes.insert(
            m_key.clone(),
            meter(
                &limit_label(limit, None),
                limit.used_percent,
                limit_caption(limit, now_ms),
                limit_tone(limit.used_percent),
            ),
        );
        children.push(m_key);
    }
    cards.push(card(
        nodes,
        "card:codex".into(),
        "codex",
        title,
        "h:codex".into(),
        &codex.harnesses,
        children,
    ));
}

fn build_omp_cards(
    nodes: &mut Map<String, Value>,
    accounts: &[OmpAccount],
    now_ms: i64,
    cards: &mut Vec<String>,
) {
    let default_harnesses = vec!["omp".to_owned()];
    for (idx, account) in accounts.iter().enumerate() {
        let mut limits = account.limits.clone();
        sort_limits(&mut limits);
        let title = match account.plan.as_deref() {
            Some(plan) => format!("{} · {}", account.label, format::plan_name(plan)),
            None => account.label.clone(),
        };
        let mut children = Vec::with_capacity(limits.len());
        for (l_idx, limit) in limits.iter().enumerate() {
            let m_key = format!("m:omp:{idx}:{l_idx}");
            nodes.insert(
                m_key.clone(),
                meter(
                    &limit_label(limit, None),
                    limit.used_percent,
                    limit_caption(limit, now_ms),
                    limit_tone(limit.used_percent),
                ),
            );
            children.push(m_key);
        }
        let harnesses = if account.harnesses.is_empty() {
            &default_harnesses
        } else {
            &account.harnesses
        };
        cards.push(card(
            nodes,
            node_key("card:omp", &account.provider),
            login_icon_provider(&account.provider),
            title,
            format!("h:omp:{idx}"),
            harnesses,
            children,
        ));
    }
}

/// Builds the full `ui_set_page` payload for `usage`, or for this computer's
/// `own` app.
pub fn build(snapshot: &UsageSnapshot, own: bool, now_ms: i64) -> Value {
    let mut nodes = Map::new();
    let as_of = format::clock(snapshot.as_of_ms.max(now_ms), now_ms);
    let subtitle = if as_of.is_empty() {
        "As of just now".to_owned()
    } else {
        format!("As of {as_of}")
    };

    nodes.insert(
        "refresh".into(),
        json!({
            "kind": "button",
            "label": "Refresh",
            "style": "secondary",
            "on": {"action": "refresh"}
        }),
    );
    nodes.insert(
        "head".into(),
        json!({
            "kind": "header",
            "title": "Usage",
            "subtitle": subtitle,
            "trailing": ["refresh"]
        }),
    );

    let mut cards = Vec::new();
    build_claude_cards(&mut nodes, &snapshot.claude_accounts, now_ms, &mut cards);
    build_agy_cards(&mut nodes, snapshot, own, now_ms, &mut cards);
    build_codex_card(&mut nodes, &snapshot.codex, now_ms, &mut cards);
    build_omp_cards(&mut nodes, &snapshot.omp_accounts, now_ms, &mut cards);

    let body_key = if cards.is_empty() {
        nodes.insert(
            "empty".into(),
            json!({
                "kind": "empty",
                "title": "No usage recorded yet",
                "text": "Claude, Antigravity, Codex, and omp limits appear here once a session or local cache reports them."
            }),
        );
        "empty".to_owned()
    } else {
        nodes.insert(
            "cards".into(),
            json!({
                "kind": "grid",
                "min_width": 34,
                "children": cards
            }),
        );
        "cards".to_owned()
    };

    nodes.insert(
        "top".into(),
        json!({
            "kind": "stack",
            "axis": "column",
            "children": ["head", body_key]
        }),
    );

    json!({
        "page": if own { OWN } else { PAGE },
        "title": "Usage",
        "root": "top",
        "nodes": nodes
    })
}

/// The highest of this computer's page: its own app shows the same figure.
fn peak_limit(snapshot: &UsageSnapshot) -> Option<f64> {
    snapshot
        .claude_accounts
        .iter()
        .flat_map(|a| &a.limits)
        .chain(snapshot.agy.tiers.iter().flat_map(|t| &t.limits))
        .chain(snapshot.codex.limits.iter())
        .chain(snapshot.omp_accounts.iter().flat_map(|a| &a.limits))
        .map(|l| l.used_percent)
        .filter(|v| v.is_finite())
        .max_by(f64::total_cmp)
}

fn contribution(peak: Option<f64>, tone: Option<&str>) -> Value {
    let mut entry = json!({
        "id": PAGE,
        "slot": "nav",
        "label": "Usage",
        "icon": {"symbol": "chart"},
        "order": 45,
        "on": {"page": PAGE},
    });
    if let Some(pct) = peak {
        entry["status"] = with_tone(json!({"text": format::percent(pct)}), tone);
    }
    entry
}

/// Throttled nav contribution so minor fluctuations do not resend contributions to every client.
#[derive(Default)]
pub struct Nav {
    shown: Option<(Option<f64>, Option<&'static str>, Instant)>,
}

impl Nav {
    const STEP: f64 = 5.0;
    const GAP: Duration = Duration::from_secs(10);
    const HOLD: Duration = Duration::from_secs(60);

    pub fn next(&mut self, snapshot: &UsageSnapshot, now: Instant) -> Option<Value> {
        let peak = peak_limit(snapshot);
        let tone = peak.and_then(limit_tone);
        let publish = match self.shown {
            None => true,
            Some((prev_peak, prev_tone, at)) => {
                prev_tone != tone
                    || prev_peak.is_none() != peak.is_none()
                    || match (prev_peak, peak) {
                        (Some(a), Some(b)) => {
                            let diff = (a - b).abs();
                            diff >= Self::STEP
                                || (diff >= 0.5 && now.duration_since(at) >= Self::HOLD)
                        }
                        _ => false,
                    }
            }
        };
        if !publish {
            return None;
        }
        if let Some((_, prev_tone, at)) = self.shown
            && prev_tone == tone
            && now.duration_since(at) < Self::GAP
        {
            return None;
        }
        self.shown = Some((peak, tone, now));
        Some(contribution(peak, tone))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::{AccountSource, AgyTier, SourceState};
    use std::path::PathBuf;

    pub fn sample_snapshot() -> UsageSnapshot {
        let now = 1_800_000_000_000_i64;
        UsageSnapshot {
            as_of_ms: now,
            claude_accounts: vec![
                ClaudeAccount {
                    id: "own:owner:1".into(),
                    label: "Owner".into(),
                    source: AccountSource::Own,
                    plan: Some("max 20x".into()),
                    harnesses: vec!["Claude Code".into(), "omp".into()],
                    account_key: Default::default(),
                    limits: vec![
                        LimitWindow {
                            name: "5-hour".into(),
                            scope: None,
                            used_percent: 42.0,
                            window_minutes: Some(300),
                            resets_at_ms: Some(now + (2 * 60 + 14) * 60_000),
                            as_of_ms: Some(now - 120_000),
                        },
                        LimitWindow {
                            name: "weekly".into(),
                            scope: None,
                            used_percent: 68.0,
                            window_minutes: Some(10080),
                            resets_at_ms: Some(now + 3 * 24 * 3_600_000),
                            as_of_ms: Some(now - 120_000),
                        },
                        LimitWindow {
                            name: "weekly".into(),
                            scope: Some("Opus".into()),
                            used_percent: 31.0,
                            window_minutes: Some(10080),
                            resets_at_ms: Some(now + 3 * 24 * 3_600_000),
                            as_of_ms: Some(now - 120_000),
                        },
                    ],
                },
                ClaudeAccount {
                    id: "coordinator:coordinator:1".into(),
                    label: "Coordinator".into(),
                    source: AccountSource::Coordinator,
                    plan: Some("max 5x".into()),
                    harnesses: vec!["Claude Code".into()],
                    account_key: Default::default(),
                    limits: vec![
                        LimitWindow {
                            name: "5-hour".into(),
                            scope: None,
                            used_percent: 84.0,
                            window_minutes: Some(300),
                            resets_at_ms: Some(now + 45 * 60_000),
                            as_of_ms: Some(now - 60_000),
                        },
                        LimitWindow {
                            name: "weekly".into(),
                            scope: None,
                            used_percent: 51.0,
                            window_minutes: Some(10080),
                            resets_at_ms: Some(now + 5 * 24 * 3_600_000),
                            as_of_ms: Some(now - 60_000),
                        },
                    ],
                },
            ],
            computer: "desk".into(),
            agy_elsewhere: Vec::new(),
            agy: AgyUsage {
                state: SourceState::Ready,
                as_of_ms: Some(now - 60_000),
                note: None,
                harnesses: vec!["Antigravity".into()],
                tiers: vec![
                    AgyTier {
                        name: "Gemini Models".into(),
                        models: None,
                        limits: vec![
                            LimitWindow {
                                name: "5-hour".into(),
                                scope: Some("Gemini Models".into()),
                                used_percent: 14.0,
                                window_minutes: Some(300),
                                resets_at_ms: Some(now + 4 * 3_600_000),
                                as_of_ms: Some(now - 60_000),
                            },
                            LimitWindow {
                                name: "weekly".into(),
                                scope: Some("Gemini Models".into()),
                                used_percent: 29.0,
                                window_minutes: Some(10080),
                                resets_at_ms: Some(now + 6 * 24 * 3_600_000),
                                as_of_ms: Some(now - 60_000),
                            },
                        ],
                    },
                    AgyTier {
                        name: "Claude and GPT models".into(),
                        models: None,
                        limits: vec![
                            LimitWindow {
                                name: "5-hour".into(),
                                scope: Some("Claude and GPT models".into()),
                                used_percent: 6.0,
                                window_minutes: Some(300),
                                resets_at_ms: Some(now + 4 * 3_600_000),
                                as_of_ms: Some(now - 60_000),
                            },
                            LimitWindow {
                                name: "weekly".into(),
                                scope: Some("Claude and GPT models".into()),
                                used_percent: 18.0,
                                window_minutes: Some(10080),
                                resets_at_ms: Some(now + 6 * 24 * 3_600_000),
                                as_of_ms: Some(now - 60_000),
                            },
                        ],
                    },
                ],
            },
            codex: CodexUsage {
                plan: Some("pro".into()),
                harnesses: vec!["Codex".into()],
                limits: vec![
                    LimitWindow {
                        name: "5-hour".into(),
                        scope: None,
                        used_percent: 22.0,
                        window_minutes: Some(300),
                        resets_at_ms: Some(now + 3 * 3_600_000),
                        as_of_ms: Some(now - 240_000),
                    },
                    LimitWindow {
                        name: "weekly".into(),
                        scope: None,
                        used_percent: 38.0,
                        window_minutes: Some(10080),
                        resets_at_ms: Some(now + 4 * 24 * 3_600_000),
                        as_of_ms: Some(now - 240_000),
                    },
                ],
            },
            omp_accounts: vec![OmpAccount {
                provider: "openai".into(),
                label: "OpenAI".into(),
                plan: None,
                as_of_ms: Some(now - 180_000),
                source: None,
                account_key: Default::default(),
                harnesses: vec!["omp".into()],
                limits: vec![LimitWindow {
                    name: "monthly".into(),
                    scope: None,
                    used_percent: 19.0,
                    window_minutes: Some(43200),
                    resets_at_ms: Some(now + 12 * 24 * 3_600_000),
                    as_of_ms: Some(now - 180_000),
                }],
            }],
        }
    }

    #[test]
    fn builds_one_card_per_login_without_removed_sections() {
        let snap = sample_snapshot();
        let page = build(&snap, false, snap.as_of_ms);
        assert_eq!(page["page"], "usage");
        assert_eq!(page["title"], "Usage");
        let nodes = page["nodes"].as_object().unwrap();

        assert!(nodes.contains_key("head"));
        assert!(nodes["head"]["search"].is_null());
        assert!(!nodes.contains_key("filters"));
        assert!(!nodes.contains_key("notices"));
        assert!(!nodes.contains_key("sec:shares"));
        assert!(!nodes.contains_key("sec:consumers"));

        assert_eq!(nodes["cards"]["kind"], "grid");
        assert_eq!(
            nodes["cards"]["children"],
            json!([
                "card:claude:own:owner:1",
                "card:claude:coordinator:coordinator:1",
                "card:agy",
                "card:codex",
                "card:omp:openai",
            ])
        );
        assert_eq!(nodes["card:claude:own:owner:1"]["style"], "card");
        assert_eq!(nodes["card:claude:own:owner:1"]["provider"], "claude");
        assert_eq!(
            nodes["card:claude:own:owner:1"]["title"],
            "Claude · Owner · Max 20x"
        );
        assert_eq!(nodes["h:claude:0"]["text"], "Claude Code, omp");
        assert_eq!(
            nodes["card:claude:coordinator:coordinator:1"]["title"],
            "Claude · Coordinator · Max 5x"
        );
        assert_eq!(nodes["h:claude:1"]["text"], "Claude Code");
        assert!(nodes["card:claude:coordinator:coordinator:1"]["tone"].is_null());
        assert_eq!(nodes["m:claude:1:0"]["tone"], "ask");
        assert_eq!(nodes["card:agy"]["provider"], "agy");
        assert!(!nodes.contains_key("h:agy"));
        assert_eq!(nodes["card:codex"]["provider"], "codex");
        assert!(!nodes.contains_key("h:codex"));
        assert_eq!(nodes["card:codex"]["title"], "Codex · Pro");
        assert_eq!(nodes["card:omp:openai"]["provider"], "codex");
        assert_eq!(nodes["card:omp:openai"]["title"], "OpenAI");
        assert_eq!(nodes["h:omp:0"]["text"], "omp");

        let mut shared_codex = snap.clone();
        shared_codex.codex.harnesses = vec!["Codex".into(), "omp".into()];
        let shared_page = build(&shared_codex, false, shared_codex.as_of_ms);
        assert_eq!(shared_page["nodes"]["h:codex"]["text"], "Codex, omp");
    }

    #[test]
    fn an_old_reading_says_when_it_was_read_and_an_empty_card_why() {
        let mut snap = sample_snapshot();
        let now = snap.as_of_ms;
        let limits = &mut snap.claude_accounts[0].limits;
        limits[1].as_of_ms = Some(now - 3 * 3_600_000);
        limits[2].as_of_ms = None;
        snap.claude_accounts[1].limits.clear();
        let nodes = build(&snap, false, now)["nodes"].clone();
        let caption = |key: &str| nodes[key]["caption"].as_str().unwrap().to_owned();
        assert_eq!(caption("m:claude:0:0"), "resets in 2h 14m (10:14)");
        assert_eq!(
            caption("m:claude:0:1"),
            "resets in 3d (18 Jan 08:00) · as of 05:00"
        );
        assert_eq!(
            caption("m:claude:0:2"),
            "resets in 3d (18 Jan 08:00) · age unknown"
        );
        assert_eq!(
            nodes["card:claude:coordinator:coordinator:1:empty"]["text"],
            "Not known yet: they come with the next answer"
        );
    }

    #[test]
    fn nav_throttles_small_changes_and_fires_on_tone_or_step() {
        let mut nav = Nav::default();
        let mut snap = sample_snapshot();
        let t0 = Instant::now();
        let first = nav.next(&snap, t0).expect("initial nav publishes");
        assert_eq!(first["status"]["text"], "84%");
        assert_eq!(first["status"]["tone"], "ask");

        // 1% change within 2s is throttled.
        snap.claude_accounts[1].limits[0].used_percent = 85.0;
        assert!(nav.next(&snap, t0 + Duration::from_secs(2)).is_none());

        // Crossing 95% switches tone to alarm immediately.
        snap.claude_accounts[1].limits[0].used_percent = 96.0;
        let alarm = nav
            .next(&snap, t0 + Duration::from_secs(3))
            .expect("tone change publishes");
        assert_eq!(alarm["status"]["text"], "96%");
        assert_eq!(alarm["status"]["tone"], "alarm");
    }

    #[test]
    fn usage_fixtures_match_current_builder() {
        let snap = sample_snapshot();
        let page = build(&snap, false, snap.as_of_ms);
        let empty = build(
            &UsageSnapshot {
                as_of_ms: snap.as_of_ms,
                ..UsageSnapshot::default()
            },
            false,
            snap.as_of_ms,
        );
        let mut nav = Nav::default();
        let nav_entry = nav.next(&snap, Instant::now()).unwrap();

        let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../tests/fixtures");
        let pairs = [
            ("usage-page.json", page),
            ("usage-page-empty.json", empty),
            ("usage-nav.json", nav_entry),
        ];
        let write = std::env::var("VENDETTA_WRITE_FIXTURES").is_ok();
        for (name, value) in pairs {
            let path = dir.join(name);
            let formatted = format!("{}\n", serde_json::to_string_pretty(&value).unwrap());
            if write {
                std::fs::write(&path, &formatted).unwrap();
            } else {
                let existing = std::fs::read_to_string(&path).unwrap_or_else(|_| {
                    panic!(
                        "{name} missing: run VENDETTA_WRITE_FIXTURES=1 cargo test -p vendetta-usage"
                    )
                });
                let existing_val: Value = serde_json::from_str(&existing).unwrap();
                assert_eq!(
                    existing_val, value,
                    "{name} is stale: run VENDETTA_WRITE_FIXTURES=1 cargo test -p vendetta-usage"
                );
            }
        }
    }
}
