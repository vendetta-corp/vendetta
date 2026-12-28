//! What Claude's records say of a conversation's model, context, usage, and
//! account.

use super::support::*;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};
use vendetta_harness::usage::{ContextUse, Info, Model, Session};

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

fn future() -> String {
    (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339()
}

/// Claude's conversation of [`CLAUDE_ID`]: its usage, and the transcript read.
fn read(hint: Option<&Path>) -> anyhow::Result<(Info, Option<std::path::PathBuf>)> {
    let usage = usage(CLAUDE_ID, hint)?;
    Ok((usage.info, usage.path))
}

fn claude_response(id: &str, at: &str, usage: Value) -> Value {
    json!({"parentUuid":"p","isSidechain":false,"type":"assistant","uuid":format!("{id}-{at}"),
        "timestamp":at,"sessionId":CLAUDE_ID,
        "requestId":format!("req-{id}"),"requestedModel":"claude-opus-5-5",
        "effort":"high","perTurnEffort":"high",
        "message":{"model":"claude-opus-5-5","id":id,"type":"message","role":"assistant",
            "stop_reason":"tool_use","usage":usage,
            "content":[{"type":"text","text":"never kept"}]}})
}

fn claude_command_output(at: &str, text: &str) -> Value {
    json!({"parentUuid":"p","isSidechain":false,"type":"user","uuid":format!("out-{at}"),
        "timestamp":at,"sessionId":CLAUDE_ID,
        "message":{"role":"user","content":format!("<local-command-stdout>{text}</local-command-stdout>")}})
}

both! {
    fn claude_shows_effort_and_model_changed_since_the_last_response() {
        let dir = tempdir();
        let config = dir.path().join("config");
        let project = config.join("projects/-encoded-project");
        let catalogs = config.join("cache/model-catalog");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&catalogs).unwrap();
        fs::write(
            catalogs.join("cc.json"),
            json!({"fetchedAt":1,"catalog":{"config":{"models":[
            {"id":"claude-opus-5-5","name":"Opus 5.5","runtime":{"max_input_tokens":1000000}},
            {"id":"claude-sonnet-5-5","name":"Sonnet 5.5","runtime":{"max_input_tokens":200000}}]}}})
            .to_string(),
        )
        .unwrap();
        let path = project.join(format!("{CLAUDE_ID}.jsonl"));
        let usage = json!({"input_tokens":1,"output_tokens":2});
        let shown = |path: &Path| {
            let model = read(Some(path))
                .unwrap()
                .0
                .model
                .unwrap();
            (model.id, model.name, model.effort)
        };
        fs::write(
            &path,
            lines(&[
                claude_root(dir.path()),
                claude_response("msg_a", "2026-10-30T01:00:01.000Z", usage.clone()),
                claude_command_output(
                    "2026-10-30T01:00:02.000Z",
                    "Set effort level to max (this session only): Maximum capability",
                ),
            ]),
        )
        .unwrap();
        assert_eq!(
            shown(&path),
            (
                "claude-opus-5-5".into(),
                "Opus 5.5".into(),
                Some("max".into())
            )
        );
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:03.000Z",
                "Effort level set to auto",
            )],
        );
        assert_eq!(shown(&path).2, None);
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:04.000Z",
                "Set effort level to low (saved as your default for new sessions): Quick",
            )],
        );
        assert_eq!(shown(&path).2, Some("low".into()));
        // A refused level changes nothing.
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:05.000Z",
                "Unknown option: bogus. Options: low, medium, high, xhigh, max, auto",
            )],
        );
        assert_eq!(shown(&path).2, Some("low".into()));
        // A switched model shows by its catalog id; no record names its effort until set or answered.
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:06.000Z",
                "Set model to `Sonnet 5.5` and saved as your default for new sessions",
            )],
        );
        assert_eq!(
            shown(&path),
            ("claude-sonnet-5-5".into(), "Sonnet 5.5".into(), None)
        );
        let (info, _) = read(Some(&path)).unwrap();
        assert_eq!(info.context.unwrap().window, Some(200_000));
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:07.000Z",
                "Set effort level to xhigh (saved as your default for new sessions): Deeper",
            )],
        );
        assert_eq!(shown(&path).2, Some("xhigh".into()));
        // A model the catalog does not list shows by Claude's name for it.
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:08.000Z",
                "Set model to `Opus 6 (default)` and saved as your default for new sessions",
            )],
        );
        assert_eq!(shown(&path), ("Opus 6".into(), "Opus 6".into(), None));
        // The next response is the session's own word again.
        append(
            &path,
            &[claude_response("msg_b", "2026-10-30T01:00:09.000Z", usage)],
        );
        assert_eq!(
            shown(&path),
            (
                "claude-opus-5-5".into(),
                "Opus 5.5".into(),
                Some("high".into())
            )
        );
    }

    fn claude_reads_model_context_deduplicated_totals_and_its_account() {
        let dir = tempdir();
        let config = dir.path().join("config");
        let project = config.join("projects/-encoded-project");
        let catalogs = config.join("cache/model-catalog");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&catalogs).unwrap();
        // The newest cached catalog names the model and its window.
        fs::write(
            catalogs.join("old-cc.json"),
            json!({"fetchedAt":1,"catalog":{"config":{"models":[
            {"id":"claude-opus-5-5","name":"Old name","runtime":{"max_input_tokens":200000}}]}}})
            .to_string(),
        )
        .unwrap();
        fs::write(
            catalogs.join("new-cc.json"),
            json!({"fetchedAt":2,"catalog":{"config":{"models":[
            {"id":"claude-opus-5-5","name":"Opus 5.5","runtime":{"max_input_tokens":1000000}}]}}})
            .to_string(),
        )
        .unwrap();
        fs::write(
            config.join(".claude.json"),
            json!({
            "oauthAccount":{"accountUuid":"account","organizationType":"claude_max",
                "organizationRateLimitTier":"default_claude_max_20x","emailAddress":"never@read"},
            "cachedUsageUtilization":{"fetchedAtMs":5,"accountUuid":"account","utilization":{
                "five_hour":{"utilization":42,"resets_at":future()},
                "seven_day":{"utilization":18,"resets_at":"2020-01-01T00:00:00Z"},
                "seven_day_opus":{"utilization":7,"resets_at":future()},
                "seven_day_sonnet":null}}})
            .to_string(),
        )
        .unwrap();
        let path = project.join(format!("{CLAUDE_ID}.jsonl"));
        let first = json!({"input_tokens":10,"cache_creation_input_tokens":100,
            "cache_read_input_tokens":1000,"output_tokens":50,
            "output_tokens_details":{"thinking_tokens":20},"speed":"standard",
            "iterations":[{"type":"message","input_tokens":10,"cache_creation_input_tokens":100,
                "cache_read_input_tokens":1000,"output_tokens":50}]});
        let mut thinking = claude_response("msg_a", "2026-10-30T01:00:01.000Z", first.clone());
        thinking["thinkingDisplay"] = json!("summarized");
        let mut sidechain = claude_response("msg_side", "2026-10-30T01:00:02.000Z", first.clone());
        sidechain["isSidechain"] = json!(true);
        let mut synthetic = claude_response(
            "msg_err",
            "2026-10-30T01:00:02.000Z",
            json!({"input_tokens":0,"output_tokens":0}),
        );
        synthetic["message"]["model"] = json!("<synthetic>");
        let mut other = claude_response("msg_other", "2026-10-30T01:00:02.000Z", first.clone());
        other["sessionId"] = json!("11111111-1111-4111-8111-111111111111");
        // The last model iteration, past an advisor's, is the context.
        let second = json!({"input_tokens":5,"cache_creation_input_tokens":0,
            "cache_read_input_tokens":1200,"output_tokens":30,
            "iterations":[{"type":"message","input_tokens":1,"cache_creation_input_tokens":0,
                "cache_read_input_tokens":1100,"output_tokens":10},
                {"type":"advisor_message","input_tokens":9,"cache_creation_input_tokens":0,
                "cache_read_input_tokens":9,"output_tokens":9}]});
        fs::write(&path, lines(&[
            claude_root(dir.path()),
            json!({"type":"api-request","sessionId":CLAUDE_ID,"querySource":"repl_main_thread",
                "params":{"model":"claude-opus-5-5","betas":["claude-code-20250219"]}}),
            thinking,
            // The same response's next content block repeats its usage.
            claude_response("msg_a", "2026-10-30T01:00:01.500Z", first),
            sidechain,
            synthetic,
            other,
            claude_response("msg_b", "2026-10-30T01:00:03.000Z", second),
            json!({"type":"cost-state","sessionId":CLAUDE_ID,"totalCostUSD":1.5,"modelUsage":{}}),
        ])).unwrap();
        let (info, read_path) = read(Some(&path)).unwrap();
        assert_eq!(read_path.unwrap(), fs::canonicalize(&path).unwrap());
        assert_eq!(info.as_of_ms, Some(1793322003000));
        assert_eq!(
            info.model,
            Some(Model {
                id: "claude-opus-5-5".into(),
                name: "Opus 5.5".into(),
                provider: None,
                provider_name: None,
                effort: Some("high".into()),
                detail: Some("thinking summarized".into()),
            })
        );
        assert_eq!(
            info.context,
            Some(ContextUse {
                used: 1111,
                window: Some(1_000_000)
            })
        );
        assert_eq!(
            info.session,
            Some(Session {
                input: 15,
                output: 80,
                cache_read: 2200,
                cache_write: 100,
                reasoning: Some(20),
                cost_usd: Some(1.5),
                responses: 2,
            })
        );
        assert_eq!(info.plan.as_deref(), Some("max 20x"));
        let limits: Vec<_> = info
            .limits
            .iter()
            .map(|limit| {
                (
                    limit.name.as_str(),
                    limit.scope.as_deref(),
                    limit.used_percent,
                    limit.window_minutes,
                    limit.as_of_ms,
                )
            })
            .collect();
        assert_eq!(
            limits,
            [
                ("5-hour", None, 42.0, Some(300), Some(5)),
                ("weekly", Some("Opus"), 7.0, Some(10080), Some(5))
            ]
        );
        let serialized = serde_json::to_string(&info).unwrap();
        assert!(!serialized.contains("never"), "{serialized}");

        // Appended records are read on their own; a later response makes the
        // stopped session's cost stale, and an unlisted model's window unknown.
        let mut fast = claude_response(
            "msg_c",
            "2026-10-30T01:00:04.000Z",
            json!({"input_tokens":1,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,
                "output_tokens":2,"speed":"fast"}),
        );
        fast["message"]["model"] = json!("claude-haiku-4-5-20251001");
        fast["requestedModel"] = json!("claude-haiku-4-5-20251001");
        fast["perTurnEffort"] = json!("max");
        append(&path, &[fast]);
        let (info, _) = read(Some(&path)).unwrap();
        let model = info.model.unwrap();
        assert_eq!(
            (model.name.as_str(), model.detail.as_deref()),
            ("Haiku 4.5", Some("fast mode, max effort this turn"))
        );
        assert_eq!(
            info.context,
            Some(ContextUse {
                used: 3,
                window: None
            })
        );
        let session = info.session.unwrap();
        assert_eq!(
            (session.responses, session.input, session.cost_usd),
            (3, 16, None)
        );
        // The million-token beta on the main thread's requests sets the window.
        append(
            &path,
            &[json!({"type":"api-request","sessionId":CLAUDE_ID,
            "querySource":"repl_main_thread:outputStyle:Concise",
            "params":{"betas":["context-1m-2025-08-07"]}})],
        );
        let (info, _) = read(Some(&path)).unwrap();
        assert_eq!(info.context.unwrap().window, Some(1_000_000));

        // Compacted: none until the next response says, and a subagent's is not the chat's.
        let compacted = |sidechain: bool| json!({"type":"system","subtype":"compact_boundary",
            "isSidechain":sidechain,"sessionId":CLAUDE_ID,"timestamp":"2026-10-30T01:00:04.500Z",
            "content":"Conversation compacted","compactMetadata":{"trigger":"manual","preTokens":900,"postTokens":9}});
        append(&path, &[compacted(true)]);
        assert!(read(Some(&path)).unwrap().0.context.is_some());
        append(&path, &[compacted(false)]);
        assert_eq!(read(Some(&path)).unwrap().0.context, None);

        // A rewritten transcript is read again from its start.
        fs::write(&path, lines(&[claude_root(dir.path())])).unwrap();
        let (info, _) = read(Some(&path)).unwrap();
        assert!(info.model.is_none() && info.context.is_none());
        assert_eq!(info.session.unwrap().responses, 0);

        // Without the account's files, nothing is guessed.
        fs::remove_file(config.join(".claude.json")).unwrap();
        fs::remove_dir_all(&catalogs).unwrap();
        append(
            &path,
            &[claude_response(
                "msg_d",
                "2026-10-30T01:00:05.000Z",
                json!({"input_tokens":1,"output_tokens":1}),
            )],
        );
        let (info, _) = read(Some(&path)).unwrap();
        assert_eq!(
            info.context,
            Some(ContextUse {
                used: 2,
                window: None
            })
        );
        assert!(info.limits.is_empty() && info.plan.is_none());
    }
}

