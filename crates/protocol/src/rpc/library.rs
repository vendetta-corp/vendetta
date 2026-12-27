//! The owner's library of skills and MCP servers (docs/skills-and-tools.md):
//! review, install, update, list and remove, kept by the coordinator's tools
//! plugin (or this worker's, with no coordinator) and reached through the
//! worker the owner is on.

use super::{plugins::Done, request};
use crate::schema::{Typed, typed};
use serde::{Deserialize, Serialize};

/// This group's typed methods.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![
        typed::<SkillReview>(),
        typed::<SkillInstall>(),
        typed::<SkillUpdate>(),
        typed::<SkillRemove>(),
        typed::<SkillList>(),
        typed::<McpAdd>(),
        typed::<McpRemove>(),
        typed::<McpList>(),
        typed::<McpLoginBegin>(),
        typed::<McpLoginFinish>(),
        typed::<SkillImport>(),
        typed::<McpImport>(),
        typed::<SkipSet>(),
    ]
}

/// Fetches a source and reads the skills in it whole, installing nothing:
/// anyone's to ask.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillReview {
    /// `OWNER/REPO[/FOLDER]`, `HOST/OWNER/REPO[/FOLDER]`, or a git URL or
    /// path with `//FOLDER`; with `live`, a folder's absolute path.
    pub source: String,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// A folder of the owner's read where it is, with no commit.
    #[serde(default)]
    pub live: bool,
}

request!(SkillReview = "skill_review" => SkillReviewed);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SkillReviewed {
    pub source: String,
    #[serde(default, rename = "ref")]
    pub git_ref: Option<String>,
    /// The commit the skills were read at; none for a live folder.
    #[serde(default)]
    pub commit: Option<String>,
    pub skills: Vec<ReviewedSkill>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ReviewedSkill {
    pub name: String,
    /// Its folder within the source, empty when the source is the skill.
    /// `confirm` names a file by this joined with its `path`.
    #[serde(default)]
    pub folder: String,
    pub description: String,
    pub hash: String,
    pub bytes: u64,
    pub files: Vec<ReviewedFile>,
    /// The library's entry of this name, when there is one.
    #[serde(default)]
    pub installed: Option<SkillRow>,
    /// Unified diffs of what an update would change, per file.
    #[serde(default)]
    pub changes: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ReviewedFile {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    /// The file's text, when it is text.
    #[serde(default)]
    pub text: Option<String>,
    /// Why the scan flagged it: confirmed by its path and SHA-256.
    #[serde(default)]
    pub flagged: Option<String>,
}

/// A flagged file the owner confirmed.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Confirmed {
    /// Relative to the source: the skill's `folder` joined with the file's
    /// `path`.
    pub path: String,
    pub sha256: String,
}

/// Installs the skills of a source at the commit the owner saw, or a live
/// folder: the owner's alone.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillInstall {
    pub source: String,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// The commit reviewed; refused when the source moved since. A live
    /// folder has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The skills to install, all of the source's when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confirm: Vec<Confirmed>,
    #[serde(default)]
    pub live: bool,
}

request!(SkillInstall = "skill_install" => SkillsInstalled);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SkillsInstalled {
    pub installed: Vec<SkillRow>,
}

/// Moves an installed skill to the commit the owner saw: the owner's alone.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillUpdate {
    pub name: String,
    pub commit: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confirm: Vec<Confirmed>,
}

request!(SkillUpdate = "skill_update" => SkillRow);

/// Removes a skill from the library: the owner's alone.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillRemove {
    pub name: String,
}

request!(SkillRemove = "skill_remove" => Done);

/// The library's skills.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillList {}

request!(SkillList = "skill_list" => SkillListing);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SkillListing {
    pub revision: u64,
    pub skip: Vec<String>,
    pub skills: Vec<SkillRow>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SkillRow {
    pub name: String,
    pub description: String,
    pub hash: String,
    pub bytes: u64,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default, rename = "ref")]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
    /// The worker and folder it is read live from.
    #[serde(default)]
    pub live: Option<String>,
    pub builtin: bool,
    /// Who gets it, filled by `skill_list`.
    #[serde(default)]
    pub gets: Gets,
}

/// Who gets a library entry: the owner's own agents unless skipped, and
/// each target picked for it (`everyone`, `person:NAME`, `project:NAME`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Gets {
    pub host: bool,
    pub skipped: bool,
    #[serde(default)]
    pub to: Vec<String>,
}

/// Adds an MCP server to the library: its URL, and header values that are
/// secret references (`scheme://...`, alone or as `{scheme://...}` inside short
/// text), never literals but for plain headers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpAdd {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    /// The OAuth client id of a server that registers no client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// A secret reference to that client's secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// The server is sent `X-Vendetta-Caller`: only on this machine or the tailnet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub caller: bool,
}

