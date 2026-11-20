//! What the admin has to share with people: each capability a person can take
//! through the admin (`vendetta instance --claude-login`, `--git`,
//! `--services`) is available only while the admin's plugins offer it now: the
//! Claude proxy's report, the git proxy's (whether it serves a host), and any
//! service a plugin shares with people. Elsewhere than the worker, the worker
//! is asked (`capabilities`).

use crate::people::instances::registry::Capability;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Offered {
    claude: bool,
    git: bool,
    services: bool,
}

/// Set in the worker, which reads its plugins' state itself.
static IN_WORKER: AtomicBool = AtomicBool::new(false);
/// A listing asks for each person's capabilities at once: read once a second.
const FRESH: Duration = Duration::from_secs(1);

/// The worker serves the live state from here on.
pub(crate) fn serve() {
    IN_WORKER.store(true, Ordering::Release);
}

/// Whether this process is the worker, which asks its plugins directly.
pub(crate) fn in_worker() -> bool {
    IN_WORKER.load(Ordering::Acquire)
}

/// What the proxies report (`claude_login`, `git_login`) and what services
/// people may call (`services::shared`) say the admin has: a service counts
/// by a method that does something, never one that only says what is offered.
fn from(proxy: &Value, git: &Value, shared: &Value) -> Offered {
    Offered {
        claude: proxy["plugin"] == "running",
        git: crate::git_proxy::serving(git),
        services: crate::people::shared_services::gives(shared),
    }
}

/// In the worker: its plugins' state now.
fn live() -> Offered {
    static KEPT: Mutex<Option<(Instant, Offered)>> = Mutex::new(None);
    if let Some((at, offered)) = *KEPT.lock().unwrap()
        && at.elapsed() < FRESH
    {
        return offered;
    }
    let offered = from(
        &crate::claude_proxy::status(),
        &crate::git_proxy::status(),
        &crate::plugins::services::shared(),
    );
    *KEPT.lock().unwrap() = Some((Instant::now(), offered));
    offered
}

/// `capabilities {}`: `{claude, git, services}`, what the admin has to give now.
pub(crate) fn status() -> Value {
    let offered = live();
    json!({"claude": offered.claude, "git": offered.git, "services": offered.services})
}

/// Outside the worker: as the worker says, once per process; none without one.
fn asked() -> Offered {
    static ASKED: Mutex<Option<Offered>> = Mutex::new(None);
    let mut asked = ASKED.lock().unwrap();
    *asked.get_or_insert_with(|| {
        let answer = vendetta_protocol::socket_path()
            .and_then(|socket| vendetta_protocol::Client::connect(&socket, "capabilities"))
            .and_then(|client| {
                client.call_timeout("capabilities", json!({}), Duration::from_secs(5))
            })
            .unwrap_or_default();
        Offered {
            claude: answer["claude"] == true,
            git: answer["git"] == true,
            services: answer["services"] == true,
        }
    })
}

/// Whether the admin has `capability` to give.
pub(super) fn available(capability: Capability) -> bool {
    let offered = if IN_WORKER.load(Ordering::Acquire) {
        live()
    } else {
        asked()
    };
    match capability {
        Capability::Claude => offered.claude,
        Capability::Git => offered.git,
        Capability::Services => offered.services,
        // Their Master runs on people's image, which `instance` builds.
        Capability::Master => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_offered_is_what_the_plugins_say_now() {
        let off = json!({"plugin": "unavailable"});
        let none = from(&off, &off, &Value::Null);
        assert_eq!(none, Offered::default());
        let proxy = json!({"plugin": "running", "source": {"present": true}});
        let git = json!({"plugin": "running", "source": {"hosts": ["git.example.dev"]}});
        let speech = json!({"services": [{"name": "speech", "methods": [
            {"name": "offer", "people": {"each": 2, "all": 4, "fill": true}},
            {"name": "transcribe", "people": {"each": 1, "all": 4}},
        ]}]});
        assert_eq!(
            from(&proxy, &git, &speech),
            Offered {
                claude: true,
                git: true,
                services: true
            }
        );
        // Git without Claude, and Claude without git.
        assert_eq!(
            from(&off, &git, &Value::Null),
            Offered {
                git: true,
                ..Offered::default()
            }
        );
        let no_hosts = json!({"plugin": "running", "source": {"hosts": []}});
        let nothing = json!({"services": [{"name": "speech", "methods": [
            {"name": "offer", "people": {"each": 2, "all": 4, "fill": true}},
        ]}]});
        assert_eq!(
            from(&proxy, &no_hosts, &nothing),
            Offered {
                claude: true,
                git: false,
                services: false
            }
        );
    }
}
