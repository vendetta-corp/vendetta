//! What a Codex rollout says of its conversation's model, context, usage,
//! and plan limits, as the worker reads it.

use super::support::*;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use vendetta_harness::usage::{ContextUse, Credits, Info, Model, Session};

const CODEX_ID: &str = "01a0856c-bfb2-7e93-bb7b-edcb7077de70";

/// Records as one compact JSON line each, the way Codex writes them.
fn lines(records: &[Value]) -> String {
    records.iter().map(|record| format!("{record}\n")).collect()
}

fn append(path: &Path, records: &[Value]) {
    fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(lines(records).as_bytes())
        .unwrap();
}

/// A Codex rollout of one exact conversation and its records so far.
fn codex_rollout(dir: &Path, records: &[Value]) -> PathBuf {
    let folder = dir.join("sessions/2026/10/30");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("rollout-2026-10-30T01-00-00-{CODEX_ID}.jsonl"));
    let header = json!({"timestamp":"2026-10-30T01:00:00.000Z","type":"session_meta",
        "payload":{"id":CODEX_ID,"cwd":dir,"model_provider":"openai"}});
    let mut all = vec![header];
    all.extend_from_slice(records);
    fs::write(&path, lines(&all)).unwrap();
    path
}

fn token_count(total: Value, last: Value, limits: Value) -> Value {
    json!({"timestamp":"2026-10-30T01:00:05.000Z","type":"event_msg","payload":{"type":"token_count",
        "info":{"total_token_usage":total,"last_token_usage":last,"model_context_window":258400},
        "rate_limits":limits}})
}

fn codex_usage(input: u64, cached: u64, written: u64, output: u64, reasoning: u64) -> Value {
    json!({"input_tokens":input,"cached_input_tokens":cached,"cache_write_input_tokens":written,
        "output_tokens":output,"reasoning_output_tokens":reasoning,"total_tokens":input + output})
}

/// What the harness reads of conversation `session_id`, and the transcript.
fn read(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
) -> anyhow::Result<(Info, Option<PathBuf>)> {
    assert_eq!(provider, "codex");
    let usage = usage(session_id, hint)?;
    Ok((usage.info, usage.path))
}

both! {
    fn codex_reads_turn_settings_lifetime_totals_and_newest_limits() {
    let dir = tempdir();
    let reset = (chrono::Utc::now() + chrono::Duration::days(1)).timestamp();
    let first = codex_usage(1000, 800, 0, 100, 40);
    let path = codex_rollout(
        dir.path(),
        &[
            json!({"timestamp":"2026-10-30T01:00:01.000Z","type":"turn_context","payload":{
            "model":"gpt-6-astra","effort":"xhigh","summary":"detailed",
            "collaboration_mode":{"mode":"plan","settings":{}}}}),
            token_count(
                first.clone(),
                first.clone(),
                json!({"limit_id":"codex","limit_name":null,
            "primary":{"used_percent":12.5,"window_minutes":300,"resets_at":reset},
            "secondary":{"used_percent":40.0,"window_minutes":10080,"resets_at":1},
            "credits":{"has_credits":true,"unlimited":false,"balance":"5.2"},"plan_type":"pro"}),
            ),
            // A repeated report is not another response.
            token_count(first.clone(), first, Value::Null),
            token_count(
                codex_usage(3000, 2500, 100, 300, 90),
                codex_usage(2000, 1700, 100, 200, 50),
                Value::Null,
            ),
            json!({"timestamp":"2026-10-30T01:00:06.000Z","type":"event_msg","payload":{"type":"token_count",
            "info":null,"rate_limits":{"limit_id":"codex_bengalfox","limit_name":"GPT-5.3-Codex-Spark",
            "primary":{"used_percent":3.0,"window_minutes":10080,"resets_at":reset},
            "secondary":null,"credits":null,"plan_type":"pro"}}}),
        ],
    );
    let (info, _) = read("codex", CODEX_ID, Some(&path)).unwrap();
    assert_eq!(
        info.model,
        Some(Model {
            id: "gpt-6-astra".into(),
            name: "gpt-6-astra".into(),
            provider: Some("openai".into()),
            provider_name: Some("OpenAI".into()),
            effort: Some("xhigh".into()),
            detail: Some("detailed reasoning summaries, plan mode".into()),
        })
    );
    // Codex leaves reasoning out of the context it shows.
    assert_eq!(
        info.context,
        Some(ContextUse {
            used: 2150,
            window: Some(258400)
        })
    );
    assert_eq!(
        info.session,
        Some(Session {
            input: 400,
            output: 300,
            cache_read: 2500,
            cache_write: 100,
            reasoning: Some(90),
            cost_usd: None,
            responses: 2
        })
    );
    let limits: Vec<_> = info
        .limits
        .iter()
        .map(|limit| {
            (
                limit.name.as_str(),
                limit.scope.as_deref(),
                limit.used_percent,
                limit.resets_at_ms,
            )
        })
        .collect();
    assert_eq!(
        limits,
        [
            ("5-hour", None, 12.5, Some(reset * 1000)),
            (
                "weekly",
                Some("GPT-5.3-Codex-Spark"),
                3.0,
                Some(reset * 1000)
            )
        ]
    );
    assert_eq!(info.plan.as_deref(), Some("pro"));
    assert_eq!(
        info.credits,
        Some(Credits {
            balance: Some("5.2".into()),
            unlimited: false
        })
    );
    assert_eq!(info.as_of_ms, Some(1793322005000));

    // A resumed process counts from zero again; the earlier lifetime stays counted.
    let resumed = codex_usage(500, 0, 0, 50, 10);
    append(&path, &[token_count(resumed.clone(), resumed, Value::Null)]);
    let (info, _) = read("codex", CODEX_ID, Some(&path)).unwrap();
    assert_eq!(info.context.unwrap().used, 540);

    // Compacted: what Codex counts right after it, never what was before.
    let compacted = json!({"timestamp":"2026-10-30T01:00:07.000Z","type":"compacted","payload":{"message":"never kept"}});
    append(&path, &[compacted]);
    assert_eq!(read("codex", CODEX_ID, Some(&path)).unwrap().0.context, None);
    append(&path, &[token_count(codex_usage(500, 0, 0, 50, 10), codex_usage(120, 0, 0, 0, 0), Value::Null)]);
    let (info, _) = read("codex", CODEX_ID, Some(&path)).unwrap();
    assert_eq!(info.context.unwrap().used, 120);
    assert_eq!(
        info.session,
        Some(Session {
            input: 900,
            output: 350,
            cache_read: 2500,
            cache_write: 100,
            reasoning: Some(100),
            cost_usd: None,
            responses: 3
        })
    );

    // Without token counts, the totals are unknown rather than zero.
    let path = codex_rollout(dir.path(), &[]);
    let (info, _) = read("codex", CODEX_ID, Some(&path)).unwrap();
    assert!(info.session.is_none() && info.context.is_none() && info.model.is_none());
    assert!(info.limits.is_empty() && info.plan.is_none() && info.credits.is_none());
}
}
