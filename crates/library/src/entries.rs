//! What the coordinator keeps (`library.json`, no credential in it but one the
//! owner gave in a skill's source) and what it pushes to workers: the
//! manifest, with no server's URL, headers, or tokens.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use vendetta_base::source::Source;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Live {
    /// The worker that holds the folder, as the coordinator names it.
    pub worker: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillEntry {
    pub name: String,
    pub hash: String,
    pub bytes: u64,
    #[serde(default)]
    pub description: String,
    /// As the owner gave it, its login too: read it with [`SkillEntry::source`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub installed_ms: i64,
}

impl SkillEntry {
    /// Where it was fetched from, which `update` fetches again.
    pub fn source(&self) -> Option<Source> {
        Source::parse(self.source.as_deref()?, self.git_ref.as_deref()).ok()
    }
}

/// An MCP server: a URL, header values holding `vendetta secret`
/// references only, and whether it signs in with OAuth.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpEntry {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub oauth: bool,
    /// The OAuth client the owner gave, for a server that registers none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<OauthClient>,
    /// The server is sent `X-Vendetta-Caller` (the owner's choice, for a server on this
    /// machine or the tailnet that checks it).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub caller: bool,
    #[serde(default)]
    pub installed_ms: i64,
}

/// An OAuth client of the owner's: its id, and a secret reference (never a secret).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OauthClient {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    /// Which library this is: a copy of the folder is the same one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub skills: Vec<SkillEntry>,
    #[serde(default)]
    pub mcp: Vec<McpEntry>,
    /// What the owner's own agents do not get, fleet-wide: `skill:NAME`,
    /// `mcp:NAME`, `tool:SERVER/TOOL`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<String>,
}

/// What a worker is told: names, hashes, and sizes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub revision: u64,
    pub skills: Vec<ManifestSkill>,
    pub mcp: Vec<String>,
    #[serde(default)]
    pub skip: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSkill {
    pub name: String,
    pub hash: String,
    pub bytes: u64,
    #[serde(default)]
    pub description: String,
}

