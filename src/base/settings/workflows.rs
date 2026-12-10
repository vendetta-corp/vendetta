//! `[workflows.NAME]`: where each workflow comes from and the owner's settings for it, and
//! the checks a workflow's team, manager and params share with its manifest.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vendetta_protocol::rpc::workflows::{Manager, Param, Part, Role, Team};

/// The most one part of the owner's own text may hold.
pub(crate) const MAX_ADD: usize = 16 * 1024;

/// `[workflows.NAME]`: where a workflow comes from and the owner's settings.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Configured {
    /// The repository, as `vendetta workflow install` took it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<String>,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub(crate) git_ref: Option<String>,
    /// A local folder, read live.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    /// Off keeps it installed, applying nowhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) enabled: Option<bool>,
    /// Lower first among workflows of its scope, then by name.
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) order: i64,
    /// `None`: every project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) projects: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) skip_projects: Vec<String>,
    /// `None`: every role it has text for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) roles: Option<Vec<Role>>,
    /// The owner's text after the workflow's, by part.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) add: BTreeMap<Part, String>,
    /// Over the workflow's `[team]`, key by key.
    #[serde(skip_serializing_if = "Team::is_empty")]
    pub(crate) team: Team,
    #[serde(skip_serializing_if = "Manager::is_empty")]
    pub(crate) manager: Manager,
    /// The owner's values for the workflow's params.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) params: BTreeMap<String, Param>,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

impl Configured {
    pub(crate) fn enabled(&self) -> bool {
        self.enabled != Some(false)
    }

    /// Whether its text reaches `role`.
    pub(crate) fn for_role(&self, role: Role) -> bool {
        self.roles
            .as_ref()
            .is_none_or(|roles| roles.contains(&role))
    }
}

fn project_names(what: &str, names: &[String]) -> Result<()> {
    ensure!(names.len() <= 256, "{what}: at most 256 projects");
    for name in names {
        ensure!(
            !name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control),
            "{what}: {name:?} is not a project name"
        );
    }
    Ok(())
}

/// `[workflows.NAME]` as the worker loads it.
pub(crate) fn check(name: &str, table: &Configured) -> Result<()> {
    ensure!(
        valid_name(name),
        "[workflows.{name}]: lowercase letters, digits, and hyphens, up to 40"
    );
    ensure!(
        !(table.source.is_some() && table.path.is_some()),
        "[workflows.{name}]: a source or a path, not both"
    );
    ensure!(
        name != DEFAULT || (table.source.is_none() && table.path.is_none()),
        "[workflows.default] is Vendetta's own: it takes your settings (enabled, projects, \
         roles, order, add, team, manager), not a source or path"
    );
    if let Some(source) = &table.source {
        crate::base::source::Source::parse(source, table.git_ref.as_deref())
            .map_err(|error| anyhow::anyhow!("[workflows.{name}] source: {error:#}"))?;
    } else {
        ensure!(
            table.git_ref.is_none(),
            "[workflows.{name}]: ref follows a source"
        );
    }
    if let Some(projects) = &table.projects {
        project_names(&format!("[workflows.{name}] projects"), projects)?;
    }
    project_names(
        &format!("[workflows.{name}] skip_projects"),
        &table.skip_projects,
    )?;
    for (part, text) in &table.add {
        ensure!(
            text.len() <= MAX_ADD && !text.contains('\0'),
            "[workflows.{name}.add] {}: at most {MAX_ADD} bytes of text",
            part.as_str()
        );
    }
    check_team(&table.team).map_err(|error| anyhow::anyhow!("[workflows.{name}] {error:#}"))?;
    check_manager(&table.manager)
        .map_err(|error| anyhow::anyhow!("[workflows.{name}] {error:#}"))?;
    check_params(&format!("[workflows.{name}.params]"), &table.params)?;
    Ok(())
}

/// Checks `[workflows]` as the worker loads it.
pub(crate) fn validate(workflows: &BTreeMap<String, Configured>) -> Result<()> {
    ensure!(workflows.len() <= 64, "[workflows]: at most 64");
    for (name, table) in workflows {
        check(name, table)?;
    }
    Ok(())
}

const MAX_PARAMS: usize = 32;