request!(McpAdd = "mcp_add" => McpRow);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpRemove {
    pub name: String,
}

request!(McpRemove = "mcp_remove" => Done);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpList {}

request!(McpList = "mcp_list" => McpListing);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct McpListing {
    pub revision: u64,
    pub skip: Vec<String>,
    pub servers: Vec<McpRow>,
    /// Why every state is unknown: the tools plugin, which knows them, did
    /// not answer, and the servers are those it last kept, or it is older
    /// than the states.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// How a server was when the gateway last reached for it.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum McpState {
    /// It answered.
    Ok,
    /// It asks for a sign-in the owner has not made, or that ran out.
    NeedsSignIn,
    /// It refused the secret it was given: the sign-in's token, a header's
    /// or a key in the URL.
    Refused,
    /// A header's secret reference waits for the owner's confirmation.
    NeedsConfirm,
    /// It did not start: not reached, or it answered with an error.
    Failed,
    /// Not reached for yet, or nothing can say.
    #[default]
    Unknown,
}

/// One server of the library. `headers` hold references, never values.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct McpRow {
    pub name: String,
    /// Its address with `…` for the query's values and each path segment
    /// that is long and shaped like a key; a key elsewhere is shown.
    pub url: String,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    /// Signed in with `vendetta mcp login`.
    pub oauth: bool,
    /// Filled by `mcp_list`.
    #[serde(default)]
    pub state: McpState,
    /// Who gets it, filled by `mcp_list`.
    #[serde(default)]
    pub gets: Gets,
}

/// Skips (`skill:NAME`, `mcp:NAME`, `tool:SERVER/TOOL`) or unskips what the owner's own
/// agents get of the library, on every host.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkipSet {
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
}

request!(SkipSet = "skip_set" => Skipped);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Skipped {
    /// Every skip now.
    pub skip: Vec<String>,
}

/// Begins signing in to an MCP server: the address to open in a browser,
/// which sends the answer to `redirect`, a loopback address the caller listens on.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpLoginBegin {
    pub name: String,
    pub redirect: String,
}

request!(McpLoginBegin = "mcp_login_begin" => McpLoginStarted);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct McpLoginStarted {
    pub session: String,
    pub url: String,
}

/// Finishes a sign-in with what the browser sent back.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpLoginFinish {
    pub session: String,
    pub code: String,
    pub state: String,
}

request!(McpLoginFinish = "mcp_login_finish" => McpRow);

/// Copies skills the owner's harnesses hold into the library, once, and
/// removes the real folder of each that lies in a skills folder of
/// theirs (`~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`,
/// OpenCode's). The worker then removes the harnesses' own entries through
/// their plugins.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillImport {
    pub skills: Vec<ImportedSkill>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportedSkill {
    pub name: String,
    /// The folder the skill really is in, absolute.
    pub folder: String,
    /// Remove `folder` once the library holds a verified copy: refused
    /// unless it lies in a skills folder of a harness.
    #[serde(default)]
    pub remove_real: bool,
    /// The library already holds this name: nothing is copied (`folder` is
    /// empty), and `remove` names the copies that go.
    #[serde(default)]
    pub held: bool,
    /// The exact harness entries to remove once the library holds the
    /// skill, as the owner confirmed them: never a name alone.
    #[serde(default)]
    pub remove: Vec<String>,
    /// Flagged files, by path and digest.
    #[serde(default)]
    pub confirm: Vec<Confirmed>,
}

request!(SkillImport = "skill_import" => SkillImported);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SkillImported {
    pub installed: Vec<SkillRow>,
    /// The folders removed.
    pub removed: Vec<String>,
    /// What each harness answered to removing exactly these skills from its
    /// own folders (`tools_harness_import`), or why it was not asked.
    #[serde(default)]
    pub harnesses: serde_json::Value,
}

/// Copies the HTTP servers the owner's harnesses hold into the library, then
/// removes exactly those from the harnesses. The worker lists them itself:
/// only a server a harness reports `importable` is taken.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpImport {
    /// Only these; all importable ones when empty.
    #[serde(default)]
    pub names: Vec<String>,
}

request!(McpImport = "mcp_import" => McpImported);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct McpImported {
    pub installed: Vec<McpRow>,
    /// Servers not taken, and why.
    pub skipped: Vec<SkippedImport>,
    /// What each harness answered to the removal.
    #[serde(default)]
    pub harnesses: serde_json::Value,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SkippedImport {
    pub name: String,
    pub why: String,
}
