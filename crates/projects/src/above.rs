//! What agents and people ask of the areas above them ([`vendetta_agents::agents::above`],
//! [`vendetta_people::people::above`]), answered here: the binary registers it at startup
//! ([`install`]).

use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeSet;
use vendetta_protocol::rpc::projects::ProjectRecord;
use vendetta_protocol::rpc::workflows::Settings;

struct Areas;

impl vendetta_agents::agents::above::Above for Areas {
    fn forget(&self, gone: &[String], processes: &[String]) {
        for key in gone {
            vendetta_people::people::peers::notes::forget(key);
        }
        // A deleted conversation's grants end with it.
        vendetta_people::secrets::worker().forget(|key| gone.iter().any(|deleted| deleted == key));
        crate::workflows::assigned::forget(|key| {
            gone.iter().chain(processes).any(|deleted| deleted == key)
        });
    }

    fn project_folders(&self) -> Vec<String> {
        use vendetta_protocol::rpc::projects::CheckoutState;
        let records = crate::projects::registry::records().unwrap_or_default();
        let checkouts = records.into_iter().flat_map(|record| record.checkouts);
        let there = checkouts
            .filter(|checkout| checkout.own_host() && checkout.state == CheckoutState::Present)
            .map(|checkout| checkout.path);
        let kept = crate::projects::colors::folders().unwrap_or_default();
        there
            .chain(kept.into_iter().map(|(_, folder)| folder))
            .collect()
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

    fn headless_instructions(&self, project: &str, conversation: &str) -> Option<String> {
        let named = crate::workflows::assigned::of(conversation, "");
        crate::workflows::launch::text(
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

    fn launch_environment(
        &self,
        provider: &str,
        logins: &vendetta_base::logins::Logins,
    ) -> Vec<String> {
        vendetta_people::proxies::launch_environment(provider, logins)
    }

    fn models_environment(
        &self,
        provider: &str,
        logins: &vendetta_base::logins::Logins,
    ) -> Vec<String> {
        vendetta_people::proxies::models_environment(provider, logins)
    }

    fn host_login(&self) -> vendetta_base::logins::Login {
        vendetta_people::proxies::host_login()
    }

    fn falls_back(&self, login: vendetta_protocol::LoginProvider) -> bool {
        vendetta_people::proxies::falls_back(login)
    }

    fn unfallen(
        &self,
        provider: &str,
        logins: vendetta_base::logins::Logins,
        fallen: &[vendetta_protocol::LoginProvider],
    ) -> vendetta_base::logins::Logins {
        crate::rules::unfallen_here(provider, logins, fallen)
    }

    fn coordinator_lacks(&self, login: vendetta_protocol::LoginProvider) -> bool {
        vendetta_people::claude_proxy::coordinator_lacks(login)
    }

    fn coordinator_login(&self) -> bool {
        vendetta_people::claude_proxy::available(vendetta_base::logins::Login::Coordinator)
    }

    fn launch_arguments(
        &self,
        provider: &str,
        logins: &vendetta_base::logins::Logins,
    ) -> Vec<String> {
        vendetta_people::proxies::launch_arguments(provider, logins)
    }

    fn launch_ready(&self, provider: &str) -> anyhow::Result<()> {
        vendetta_people::proxies::launch_ready(provider)
    }
    fn default_ready(&self, provider: &str) -> bool {
        vendetta_people::proxies::default_ready(provider)
    }
}

impl vendetta_people::people::above::Above for Areas {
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
        link: &vendetta_people::people::sandboxes::link::Link,
        payload: &Value,
    ) -> Option<Result<Value>> {
        crate::workflows::host::is_ask(payload)
            .then(|| crate::workflows::host::serve(link, payload))
    }

    fn check_start(
        &self,
        place: &str,
        provider: &str,
        login: Option<vendetta_protocol::rpc::launch::LoginPick>,
    ) -> Result<()> {
        crate::rules::resolve(place, provider, login).map(drop)
    }
}

/// Lets agents and people ask the areas above them: once, at startup, or in
/// a test, which may call it again.
pub fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        vendetta_agents::agents::above::install(&Areas);
        vendetta_people::people::above::install(&Areas);
    });
}
