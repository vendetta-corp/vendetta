//! Runs (docs/plugin-authoring.md, "Runs") for tests, off unless [`RUNS_ENV`] is
//! set: one is its spec in a file only this user reads, which a test joins a
//! worker with, and it lasts until it is destroyed.

use crate::{Fake, read_json, safe, write_json};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
use vendetta_provision::host::{HostRequest, HostSpec, NOT_SUPPORTED};

/// Set, this makes runs; its value, unless empty, is why none can start now.
const RUNS_ENV: &str = "VENDETTA_PROVISION_FAKE_RUNS";
const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>"#;

pub fn call(fake: &Fake, request: HostRequest) -> Result<Value> {
    let Some(off) = std::env::var_os(RUNS_ENV) else {
        bail!("{NOT_SUPPORTED}: {} makes no hosts", request.method());
    };
    answer(fake, request, &off.to_string_lossy())
}

fn answer(fake: &Fake, request: HostRequest, off: &str) -> Result<Value> {
    let support = match off {
        "" => json!({"available": true}),
        reason => json!({"available": false, "reason": reason}),
    };
    let folder = fake.root.join("runs");
    let file = |name: &str| -> PathBuf { folder.join(format!("{}.json", safe(name))) };
    Ok(match request {
        HostRequest::Describe => json!({
            "kinds": ["fake"],
            "support": {"available": true},
            "run": {"name": "Fake run", "glyph": "\u{f013}", "svg": SVG},
        }),
        HostRequest::Check { repositories } => repositories
            .into_iter()
            .map(|repository| (repository, support.clone()))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        HostRequest::Hosts => {
            let mut hosts = serde_json::Map::new();
            for entry in fs::read_dir(&folder).into_iter().flatten() {
                if let Some(spec) = read_json::<HostSpec>(&entry?.path())? {
                    hosts.insert(spec.name, json!({"status": "running"}));
                }
            }
            hosts.into()
        }
        HostRequest::Create { spec } => {
            ensure!(off.is_empty(), "{off}");
            ensure!(spec.repository.is_some(), "A run needs a repository");
            let file = file(&spec.name);
            ensure!(!file.exists(), "{} is already a run", spec.name);
            fs::create_dir_all(&folder)?;
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))
                .context("Close the runs' folder")?;
            write_json(&file, &spec)?;
            Value::Null
        }
        HostRequest::Destroy { name } => match fs::remove_file(file(&name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.into());
            }
            _ => Value::Null,
        },
        other => bail!("{NOT_SUPPORTED}: a run has no {}", other.method()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_made_listed_and_ended() {
        let root = std::env::temp_dir().join(format!("vendetta-fake-runs-{}", std::process::id()));
        let fake = Fake::at(&root);
        let spec = HostSpec {
            name: "fake-lab".into(),
            repository: Some("https://example.com/a/b.git".into()),
            ..HostSpec::default()
        };
        let create = || HostRequest::Create { spec: spec.clone() };
        let refused = answer(&fake, create(), "no minutes left").unwrap_err();
        assert_eq!(refused.to_string(), "no minutes left");
        answer(&fake, create(), "").unwrap();
        answer(&fake, create(), "").unwrap_err();
        assert_eq!(
            answer(&fake, HostRequest::Hosts, "").unwrap(),
            json!({"fake-lab": {"status": "running"}})
        );
        let name = || "fake-lab".to_owned();
        let stop = answer(&fake, HostRequest::Stop { name: name() }, "").unwrap_err();
        assert!(stop.to_string().starts_with(NOT_SUPPORTED));
        for _ in 0..2 {
            answer(&fake, HostRequest::Destroy { name: name() }, "").unwrap();
        }
        assert_eq!(answer(&fake, HostRequest::Hosts, "").unwrap(), json!({}));
        fs::remove_dir_all(&root).unwrap();
    }
}
