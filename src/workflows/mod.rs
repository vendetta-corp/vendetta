//! Workflows (docs/workflows.md, docs/dev/workflows.md): instructions per
//! role and team settings from a repository folder, installed as plugins
//! are, applied everywhere or to chosen projects, stacked in order.

pub(crate) mod assigned;
pub(crate) mod cli;
pub(crate) mod launch;
pub(crate) mod manifest;
pub(crate) mod page;
pub(crate) mod resolve;
pub(crate) mod store;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use vendetta_protocol::rpc::workflows::{Manager, Param, Part, Role, Team};

pub(crate) use resolve::configure;

/// The most one part of the owner's own text may hold.
pub const MAX_ADD: usize = 16 * 1024;

/// `[workflows.NAME]`: where a workflow comes from and the owner's settings.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Configured {
    /// The repository, as `vendetta workflow install` took it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// A local folder, read live.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Off keeps it installed, applying nowhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Lower first among workflows of its scope, then by name.
    #[serde(skip_serializing_if = "is_zero")]
    pub order: i64,
    /// `None`: every project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projects: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skip_projects: Vec<String>,
    /// `None`: every role it has text for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<Role>>,
    /// The owner's text after the workflow's, by part.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub add: BTreeMap<Part, String>,
    /// Over the workflow's `[team]`, key by key.
    #[serde(skip_serializing_if = "Team::is_empty")]
    pub team: Team,
    #[serde(skip_serializing_if = "Manager::is_empty")]
    pub manager: Manager,
    /// The owner's values for the workflow's params.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Param>,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

impl Configured {
    pub fn enabled(&self) -> bool {
        self.enabled != Some(false)
    }

    /// Whether it applies in `project` at all.
    pub fn in_project(&self, project: &str) -> bool {
        self.enabled()
            && !self.skip_projects.iter().any(|skip| skip == project)
            && self
                .projects
                .as_ref()
                .is_none_or(|projects| projects.iter().any(|named| named == project))
    }

    /// Whether its text reaches `role`.
    pub fn for_role(&self, role: Role) -> bool {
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
pub fn check(name: &str, table: &Configured) -> Result<()> {
    ensure!(
        manifest::valid_name(name),
        "[workflows.{name}]: lowercase letters, digits, and hyphens, up to 40"
    );
    ensure!(
        !(table.source.is_some() && table.path.is_some()),
        "[workflows.{name}]: a source or a path, not both"
    );
    ensure!(
        name != resolve::DEFAULT || (table.source.is_none() && table.path.is_none()),
        "[workflows.default] is Vendetta's own: it takes your settings (enabled, projects, \
         roles, order, add, team, manager), not a source or path"
    );
    if let Some(source) = &table.source {
        crate::plugins::install::source::Source::parse(source, table.git_ref.as_deref())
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
    manifest::check_team(&table.team)
        .map_err(|error| anyhow::anyhow!("[workflows.{name}] {error:#}"))?;
    manifest::check_manager(&table.manager)
        .map_err(|error| anyhow::anyhow!("[workflows.{name}] {error:#}"))?;
    manifest::check_params(&format!("[workflows.{name}.params]"), &table.params)?;
    Ok(())
}

/// Checks `[workflows]` as the worker loads it.
pub fn validate(workflows: &BTreeMap<String, Configured>) -> Result<()> {
    ensure!(workflows.len() <= 64, "[workflows]: at most 64");
    for (name, table) in workflows {
        check(name, table)?;
    }
    Ok(())
}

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
        assert!(careful.in_project("shop") && !careful.in_project("other"));
        assert!(careful.for_role(Role::Member) && !careful.for_role(Role::Agent));
        assert_eq!(careful.add[&Part::Manager], "Merge on go.");
        assert_eq!(careful.team.harness.as_deref(), Some("codex"));
        assert_eq!(
            careful.team.providers["claude"].effort.as_deref(),
            Some("high")
        );
        assert!(!table["mine"].in_project("shop"));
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