/// A param's name: lowercase letters, digits, and underscores.
pub(crate) fn valid_param(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Params as written: names and short values.
pub(crate) fn check_params(what: &str, params: &BTreeMap<String, Param>) -> Result<()> {
    ensure!(params.len() <= MAX_PARAMS, "{what}: at most {MAX_PARAMS}");
    for (name, value) in params {
        ensure!(
            valid_param(name),
            "{what}: {name}: lowercase letters, digits, and underscores"
        );
        if let Param::Text(text) = value {
            line(&format!("{what}.{name}"), text, 256)?;
        }
    }
    Ok(())
}

/// A name: lowercase letters, digits, and hyphens, starting with a letter.
pub(crate) fn valid_name(name: &str) -> bool {
    name.len() <= 40 && vendetta_plugins::valid_name(name)
}

/// One line of plain text, at most `max` bytes.
pub(crate) fn line(what: &str, text: &str, max: usize) -> Result<()> {
    ensure!(
        text.len() <= max && !text.chars().any(char::is_control),
        "{what}: one line of at most {max} bytes"
    );
    Ok(())
}

/// A team's settings as written: a harness and choices that are words.
pub(crate) fn check_team(team: &Team) -> Result<()> {
    let word = |what: &str, text: &str| -> Result<()> {
        ensure!(
            !text.is_empty()
                && text.len() <= 128
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:/[]@".contains(&b)),
            "{what}: {text:?} is not one word"
        );
        Ok(())
    };
    if let Some(harness) = &team.harness {
        word("team.harness", harness)?;
    }
    for (provider, choice) in &team.providers {
        word("team", provider)?;
        if let Some(model) = &choice.model {
            word(&format!("team.{provider}.model"), model)?;
        }
        if let Some(effort) = &choice.effort {
            word(&format!("team.{provider}.effort"), effort)?;
        }
    }
    Ok(())
}

pub(crate) fn check_manager(manager: &Manager) -> Result<()> {
    if let Some(remind) = &manager.remind_after {
        super::teams::remind_after_ms(remind)
            .map_err(|error| anyhow::anyhow!("manager.remind_after: {error}"))?;
    }
    if let Some(max) = manager.max_members {
        ensure!((1..=256).contains(&max), "manager.max_members: 1 to 256");
    }
    Ok(())
}

/// Vendetta's own workflow: how its managers lead their teams, shipped
/// with each build and applied everywhere unless the owner turns it off.
pub(crate) const DEFAULT: &str = "default";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_reads_and_checks() {
        let table: BTreeMap<String, Configured> = toml::from_str(
            "[careful]\nsource = \"me/workflows/careful\"\nref = \"v1\"\nprojects = [\"shop\"]\n\
             roles = [\"manager\", \"member\"]\n\
             [careful.add]\nmanager = \"Merge on go.\"\n\
             [careful.team]\nharness = \"codex\"\nclaude = { effort = \"high\" }\n\
             [careful.manager]\nmax_members = 3\n\
             [mine]\npath = \"/srv/mine\"\nenabled = false\norder = -1\n",
        )
        .unwrap();
        validate(&table).unwrap();
        let careful = &table["careful"];
        assert_eq!(careful.projects, Some(vec!["shop".to_owned()]));
        assert!(careful.for_role(Role::Member) && !careful.for_role(Role::Agent));
        assert_eq!(careful.add[&Part::Manager], "Merge on go.");
        assert_eq!(careful.team.harness.as_deref(), Some("codex"));
        assert_eq!(
            careful.team.providers["claude"].effort.as_deref(),
            Some("high")
        );
        assert!(careful.enabled() && !table["mine"].enabled());
        for bad in [
            "[x]\nsource = \"a/b\"\npath = \"/p\"\n",
            "[x]\nref = \"v1\"\n",
            "[X]\npath = \"/p\"\n",
            "[x]\nsurprise = 1\n",
            "[x.manager]\nremind_after = \"soon\"\n",
        ] {
            let parsed: Result<BTreeMap<String, Configured>, _> = toml::from_str(bad);
            assert!(
                parsed.map_or(true, |table| validate(&table).is_err()),
                "{bad}"
            );
        }
    }
}
