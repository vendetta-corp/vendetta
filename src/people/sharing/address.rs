//! A person's one address and what makes it live (docs/dev/plans/sharing.md,
//! "Address"), from the exposing plugin's report on `instance:NAME` and
//! whether their endpoint answers. The plugin says how to fix a name
//! (`fix_steps`); without its steps, the state's own.

use serde_json::{Value, json};

/// A person's address as the apps show it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Address {
    /// `live`, `fix`, or `offline`.
    pub(crate) state: &'static str,
    pub(crate) url: String,
    pub(crate) fix: Option<Value>,
    /// The port address, while the state is `fix`.
    pub(crate) fallback: Option<String>,
}

impl Address {
    pub(crate) fn value(&self) -> Value {
        json!({"state": self.state, "url": self.url})
    }
}

fn web(url: &str) -> String {
    crate::people::members::system::web_url(url)
}

/// `display`'s address: `public_url` their own, `target` the exposing
/// plugin's on them (none without the plugin), `up` whether their endpoint
/// answers.
pub(crate) fn of(display: &str, public_url: &str, target: Option<&Value>, up: bool) -> Address {
    let own = web(public_url);
    let Some(target) = target else {
        return Address {
            state: if up { "live" } else { "offline" },
            url: own,
            fix: None,
            fallback: None,
        };
    };
    let service_url = target["service_url"].as_str().map(web);
    let port_url = target["port_url"].as_str().map(web);
    let named = service_url.clone().unwrap_or_else(|| own.clone());
    let state = target["state"].as_str().unwrap_or_default();
    if !up {
        return Address {
            state: "offline",
            url: named,
            fix: None,
            fallback: None,
        };
    }
    let until = port_url.as_deref().map(|url| {
        let bare = url
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/');
        format!("{display} can use {bare} until then; Connect a device shows it.")
    });
    match state {
        "answering" => Address {
            state: "live",
            url: named,
            fix: None,
            fallback: None,
        },
        "waiting" | "unavailable" => {
            let steps = match target["fix_steps"].as_array() {
                Some(steps) if !steps.is_empty() => steps.clone(),
                _ if state == "waiting" => {
                    vec![json!({"label": "Its name is waiting for approval"})]
                }
                _ => vec![json!({"label": "Its name can't be served",
                    "detail": target["error"].as_str().unwrap_or("unknown error")})],
            };
            let mut fix = json!({"title": format!("Fix {display}'s address"), "steps": steps});
            if let Some(until) = until {
                fix["note"] = json!(until);
            }
            Address {
                state: "fix",
                url: named,
                fix: Some(fix),
                fallback: port_url,
            }
        }
        // Served by port only: that is their address.
        _ => Address {
            state: "live",
            url: port_url.unwrap_or(own),
            fix: None,
            fallback: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(state: &str) -> Value {
        json!({"id": "instance:boris", "service": "svc:vendetta-boris", "state": state,
               "service_url": "wss://vendetta-boris.example.ts.net/v1",
               "port_url": "wss://host.example.ts.net:8745/v1",
               "error": "the name is taken"})
    }

    #[test]
    fn an_answering_name_is_live_and_shows_one_address() {
        let address = of(
            "Ana",
            "wss://host:8745/v1",
            Some(&target("answering")),
            true,
        );
        assert_eq!(address.state, "live");
        assert_eq!(address.url, "https://vendetta-boris.example.ts.net/");
        assert!(address.fix.is_none() && address.fallback.is_none());
    }

    #[test]
    fn a_waiting_name_says_how_to_fix_it_as_a_list() {
        let mut waiting = target("waiting");
        let steps = json!([{"label": "Define it", "url": "https://example.com/new"},
                           {"label": "Or every name at once", "copy": "{}"}]);
        waiting["fix_steps"] = steps.clone();
        let address = of("Boris", "wss://host:8745/v1", Some(&waiting), true);
        assert_eq!(address.state, "fix");
        assert_eq!(address.url, "https://vendetta-boris.example.ts.net/");
        let fix = address.fix.unwrap();
        assert_eq!(fix["title"], "Fix Boris's address");
        // The plugin's steps, as it gave them.
        assert_eq!(fix["steps"], steps);
        assert_eq!(
            fix["note"],
            "Boris can use host.example.ts.net:8745 until then; Connect a device shows it."
        );
        assert_eq!(
            address.fallback.as_deref(),
            Some("https://host.example.ts.net:8745/")
        );
        let unavailable = of(
            "Boris",
            "wss://host:8745/v1",
            Some(&target("unavailable")),
            true,
        );
        assert_eq!(
            unavailable.fix.unwrap()["steps"][0]["detail"],
            "the name is taken"
        );
        // Without the plugin's steps, the state's own.
        let plain = of(
            "Boris",
            "wss://host:8745/v1",
            Some(&target("waiting")),
            true,
        );
        assert_eq!(
            plain.fix.unwrap()["steps"],
            json!([{"label": "Its name is waiting for approval"}])
        );
    }

    #[test]
    fn a_stopped_endpoint_is_offline_at_the_address_it_would_have() {
        let address = of(
            "Cleo",
            "wss://host:8746/v1",
            Some(&target("waiting")),
            false,
        );
        assert_eq!(address.state, "offline");
        assert_eq!(address.url, "https://vendetta-boris.example.ts.net/");
        let plain = of("Cleo", "wss://host:8746/v1", None, true);
        assert_eq!(
            (plain.state, plain.url.as_str()),
            ("live", "https://host:8746/")
        );
    }
}
