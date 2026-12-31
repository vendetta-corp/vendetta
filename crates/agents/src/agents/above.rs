//! What agents asks of the areas above it (people, projects, workflows,
//! secrets, the proxies), which `vendetta-projects` registers at startup
//! ([`install`]).

use std::collections::BTreeSet;
use std::sync::OnceLock;
use vendetta_protocol::rpc::workflows::Settings;

pub trait Above: Send + Sync {
    /// Forgets what the areas above hold of deleted conversations `gone`,
    /// run by `processes`: notes, grants, and workflow roles.
    fn forget(&self, gone: &[String], processes: &[String]);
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
    /// The composed workflow text for a headless launch of `conversation` in
    /// `project`, passed to its keeper at start or resume.
    fn headless_instructions(&self, _project: &str, _conversation: &str) -> Option<String> {
        None
    }
    /// `conversation` launched carrying the instructions `digest` names.
    fn carried(&self, conversation: &str, digest: &str);
    /// The team settings that apply in `project`.
    fn team_settings(&self, project: &str) -> Settings;
    /// The folders on this host that projects start agents in.
    fn project_folders(&self) -> Vec<String> {
        Vec::new()
    }
    /// The projects with team settings of their own.
    fn scoped_projects(&self) -> BTreeSet<String>;
    /// What a launch of `provider` on the host takes from the proxies.
    fn launch_environment(
        &self,
        provider: &str,
        logins: &vendetta_base::logins::Logins,
    ) -> Vec<String>;
    /// Where the agents this worker starts on its host take their logins, as set.
    fn host_login(&self) -> vendetta_base::logins::Login;
    /// Whether they take `login` from this worker all the same.
    fn falls_back(&self, login: vendetta_protocol::LoginProvider) -> bool;
    /// `logins` of a start of `provider` here, without what placement rules
    /// deny of those in `fallen`, the ones that fell back.
    fn unfallen(
        &self,
        provider: &str,
        logins: vendetta_base::logins::Logins,
        fallen: &[vendetta_protocol::LoginProvider],
    ) -> vendetta_base::logins::Logins;
    /// Whether the coordinator said it has no `login`.
    fn coordinator_lacks(&self, login: vendetta_protocol::LoginProvider) -> bool;
    /// Whether the coordinator's proxy serves its logins now.
    fn coordinator_login(&self) -> bool;
    /// What an agent `provider` starts here with takes of `launch_environment`
    /// that says whose models it lists: it changes nothing, and a sandbox's
    /// says what its image does. agy's reads take theirs themselves.
    fn models_environment(
        &self,
        provider: &str,
        logins: &vendetta_base::logins::Logins,
    ) -> Vec<String>;
    fn launch_arguments(
        &self,
        provider: &str,
        logins: &vendetta_base::logins::Logins,
    ) -> Vec<String>;
    /// Refuses a launch of `provider` that could only wait at its sign-in.
    fn launch_ready(&self, provider: &str) -> anyhow::Result<()>;
    /// Whether `provider` may be the default harness: one that would start.
    fn default_ready(&self, provider: &str) -> bool;
}

static ABOVE: OnceLock<&'static dyn Above> = OnceLock::new();

/// Registers the areas above: once, before agents asks them anything. A
/// second registration panics.
pub fn install(above: &'static dyn Above) {
    assert!(
        ABOVE.set(above).is_ok(),
        "the areas above agents are installed once"
    );
}

/// The areas above agents.
pub fn above() -> &'static dyn Above {
    *ABOVE
        .get()
        .expect("the areas above agents are installed at startup")
}

/// The areas above, once installed: none in a crate's own tests.
pub fn installed() -> Option<&'static dyn Above> {
    ABOVE.get().copied()
}

/// The project whose reminders are off in [`stand_in`]'s answers.
pub const UNREMINDED: &str = "unreminded";

/// What the areas above answer in the tests of the crates below the binary,
/// where none is linked: nothing declared, no workflows or project names, the
/// host's own logins. Only tests install it; each test may call it.
pub fn stand_in() {
    struct None_;
    impl Above for None_ {
        fn forget(&self, _: &[String], _: &[String]) {}
        fn project_name(&self, _: &str) -> Option<String> {
            None
        }
        fn launch_instructions(&self, _: &str, _: &str, _: &str) -> Option<(Vec<String>, String)> {
            None
        }
        fn carried(&self, _: &str, _: &str) {}
        fn team_settings(&self, project: &str) -> Settings {
            let mut settings = Settings::default();
            if project == UNREMINDED {
                settings.remind_after = Some(vendetta_protocol::rpc::workflows::Origin {
                    value: "off".into(),
                    from: String::new(),
                });
            }
            settings
        }
        fn scoped_projects(&self) -> BTreeSet<String> {
            BTreeSet::new()
        }
        fn launch_environment(&self, _: &str, _: &vendetta_base::logins::Logins) -> Vec<String> {
            Vec::new()
        }
        fn models_environment(&self, _: &str, _: &vendetta_base::logins::Logins) -> Vec<String> {
            Vec::new()
        }
        fn host_login(&self) -> vendetta_base::logins::Login {
            vendetta_base::logins::Login::Own
        }
        fn falls_back(&self, _: vendetta_protocol::LoginProvider) -> bool {
            false
        }
        fn unfallen(
            &self,
            _: &str,
            logins: vendetta_base::logins::Logins,
            _: &[vendetta_protocol::LoginProvider],
        ) -> vendetta_base::logins::Logins {
            logins
        }
        fn coordinator_lacks(&self, _: vendetta_protocol::LoginProvider) -> bool {
            false
        }
        fn coordinator_login(&self) -> bool {
            false
        }
        fn launch_arguments(&self, _: &str, _: &vendetta_base::logins::Logins) -> Vec<String> {
            Vec::new()
        }
        fn launch_ready(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn default_ready(&self, _: &str) -> bool {
            true
        }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| install(&None_));
}
