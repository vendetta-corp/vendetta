//! What an agent's own records say about its model, context, and usage, as
//! its harness reads them. Only numbers and model names; message text never.

use anyhow::Result;
use std::path::{Path, PathBuf};
use vendetta_harness::wire::SessionRef;

pub(crate) use vendetta_harness::usage::Info;

/// What `provider` records about one exact conversation, and the transcript
/// read, if any. A provider without readable records, or a conversation
/// without a transcript yet, gives only its provider.
pub(crate) fn read(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
) -> Result<(Info, Option<PathBuf>)> {
    if !crate::agents::providers::capabilities(provider).transcripts {
        let info = Info {
            provider: provider.to_owned(),
            ..Info::default()
        };
        return Ok((info, None));
    }
    let usage = crate::agents::harness_link::link(provider)?
        .get()
        .usage(&SessionRef {
            session_id: session_id.to_owned(),
            hint: hint.map(Path::to_path_buf),
        })?;
    Ok((usage.info, usage.path))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::Value;
    use serde_json::json;
    use std::{fs, io::Write};
    use vendetta_harness::usage::{ContextUse, Model};

    /// Records as one compact JSON line each, the way providers write them.
    pub(crate) fn lines(records: &[Value]) -> String {
        records.iter().map(|record| format!("{record}\n")).collect()
    }

    pub(crate) fn append(path: &Path, records: &[Value]) {
        fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(lines(records).as_bytes())
            .unwrap();
    }

    const OMP_ID: &str = "01a10c46-bcad-7172-95c1-f8d8e2f28d6f";

    fn omp_response(stop: &str, usage: Value) -> Value {
        json!({"type":"message","id":"a1","timestamp":"2026-10-30T01:00:03.000Z","message":{
            "role":"assistant","provider":"anthropic","model":"claude-opus-5-5","usage":usage,
            "stopReason":stop,"serviceTier":"priority","content":[{"type":"text","text":"never kept"}]}})
    }

    #[test]
    fn omp_reads_model_changes_thinking_level_context_and_cost() {
        let dir = crate::test_support::tempdir().unwrap();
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
        let (info, _) = read("omp", OMP_ID, Some(&path)).unwrap();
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
        assert!(info.limits.is_empty() && info.plan.is_none());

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
        let (info, _) = read("omp", OMP_ID, Some(&path)).unwrap();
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
    }

    #[test]
    fn providers_without_records_give_only_their_provider() {
        for provider in ["opencode", "gemini", "aider", "unknown"] {
            let (info, path) = read(provider, "session", None).unwrap();
            assert_eq!(
                info,
                Info {
                    provider: provider.into(),
                    ..Info::default()
                }
            );
            assert!(path.is_none());
        }
        let (info, path) = read("omp", "", None).unwrap();
        assert!(info.supported && info.model.is_none() && path.is_none());
    }
}
