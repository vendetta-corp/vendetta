use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SessionSettings {
    /// The session capability profiles launches may name (`[[master.sessions.profiles]]`).
    pub profiles: Vec<Profile>,
}

/// A session capability profile: what an agent of harness `provider` may
/// use. The worker checks it against the harness's declaration.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// What a launch names it by; unique among the profiles.
    #[serde(default)]
    pub name: String,
    /// What it is for, shown where it is picked.
    #[serde(default)]
    pub description: String,
    /// The harness its agents run on.
    pub provider: crate::ProviderId,
    /// The skills its agents may use; the harness's own set when left out.
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    /// The tools its agents may use; the harness's own set when left out.
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    /// The model its agents run; the harness's default when left out.
    #[serde(default)]
    pub model: Option<String>,
}

fn text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

impl SessionSettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.profiles.len() <= 100, "Too many session profiles");
        let mut names = HashSet::new();
        for profile in &self.profiles {
            profile.validate()?;
            ensure!(
                names.insert(&profile.name),
                "Duplicate session profile name"
            );
        }
        Ok(())
    }
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        ensure!(text(&self.name, 128), "Invalid session profile name");
        ensure!(
            self.description.len() <= 1024 && !self.description.chars().any(char::is_control),
            "Invalid session profile description"
        );
        for values in [&self.skills, &self.tools].into_iter().flatten() {
            ensure!(values.len() <= 128, "Too many profile capabilities");
            let mut seen = HashSet::new();
            for value in values {
                ensure!(
                    text(value, 256)
                        && !value.contains(',')
                        && !value.starts_with('-')
                        && seen.insert(value),
                    "Invalid or duplicate profile capability"
                );
            }
        }
        if let Some(model) = &self.model {
            ensure!(
                text(model, 256) && !model.starts_with('-'),
                "Invalid profile model"
            );
        }
        Ok(())
    }
}
