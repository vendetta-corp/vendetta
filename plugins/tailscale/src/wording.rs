//! What the owner reads about a name waiting for approval, or a public path
//! Funnel refused: a sentence (`note`) and the steps (`fix_steps`), the
//! tailnet policy among them, added to each such target of a report. The worker shows them as they
//! are, within its limits (docs/protocol.md, Tailscale).

use serde_json::{Value, json};

/// Where the owner defines and approves a service.
pub(crate) const ADMIN_CONSOLE: &str = "https://login.tailscale.com/admin/services";
/// Where the owner edits the tailnet policy.
pub(crate) const POLICY_FILE: &str = "https://login.tailscale.com/admin/acls/file";
/// The worker's limits on a note and a step's copy.
const NOTE_MAX: usize = 500;
const COPY_MAX: usize = 8 * 1024;

/// Every waiting target of `report` with its note and steps.
pub(crate) fn annotate(report: &mut Value) {
    let policy = policy(report).filter(|policy| policy.len() <= COPY_MAX);
    let machine = report["node"]["host"]
        .as_str()
        .and_then(|host| host.split('.').next())
        .filter(|machine| !machine.is_empty())
        .unwrap_or("this machine")
        .to_owned();
    let funnel = funnel_policy(report);
    for target in report["targets"].as_array_mut().into_iter().flatten() {
        let public = target["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("public:"));
        if public {
            if target["state"] == "unavailable" {
                let error = target["error"].as_str().unwrap_or("Funnel refused it");
                let note = format!(
                    "Funnel did not publish it: {error}. Allow Funnel for {machine}: add the \
                     funnel node attribute to the tailnet policy."
                );
                target["note"] = json!(clipped(note, NOTE_MAX));
                target["fix_steps"] = json!([
                    {"label": "Allow Funnel for this computer",
                     "detail": "Copies a policy snippet", "copy": funnel},
                    {"label": "Open the tailnet policy", "url": POLICY_FILE},
                ]);
            }
            continue;
        }
        if target["state"] != "waiting" {
            continue;
        }
        let service = target["service"].as_str().unwrap_or_default().to_owned();
        let bare = service.trim_start_matches("svc:").to_owned();
        let name = target["host"]
            .as_str()
            .filter(|host| !host.is_empty())
            .unwrap_or(&service)
            .to_owned();
        // A Service is defined by an admin before any host's advertisement of it
        // shows for approval (tailscale.com/kb/1552).
        let note = format!(
            "{name} is waiting for approval. First define {service} at {ADMIN_CONSOLE} \
             (Advertise, then Define a Service: name {bare}, endpoint tcp:443). Then approve \
             {machine} as its host there, or, once for every name, add the policy snippet to \
             the tailnet policy."
        );
        target["note"] = json!(clipped(note, NOTE_MAX));
        let mut steps = vec![
            json!({"label": "Define the service in Tailscale",
                   "detail": "Opens the admin console with the name filled in",
                   "url": format!("{ADMIN_CONSOLE}/new?name={bare}")}),
            json!({"label": "Approve this computer as its host", "url": ADMIN_CONSOLE}),
        ];
        if let Some(policy) = &policy {
            steps.push(json!({"label": "Or approve every name at once",
                              "detail": "Copies a policy snippet", "copy": policy}));
        }
        target["fix_steps"] = json!(steps);
    }
}

/// `text` cut to `max` characters.
fn clipped(text: String, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => text[..end].to_owned(),
        None => text,
    }
}

/// The tailnet policy's node attribute that lets this machine use Funnel:
/// by its first tag, else for every member's machines.
fn funnel_policy(report: &Value) -> String {
    let target = report["node"]["tags"]
        .as_array()
        .and_then(|tags| tags.first())
        .and_then(Value::as_str)
        .unwrap_or("autogroup:member");
    let target = serde_json::to_string(target).unwrap_or_default();
    format!("\"nodeAttrs\": [\n  {{\"target\": [{target}], \"attr\": [\"funnel\"]}}\n]")
}