impl Library {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| path.display().to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| path.display().to_string()),
        }
    }

    /// Written whole through a file beside it, private.
    pub fn save(&self, path: &Path) -> Result<()> {
        vendetta_protocol_rt::write_private(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn skill(&self, name: &str) -> Option<&SkillEntry> {
        self.skills.iter().find(|skill| skill.name == name)
    }

    /// Adds or replaces a skill entry, the revision moving.
    pub fn put_skill(&mut self, entry: SkillEntry) {
        match self
            .skills
            .iter_mut()
            .find(|skill| skill.name == entry.name)
        {
            Some(slot) => *slot = entry,
            None => self.skills.push(entry),
        }
        self.skills.sort_by(|a, b| a.name.cmp(&b.name));
        self.revision += 1;
    }

    pub fn remove_skill(&mut self, name: &str) -> Result<SkillEntry> {
        let at = self
            .skills
            .iter()
            .position(|skill| skill.name == name)
            .with_context(|| format!("No skill {name}"))?;
        self.revision += 1;
        Ok(self.skills.remove(at))
    }

    /// A server's name is unique: one that exists is refused.
    pub fn add_mcp(&mut self, entry: McpEntry) -> Result<()> {
        ensure!(
            self.mcp.iter().all(|server| server.name != entry.name),
            "{} is already in the library",
            entry.name
        );
        self.mcp.push(entry);
        self.mcp.sort_by(|a, b| a.name.cmp(&b.name));
        self.revision += 1;
        Ok(())
    }

    pub fn remove_mcp(&mut self, name: &str) -> Result<McpEntry> {
        let Some(at) = self.mcp.iter().position(|server| server.name == name) else {
            bail!("No server {name}");
        };
        self.revision += 1;
        Ok(self.mcp.remove(at))
    }

    /// Adds and removes skips; the revision moves when the list changed.
    pub fn set_skip(&mut self, add: &[String], remove: &[String]) -> Result<()> {
        for name in add {
            let ok = name
                .strip_prefix("skill:")
                .or_else(|| name.strip_prefix("mcp:"))
                .is_some_and(crate::discover::valid_name)
                || name.strip_prefix("tool:").is_some_and(|rest| {
                    rest.split_once('/').is_some_and(|(server, tool)| {
                        crate::discover::valid_name(server) && !tool.is_empty() && tool.len() <= 128
                    })
                });
            ensure!(
                ok,
                "{name} is not a skip: skill:NAME, mcp:NAME or tool:SERVER/TOOL"
            );
        }
        let before = self.skip.clone();
        self.skip.retain(|name| !remove.contains(name));
        for name in add {
            if !self.skip.contains(name) {
                self.skip.push(name.clone());
            }
        }
        self.skip.sort();
        if self.skip != before {
            self.revision += 1;
        }
        Ok(())
    }

    pub fn manifest(&self) -> Manifest {
        Manifest {
            revision: self.revision,
            skills: self
                .skills
                .iter()
                .map(|skill| ManifestSkill {
                    name: skill.name.clone(),
                    hash: skill.hash.clone(),
                    bytes: skill.bytes,
                    description: skill.description.clone(),
                })
                .collect(),
            mcp: self.mcp.iter().map(|server| server.name.clone()).collect(),
            skip: self.skip.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str, hash: &str) -> SkillEntry {
        SkillEntry {
            name: name.into(),
            hash: hash.into(),
            bytes: 1,
            description: String::new(),
            source: None,
            git_ref: None,
            commit: None,
            live: None,
            builtin: false,
            installed_ms: 0,
        }
    }

    #[test]
    fn every_change_moves_the_revision_and_the_manifest_holds_no_url() {
        let mut library = Library::default();
        library.put_skill(skill("b", "sha256:1"));
        library.put_skill(skill("a", "sha256:2"));
        library.put_skill(skill("b", "sha256:3"));
        library
            .add_mcp(McpEntry {
                name: "brave".into(),
                url: "https://secret.example/mcp".into(),
                headers: BTreeMap::new(),
                oauth: false,
                client: None,
                caller: false,
                installed_ms: 0,
            })
            .unwrap();
        assert!(library.add_mcp(library.mcp[0].clone()).is_err());
        let manifest = {
            library.set_skip(&["mcp:brave".into()], &[]).unwrap();
            library.manifest()
        };
        assert_eq!(manifest.revision, 5);
        assert_eq!(manifest.skills[1].hash, "sha256:3");
        let text = serde_json::to_string(&manifest).unwrap();
        assert!(!text.contains("secret.example"), "{text}");
        library.remove_skill("a").unwrap();
        assert!(library.remove_skill("a").is_err());
    }

    #[test]
    fn a_library_is_kept_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.json");
        assert_eq!(Library::load(&path).unwrap(), Library::default());
        let mut library = Library::default();
        library.put_skill(skill("a", "sha256:2"));
        library.save(&path).unwrap();
        assert_eq!(Library::load(&path).unwrap(), library);
    }

    #[test]
    fn skips_are_checked_kept_sorted_and_move_the_revision_once() {
        let mut library = Library::default();
        for bad in ["brave", "skill:", "tool:brave", "mcp:A b", "other:x"] {
            assert!(library.set_skip(&[bad.into()], &[]).is_err(), "{bad}");
        }
        library
            .set_skip(&["mcp:b".into(), "skill:a".into(), "tool:s/t".into()], &[])
            .unwrap();
        assert_eq!(library.skip, ["mcp:b", "skill:a", "tool:s/t"]);
        assert_eq!(library.revision, 1);
        library.set_skip(&["mcp:b".into()], &[]).unwrap();
        assert_eq!(library.revision, 1);
        library.set_skip(&[], &["mcp:b".into()]).unwrap();
        assert_eq!(library.skip, ["skill:a", "tool:s/t"]);
        assert_eq!(library.manifest().skip, library.skip);
    }
}
