//! What an omp transcript says of its conversation's model, context, and
//! usage, as the worker reads it.

use super::support::*;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};
use vendetta_harness::usage::{ContextUse, Model};

const OMP_ID: &str = "01a10c46-bcad-7172-95c1-f8d8e2f28d6f";

/// Records as one compact JSON line each, as omp writes them.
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

fn omp_response(stop: &str, usage: Value) -> Value {
    json!({"type":"message","id":"a1","timestamp":"2026-10-30T01:00:03.000Z","message":{
        "role":"assistant","provider":"anthropic","model":"claude-opus-5-5","usage":usage,
        "stopReason":stop,"serviceTier":"priority","content":[{"type":"text","text":"never kept"}]}})
}

vendetta_harness::both_ways! {
    fn omp_reads_model_changes_thinking_level_context_and_cost() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("sessions/-project");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("2026-10-30T01-00-00-000Z_{OMP_ID}.jsonl"));
        let mut quiet = omp_response(
            "stop",
            json!({"input":2,"output":3,"cacheRead":300,"cacheWrite":0,
            "totalTokens":305,"orchestration":{"input":1,"output":1,"cacheRead":3},"cost":{"total":0.5}}),
        );
        quiet["message"]["serviceTier"] = json!("default");
        fs::write(&path, lines(&[
            json!({"type":"title","title":"never kept"}),
            json!({"type":"session","version":3,"id":OMP_ID,"cwd":dir.path()}),
            json!({"type":"model_change","model":"anthropic/claude-opus-5-5"}),
            json!({"type":"thinking_level_change","thinkingLevel":"high","configured":null}),
            omp_response("toolUse", json!({"input":10,"output":20,"cacheRead":100,"cacheWrite":5,
                "totalTokens":135,"reasoningTokens":4,"cost":{"total":0.25}})),
            json!({"type":"message","message":{"role":"toolResult","content":[]}}),
            json!({"type":"model_usage","role":"memory","model":"gpt-5.6-sol",
                "usage":{"input":3,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":5,"cost":{"total":0.01}}}),
            quiet,
            // An aborted response is spent, but leaves the context as it was.
            omp_response("aborted", json!({"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2})),
        ])).unwrap();
        let (info, _) = usage(OMP_ID, Some(&path)).unwrap();
        assert_eq!(
            info.model,
            Some(Model {
                id: "claude-opus-5-5".into(),
                name: "Opus 5.5".into(),
                provider: Some("anthropic".into()),
                provider_name: Some("Claude".into()),
                effort: Some("high".into()),
                detail: Some("priority tier".into()),
            })
        );
        assert_eq!(
            info.context,
            Some(ContextUse {
                used: 300,
                window: None
            })
        );
        let session = info.session.unwrap();
        assert_eq!(
            (
                session.input,
                session.output,
                session.cache_read,
                session.cache_write,
                session.reasoning,
                session.responses
            ),
            (16, 26, 400, 5, Some(4), 3)
        );
        assert!((session.cost_usd.unwrap() - 0.76).abs() < 1e-9);
        // Its plan and limits come from the extension's reading of omp's usage
        // reports, never the transcript (`usage::tests`).

        // OMP's own context count wins; a model change is the model from then on.
        append(
            &path,
            &[
                omp_response(
                    "stop",
                    json!({"input":1,"output":1,"cacheRead":0,"cacheWrite":0,
                "totalTokens":2,"contextTokens":42}),
                ),
                json!({"type":"model_change","model":"openai-codex/gpt-6-astra"}),
            ],
        );
        let (info, _) = usage(OMP_ID, Some(&path)).unwrap();
        let model = info.model.unwrap();
        assert_eq!(
            (
                model.id.as_str(),
                model.provider.as_deref(),
                model.effort.as_deref(),
                model.detail
            ),
            ("gpt-6-astra", Some("openai-codex"), Some("high"), None)
        );
        assert_eq!(info.context.unwrap().used, 42);
        assert_eq!(info.session.unwrap().responses, 4);

        // Compacted: none until the next response says.
        append(&path, &[json!({"type":"compaction","summary":"never kept","tokensBefore":42})]);
        let (info, _) = usage(OMP_ID, Some(&path)).unwrap();
        assert_eq!(info.context, None);
        append(&path, &[omp_response("stop", json!({"input":7,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":8}))]);
        let (info, _) = usage(OMP_ID, Some(&path)).unwrap();
        assert_eq!(info.context.unwrap().used, 8);
    }
}