/// The tailnet policy that approves this machine as every current name's host
/// and lets members reach them, to add once: `autoApprovers.services` for
/// each, and one grant. `None` without names or a tag.
pub(crate) fn policy(report: &Value) -> Option<String> {
    let tag = report["node"]["tags"]
        .as_array()
        .and_then(|tags| tags.first())
        .and_then(Value::as_str)?;
    let mut services: Vec<&str> = report["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|target| target["service"].as_str())
        .collect();
    services.sort_unstable();
    services.dedup();
    if services.is_empty() {
        return None;
    }
    let quoted = |text: &str| serde_json::to_string(text).unwrap_or_default();
    let approvers: Vec<String> = services
        .iter()
        .map(|service| format!("    {}: [{}]", quoted(service), quoted(tag)))
        .collect();
    let names: Vec<String> = services.iter().map(|service| quoted(service)).collect();
    Some(format!(
        "\"autoApprovers\": {{\n  \"services\": {{\n{}\n  }}\n}},\n\"grants\": [\n  {{\"src\": [\"autogroup:member\"], \"dst\": [{}], \"ip\": [\"tcp:443\"]}}\n]",
        approvers.join(",\n"),
        names.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> Value {
        json!({"host": "arch.t.ts.net", "tags": ["tag:server"], "ports": [443, 8744]})
    }

    fn target(state: &str) -> Value {
        json!({"id": "instance:ana", "port": 8744, "port_state": "served",
            "service": "svc:vendetta-ana", "host": "vendetta-ana.t.ts.net", "state": state})
    }

    #[test]
    fn a_waiting_name_says_how_to_approve_it() {
        let mut report =
            json!({"node": node(), "targets": [target("waiting"), target("answering")]});
        annotate(&mut report);
        let waiting = &report["targets"][0];
        assert_eq!(
            waiting["note"],
            format!(
                "vendetta-ana.t.ts.net is waiting for approval. First define svc:vendetta-ana at \
                 {ADMIN_CONSOLE} (Advertise, then Define a Service: name vendetta-ana, endpoint \
                 tcp:443). Then approve arch as its host there, or, once for every name, add the \
                 policy snippet to the tailnet policy."
            )
        );
        let steps = waiting["fix_steps"].as_array().unwrap();
        assert_eq!(
            steps[0]["url"],
            "https://login.tailscale.com/admin/services/new?name=vendetta-ana"
        );
        assert_eq!(steps[1]["url"], ADMIN_CONSOLE);
        assert_eq!(steps[2]["copy"], policy(&report).unwrap());
        // An answering name needs nothing.
        assert!(report["targets"][1].get("note").is_none());
        assert!(report["targets"][1].get("fix_steps").is_none());
        // Untagged: no policy, so no step to copy it.
        let mut untagged = json!({"node": {"host": "arch.t.ts.net", "tags": []},
                                  "targets": [target("waiting")]});
        annotate(&mut untagged);
        assert_eq!(
            untagged["targets"][0]["fix_steps"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn a_refused_public_path_says_how_to_allow_funnel() {
        let refused = json!({"id": "public:voice-elevenlabs:voice", "port": 8749,
            "port_state": "failed", "state": "unavailable",
            "error": "Funnel not available; \"funnel\" node attribute not set"});
        let served = json!({"id": "public:voice-elevenlabs:voice", "port": 8749,
            "port_state": "served", "state": "waiting"});
        let mut report = json!({"node": node(), "targets": [refused, served]});
        annotate(&mut report);
        let refused = &report["targets"][0];
        assert!(
            refused["note"]
                .as_str()
                .unwrap()
                .starts_with("Funnel did not publish it: Funnel not available;"),
            "{refused}"
        );
        assert_eq!(
            refused["fix_steps"][0]["copy"],
            "\"nodeAttrs\": [\n  {\"target\": [\"tag:server\"], \"attr\": [\"funnel\"]}\n]"
        );
        assert_eq!(refused["fix_steps"][1]["url"], POLICY_FILE);
        // Served and waiting to answer: no Service to approve.
        assert!(report["targets"][1].get("fix_steps").is_none());
        assert!(report["targets"][1].get("note").is_none());
        // Public paths name no Service, so the Services' policy leaves them out.
        assert_eq!(policy(&report), None);
        let untagged = json!({"node": {"host": "arch.t.ts.net", "tags": []}});
        assert!(funnel_policy(&untagged).contains("[\"autogroup:member\"]"));
    }

    #[test]
    fn a_long_note_is_clipped_to_the_workers_limit() {
        let mut long = target("waiting");
        long["service"] = json!(format!("svc:{}", "a".repeat(63)));
        long["host"] = json!(format!("{}.t.ts.net", "a".repeat(63)));
        let mut report = json!({"node": {"host": format!("{}.t.ts.net", "b".repeat(63)),
                                         "tags": ["tag:server"]}, "targets": [long]});
        annotate(&mut report);
        assert_eq!(
            report["targets"][0]["note"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            NOTE_MAX
        );
    }

    #[test]
    fn one_policy_snippet_covers_every_name() {
        let mut admin = target("answering");
        admin["id"] = json!("admin");
        admin["service"] = json!("svc:vendetta");
        let report = json!({"node": node(), "targets": [target("waiting"), admin,
            {"id": "instance:bo", "port": 8745, "state": "off"}]});
        let snippet = policy(&report).unwrap();
        assert_eq!(
            snippet,
            "\"autoApprovers\": {\n  \"services\": {\n    \"svc:vendetta\": [\"tag:server\"],\n    \"svc:vendetta-ana\": [\"tag:server\"]\n  }\n},\n\"grants\": [\n  {\"src\": [\"autogroup:member\"], \"dst\": [\"svc:vendetta\", \"svc:vendetta-ana\"], \"ip\": [\"tcp:443\"]}\n]"
        );
        let parsed: Value = serde_json::from_str(&format!("{{{snippet}}}")).unwrap();
        assert_eq!(parsed["grants"][0]["dst"][1], "svc:vendetta-ana");
        let mut untagged = report.clone();
        untagged["node"]["tags"] = json!([]);
        assert_eq!(policy(&untagged), None);
    }
}
