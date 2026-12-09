//! The areas above agents, as agents asks them ([`crate::agents::above`]).

use anyhow::Result;
use std::collections::BTreeSet;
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
        crate::plugins::tailnet::ask_app_address()
    }

    fn launch_environment(
        &self,
        provider: &str,
        logins: &crate::agents::logins::Logins,
    ) -> Vec<String> {
        super::proxies::launch_environment(provider, logins)
    }

    fn launch_arguments(
        &self,
        provider: &str,
        logins: &crate::agents::logins::Logins,
    ) -> Vec<String> {
        super::proxies::launch_arguments(provider, logins)
    }
}

/// Lets agents ask the areas above it: once, at startup.
pub(crate) fn install() {
    crate::agents::above::install(&Areas);
}