/// An organization's defaults and levels are in the account's own catalog alone.
#[test]
fn the_accounts_own_catalog_counts_before_a_newer_published_one() {
    let dir = tempfile::tempdir().unwrap();
    let catalogs = dir.path().join("cache/model-catalog");
    fs::create_dir_all(&catalogs).unwrap();
    let model = |id: &str, name: &str, default: &str| {
        json!({"id":id,"name":name,
            "runtime":{"default_effort":default,"effort_levels":["low","medium","high"]}})
    };
    let account = |fetched: i64, default: &str| {
        json!({"fetchedAt":fetched,"catalog":{"config":{"models":[
            model("claude-sonnet-5-6", "Sonnet 5.6", default)]}}})
    };
    let published = json!({"fetchedAt":3,"document":{"surfaces":{"cc":{"model_selector_config":[
        {"models":[model("claude-sonnet-5-6", "Sonnet 5.6", "high"),
            model("claude-fable-5-1", "Fable 5.1", "medium")]}]}}}});
    fs::write(catalogs.join("a.json"), account(1, "medium").to_string()).unwrap();
    fs::write(catalogs.join("b.json"), account(2, "low").to_string()).unwrap();
    fs::write(catalogs.join("c.json"), published.to_string()).unwrap();
    let effort = |name: &str| crate::effort_of(dir.path(), name, None, None);
    assert_eq!(
        effort("Sonnet 5.6").as_deref(),
        Some("low"),
        "the account's newest"
    );
    assert_eq!(
        effort("Fable 5.1").as_deref(),
        Some("medium"),
        "only published"
    );
}

