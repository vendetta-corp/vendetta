//! The areas above agents, as agents asks them ([`crate::agents::above`]).

use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use vendetta_protocol::rpc::projects::ProjectRecord;
use vendetta_protocol::rpc::workflows::Settings;

struct Areas;

impl crate::agents::above::Above for Areas {
    fn forget(&self, gone: &[String], processes: &[String]) {
        for key in gone {
            crate::people::peers::notes::forget(key);
        }
        // A deleted conversation's grants end with it.
        crate::secrets::worker().forget(|key| gone.iter().any(|deleted| deleted == key));
        crate::workflows::assigned::forget(|key| {
            gone.iter().chain(processes).any(|deleted| deleted == key)
        });
        // A declared agent whose conversation the owner deleted is paused,
        // and starts fresh when they start it again.
        let deleted: Vec<String> = gone.iter().chain(processes).cloned().collect();
        let _ = crate::projects::file::forget_conversations(&deleted);
    }

    fn pause(&self, keys: &[&str]) -> Result<Vec<(String, String)>> {
        crate::projects::file::pause(keys)
    }

    fn unpause(&self, paused: &[(String, String)], keys: &[String]) -> Result<()> {
        crate::projects::file::unpause(paused, keys)
    }

    fn declared(&self) -> Result<crate::agents::above::Declared> {
        let store = crate::projects::file::store()?;
        Ok(Box::new(move |key| {
            store
                .agents
                .iter()
                .any(|agent| agent.active() && agent.names(key))
        }))
    }

    fn project_name(&self, id: &str) -> Option<String> {
        crate::projects::registry::name_of(id)
    }

    fn launch_instructions(
        &self,
        provider: &str,
        project: &str,
        conversation: &str,
    ) -> Option<(Vec<String>, String)> {
        let named = crate::workflows::assigned::of(conversation, "");
        crate::workflows::launch::arguments(
            provider,
            project,
            &crate::workflows::launch::roles_of(conversation),
            named.as_deref(),
        )
    }

    fn carried(&self, conversation: &str, digest: &str) {
        crate::workflows::launch::carried(conversation, digest);
    }

    fn team_settings(&self, project: &str) -> Settings {
        crate::workflows::resolve::team_settings(project)
    }

    fn scoped_projects(&self) -> BTreeSet<String> {
        crate::workflows::resolve::scoped_projects()
    }

    fn app_address(&self) -> (Option<String>, Option<u16>) {
        crate::people::tailnet::ask_app_address()
    }

    fn launch_environment(
        &self,
        provider: &str,
        logins: &crate::agents::logins::Logins,
    ) -> Vec<String> {
        super::proxies::launch_environment(provider, logins)
    }

    fn host_login(&self) -> crate::base::logins::Login {
        super::proxies::host_login()
    }

    fn coordinator_login(&self) -> bool {
        crate::claude_proxy::available(crate::base::logins::Login::Coordinator)
    }

    fn launch_arguments(
        &self,
        provider: &str,
        logins: &crate::agents::logins::Logins,
    ) -> Vec<String> {
        super::proxies::launch_arguments(provider, logins)
    }
}

impl crate::people::above::Above for Areas {
    fn is_declared(&self, conversation: &str, process: &str) -> bool {
        crate::projects::file::is_declared(conversation, process)
    }

    fn forget_declared(&self, keys: &[String]) -> Result<()> {
        crate::projects::file::forget_conversations(keys)
    }

    fn claim_owner_resume(
        &self,
        keys: &[&str],
    ) -> Result<Option<crate::people::above::ResumeClaim>> {
        crate::projects::file::claim_owner_resume(keys)
    }

    fn settle_owner_resume(
        &self,
        claim: &crate::people::above::ResumeClaim,
        failed: Option<String>,
    ) -> Result<()> {
        crate::projects::file::settle_owner_resume(claim, failed)
    }

    fn mark_declared(&self, entries: &mut [Value]) {
        crate::projects::file::mark(entries);
    }

    fn merge_place(
        &self,
        place: &str,
        reported: &[ProjectRecord],
        repo: Option<&str>,
    ) -> Result<()> {
        crate::projects::registry::merge_place(place, reported, repo)
    }

    fn serve_workflows(
        &self,
        link: &crate::people::sandboxes::link::Link,
        payload: &Value,
    ) -> Option<Result<Value>> {
        crate::workflows::host::is_ask(payload)
            .then(|| crate::workflows::host::serve(link, payload))
    }
}

impl crate::update::above::Above for Areas {
    fn upload(&self, config: Option<PathBuf>, folder: &Path) -> Result<String> {
        super::coordinator::upload(config, folder)
    }

    fn fetch(&self, config: Option<PathBuf>, revision: &str, into: &Path) -> Result<()> {
        super::coordinator::fetch(config, revision, into)
    }

    fn report(
        &self,
        config: Option<PathBuf>,
        revision: &str,
        state: &str,
        error: Option<String>,
    ) -> Result<()> {
        super::coordinator::report(config, revision, state, error)
    }

    fn running(&self) -> Result<Option<crate::update::above::RunningWorker>> {
        super::notifications::running()
    }

    fn stop_running(&self) -> Result<()> {
        super::notifications::stop_running()
    }
}

/// Lets agents, people, and updates ask the areas above them: once, at startup.
pub(crate) fn install() {
    crate::agents::above::install(&Areas);
    crate::people::above::install(&Areas);
    crate::update::above::install(&Areas);
}
