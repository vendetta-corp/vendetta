//! What an agent's own records say about its model, context, and usage, as
//! its harness reads them. Only numbers and model names; message text never.

use anyhow::Result;
use std::path::{Path, PathBuf};
use vendetta_harness::wire::SessionRef;

pub use vendetta_harness::usage::Info;

/// What `provider` records about one exact conversation, and the transcript
/// read, if any. A provider without readable records, or a conversation
/// without a transcript yet, gives only its provider.
pub fn read(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
) -> Result<(Info, Option<PathBuf>)> {
    if !crate::agents::harness::capabilities(provider).transcripts {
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
pub mod tests {
    use super::*;
    use serde_json::Value;
    use serde_json::json;
    use std::{fs, io::Write};

    /// Records as one compact JSON line each, the way providers write them.
    pub fn lines(records: &[Value]) -> String {
        records.iter().map(|record| format!("{record}\n")).collect()
    }

    pub fn append(path: &Path, records: &[Value]) {
        fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(lines(records).as_bytes())
            .unwrap();
    }

    const SESSION_ID: &str = "01a10c46-bcad-7172-95c1-f8d8e2f28d6f";

    #[test]
    fn a_harness_reads_its_model_and_effort_and_a_change_is_the_model_from_then_on() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let folder = dir.path().join("sessions/-project");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("2026-10-30T01-00-00-000Z_{SESSION_ID}.jsonl"));
        fs::write(
            &path,
            lines(&[
                json!({"type":"session","version":3,"id":SESSION_ID,"cwd":dir.path()}),
                json!({"type":"model_change","model":"anthropic/claude-opus-5-5"}),
                json!({"type":"thinking_level_change","thinkingLevel":"high","configured":null}),
            ]),
        )
        .unwrap();
        let (info, _) = read("fixture", SESSION_ID, Some(&path)).unwrap();
        let model = info.model.unwrap();
        assert_eq!(
            (
                model.id.as_str(),
                model.name.as_str(),
                model.provider_name.as_deref(),
                model.effort.as_deref()
            ),
            ("claude-opus-5-5", "Opus 5.5", Some("Claude"), Some("high"))
        );
        append(
            &path,
            &[json!({"type":"model_change","model":"openai-codex/gpt-6-astra"})],
        );
        let (info, _) = read("fixture", SESSION_ID, Some(&path)).unwrap();
        let model = info.model.unwrap();
        assert_eq!(
            (
                model.id.as_str(),
                model.provider.as_deref(),
                model.effort.as_deref()
            ),
            ("gpt-6-astra", Some("openai-codex"), Some("high"))
        );
    }

    #[test]
    fn providers_without_records_give_only_their_provider() {
        vendetta_layers_testing::serve();
        for provider in ["opencode", "agy", "unknown"] {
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
        let (info, path) = read("fixture", "", None).unwrap();
        assert!(info.supported && info.model.is_none() && path.is_none());
    }
}