/// Claude keeps `*.badges.json` beside an account's catalog, whose models have no name
/// or window: never the one that counts, whichever file is read first.
#[test]
fn a_catalog_entry_without_a_name_or_window_hides_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let catalogs = dir.path().join("cache/model-catalog");
    let project = dir.path().join("projects/-work");
    fs::create_dir_all(&catalogs).unwrap();
    fs::create_dir_all(&project).unwrap();
    let own =
        |model: Value| json!({"fetchedAt":9,"catalog":{"config":{"models":[model]}}}).to_string();
    fs::write(
        catalogs.join("a-cc.badges.json"),
        own(json!({"id":"claude-opus-5-6","section":"main"})),
    )
    .unwrap();
    fs::write(
        catalogs.join("b.json"),
        own(json!({"id":"claude-opus-5-6","name":"Opus 5.6"})),
    )
    .unwrap();
    fs::write(
        catalogs.join("published-c.json"),
        json!({"fetchedAt":1,"document":{"surfaces":{"cc":{"model_selector_config":[{"models":[
            {"id":"claude-opus-5-6","name":"Opus 5.6","runtime":{"max_input_tokens":1_000_000}}]}]}}}})
        .to_string(),
    )
    .unwrap();
    let transcript = project.join("session.jsonl");
    let mut usage = super::super::usage::Usage::default();
    vendetta_harness::usage::UsageRecords::observe(
        &mut usage,
        &json!({"type":"assistant","isSidechain":false,"sessionId":"session","message":{
            "id":"m","model":"claude-opus-5-6","usage":{"input_tokens":10,"output_tokens":1}}}),
        "session",
    );
    let info = vendetta_harness::usage::UsageRecords::info(&usage, true, &transcript);
    assert_eq!(info.model.unwrap().name, "Opus 5.6");
    assert_eq!(info.context.unwrap().window, Some(1_000_000));
}
