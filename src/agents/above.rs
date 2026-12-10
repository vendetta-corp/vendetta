//! What agents asks of the areas above it (people, projects, workflows,
//! secrets, plugins, the worker's proxies), which the binary registers at
//! startup ([`install`]).

use anyhow::Result;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use vendetta_protocol::rpc::workflows::Settings;

/// Whether a declared, active agent names a conversation or process key.
pub(crate) type Declared = Box<dyn Fn(&str) -> bool + Send + Sync>;

pub(crate) trait Above: Send + Sync {
    /// Forgets what the areas above hold of deleted conversations `gone`,
    /// run by `processes`: notes, grants, workflow roles, and declarations.
    fn forget(&self, gone: &[String], processes: &[String]);
    /// Pauses the declared agents `keys` name; each paused one.
    fn pause(&self, keys: &[&str]) -> Result<Vec<(String, String)>>;
    /// Starts `paused` again, but for `keys`.
    fn unpause(&self, paused: &[(String, String)], keys: &[String]) -> Result<()>;
    /// The declared agents, as they stand now.
    fn declared(&self) -> Result<Declared>;
    /// A registered project's name.
    fn project_name(&self, id: &str) -> Option<String>;
    /// The workflows' launch arguments for `conversation` of `provider` in
    /// `project`, and their digest.
    fn launch_instructions(
        &self,
        provider: &str,
        project: &str,
        conversation: &str,
    ) -> Option<(Vec<String>, String)>;
    /// `conversation` launched carrying the instructions `digest` names.
    fn carried(&self, conversation: &str, digest: &str);
    /// The team settings that apply in `project`.
    fn team_settings(&self, project: &str) -> Settings;
    /// The projects with team settings of their own.
    fn scoped_projects(&self) -> BTreeSet<String>;
    /// The app's address on the tailnet, and its port.
    fn app_address(&self) -> (Option<String>, Option<u16>);
    /// What a launch of `provider` on the host takes from the proxies.
    fn launch_environment(
        &self,
        provider: &str,
        logins: &crate::agents::logins::Logins,
    ) -> Vec<String>;
    /// Where the agents this worker starts on its host take their Claude login.
    fn host_login(&self) -> crate::base::logins::Login;
    /// Whether the coordinator's proxy serves its logins now.
    fn coordinator_login(&self) -> bool;
    fn launch_arguments(
        &self,
        provider: &str,
        logins: &crate::agents::logins::Logins,
    ) -> Vec<String>;
}

static ABOVE: OnceLock<&'static dyn Above> = OnceLock::new();

/// Registers the areas above: once, before agents asks them anything.
pub(crate) fn install(above: &'static dyn Above) {
    let _ = ABOVE.set(above);
}

/// The areas above agents.
pub(crate) fn above() -> &'static dyn Above {
    *ABOVE
        .get()
        .expect("the areas above agents are installed at startup")
}
