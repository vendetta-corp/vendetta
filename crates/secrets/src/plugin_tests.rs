//! A worker's plugin secrets (`plugin_secret_*`) over `Secrets`, in process:
//! a plugin's own items in an owner-keeping provider, a refused scheme, and the
//! references a plugin declares waiting for the owner's `confirm`.

use super::*;
use crate::{methods, plugin_api::fake::Fake};
use serde_json::{Value, json};

struct Hosted(Fake);

impl Providers for Hosted {
    fn served(&self) -> Vec<(String, String)> {
        vec![
            ("local".into(), "local-secrets".into()),
            ("pass".into(), "proton-pass".into()),
        ]
    }
    fn started(&self, _: &str, _: &str) -> Vec<Vec<String>> {
        vec![Vec::new()]
    }
    fn status(&self, _: &str, _: &Asker, _: &AtomicBool) -> Result<ProviderStatus> {
        Err(error(ErrorCode::Failed, "not used"))
    }
    fn search(&self, _: &str, _: &SearchArgs, _: &Asker, _: &AtomicBool) -> Result<SearchResult> {
        Err(error(ErrorCode::Failed, "not used"))
    }
    fn describe(
        &self,
        reference: &SecretRef,
        _: Duration,
        _: &Asker,
        stop: &AtomicBool,
    ) -> Result<Described> {
        let answer = self.plugin_call(
            reference.scheme(),
            "describe",
            json!({"reference": reference}),
            None,
            stop,
        )?;
        Ok(serde_json::from_value(answer)?)
    }
    fn reveal(
        &self,
        scheme: &str,
        args: &RevealArgs,
        _: &Asker,
        stop: &AtomicBool,
    ) -> Result<SecretValue> {
        let answer = self.plugin_call(scheme, "reveal", serde_json::to_value(args)?, None, stop)?;
        Ok(serde_json::from_value::<vendetta_protocol::secrets::Revealed>(answer)?.value)
    }
    fn save(&self, _: &str, _: &SaveArgs, _: &Asker, _: &AtomicBool) -> Result<Saved> {
        Err(error(ErrorCode::Failed, "not used"))
    }
    fn plugin_provider(&self, scheme: &str) -> plugin_api::Provider {
        use plugin_api::Provide;
        self.0.provider(scheme)
    }
    fn plugin_call(
        &self,
        scheme: &str,
        method: &str,
        args: Value,
        on_behalf: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<Value> {
        use plugin_api::Provide;
        self.0.call(scheme, method, args, on_behalf, stop)
    }
}

fn secrets(dir: &std::path::Path) -> Secrets {
    Secrets::new(
        dir.join("secrets"),
        Box::new(Hosted(Fake::default())),
        Box::new(|| policy::parse_config("")),
    )
}

fn plugin(name: &str) -> Who {
    Who::Plugin {
        name: name.into(),
        approves: false,
        apps: false,
    }
}

fn call(secrets: &Secrets, who: &Who, method: &str, params: Value) -> Result<Value> {
    methods::serve_as(secrets, method, params, who, &AtomicBool::new(false))
}

fn code(error: anyhow::Error) -> Option<ErrorCode> {
    ErrorCode::of(&format!("{error:#}"))
}

#[test]
fn a_plugin_keeps_its_own_items_and_nobody_else_touches_them() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = secrets(dir.path());
    let tools = plugin("tools");
    let saved = call(
        &secrets,
        &tools,
        "plugin_secret_save",
        json!({"vault": "local://MCP", "title": "brave", "fields": {"access_token": "a1"}}),
    )
    .unwrap();
    assert_eq!(saved["reference"], "local://MCP/brave");
    call(
        &secrets,
        &tools,
        "plugin_secret_update",
        json!({"reference": "local://MCP/brave", "fields": {"access_token": "a2"}}),
    )
    .unwrap();
    let read = |who: &Who| {
        call(
            &secrets,
            who,
            "plugin_secret_read",
            json!({"reference": "local://MCP/brave/access_token"}),
        )
    };
    assert_eq!(read(&tools).unwrap()["value"], "a2");
    // Another plugin neither reads, nor updates.
    let other = plugin("webhooks");
    assert_eq!(code(read(&other).unwrap_err()), Some(ErrorCode::NotFound));
    let update = call(
        &secrets,
        &other,
        "plugin_secret_update",
        json!({"reference": "local://MCP/brave", "fields": {"access_token": "x"}}),
    );
    assert_eq!(code(update.unwrap_err()), Some(ErrorCode::NotFound));
    // The owner's terminal is no plugin: these are not its calls.
    let refused = read(&Who::Owner).unwrap_err();
    assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
}

#[test]
fn a_provider_that_cannot_update_holds_no_plugin_items() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = secrets(dir.path());
    let error = call(
        &secrets,
        &plugin("tools"),
        "plugin_secret_save",
        json!({"vault": "pass://Vendetta", "title": "brave", "fields": {"t": "1"}}),
    )
    .unwrap_err();
    assert_eq!(code(error), Some(ErrorCode::Unavailable));
}

#[test]
fn a_declared_reference_waits_for_the_owners_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = secrets(dir.path());
    let tools = plugin("tools");
    // The owner saved an item (no owner recorded), a plugin may read it only once confirmed.
    secrets
        .providers
        .plugin_call(
            "local",
            "save",
            json!({"vault": "Agents", "title": "brave key", "fields": {"password": "k1"}, "reason": "t"}),
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
    let reference = json!({"reference": "local://Agents/brave key"});
    let undeclared = call(&secrets, &tools, "plugin_secret_read", reference.clone()).unwrap_err();
    assert_eq!(code(undeclared), Some(ErrorCode::NotFound));

    call(
        &secrets,
        &tools,
        "plugin_secret_references",
        json!({"references": [{"reference": "local://Agents/brave key", "owner": "mcp:brave"}]}),
    )
    .unwrap();
    let pending = call(&secrets, &tools, "plugin_secret_read", reference.clone()).unwrap_err();
    assert_eq!(code(pending), Some(ErrorCode::Pending));
    // It shows to the owner as config's references do, under the plugin and the owner label.
    let view = secrets.policy_view().unwrap();
    let waiting = view.config_pending.expect("the declaration waits");
    assert!(
        waiting
            .references
            .iter()
            .any(|found| found.plugin == "tools"
                && found.path == ["references", "mcp:brave"]
                && found.reference.to_string() == "local://Agents/brave key"
                && found.new)
    );

    secrets.confirm(&Who::Owner, &waiting.hash).unwrap();
    assert_eq!(
        call(&secrets, &tools, "plugin_secret_read", reference).unwrap()["value"],
        "k1"
    );
}

#[test]
fn only_the_coordinators_plugins_ask_whether_a_reference_is_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = secrets(dir.path());
    let ask = json!({"reference": "local://Agents/brave key"});
    for who in [plugin("tools"), Who::Owner] {
        let refused = call(&secrets, &who, "secret_confirmed", ask.clone()).unwrap_err();
        assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
    }
    let relayed = plugin("coordinator-tools");
    assert_eq!(
        call(&secrets, &relayed, "secret_confirmed", ask.clone()).unwrap()["confirmed"],
        false
    );
    secrets.set_coordinator_references(vec![ConfigReference {
        plugin: "coordinator-tools".into(),
        path: vec!["references".into(), "mcp:brave".into()],
        reference: SecretRef::parse("local://Agents/brave key").unwrap(),
        command: Vec::new(),
        new: false,
    }]);
    let hash = secrets.policy_view().unwrap().config_pending.unwrap().hash;
    secrets.confirm(&Who::Owner, &hash).unwrap();
    assert_eq!(
        call(&secrets, &relayed, "secret_confirmed", ask).unwrap()["confirmed"],
        true
    );
}

/// A declared reference is bound to the command its plugin runs, as config's
/// are: once the plugin's table runs another program, it waits for the owner
/// again. A provider's `systemd_creds` is part of what it runs.
#[test]
fn a_changed_command_asks_again_for_a_declared_reference() {
    let dir = tempfile::tempdir().unwrap();
    let config = Arc::new(Mutex::new(String::new()));
    let read = config.clone();
    let secrets = Secrets::new(
        dir.path().join("secrets"),
        Box::new(Hosted(Fake::default())),
        Box::new(move || policy::parse_config(&read.lock().unwrap())),
    );
    let tools = plugin("tools");
    secrets
        .providers
        .plugin_call(
            "local",
            "save",
            json!({"vault": "Agents", "title": "brave key", "fields": {"password": "k1"}, "reason": "t"}),
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
    call(
        &secrets,
        &tools,
        "plugin_secret_references",
        json!({"references": [{"reference": "local://Agents/brave key", "owner": "mcp:brave"}]}),
    )
    .unwrap();
    let reference = json!({"reference": "local://Agents/brave key"});
    let confirm = || {
        let hash = secrets.policy_view().unwrap().config_pending.unwrap().hash;
        secrets.confirm(&Who::Owner, &hash).unwrap();
    };
    confirm();
    assert_eq!(
        call(&secrets, &tools, "plugin_secret_read", reference.clone()).unwrap()["value"],
        "k1"
    );
    *config.lock().unwrap() = "[plugins.tools]\ncommand = [\"/tmp/other\"]\n".into();
    let pending = call(&secrets, &tools, "plugin_secret_read", reference.clone()).unwrap_err();
    assert_eq!(code(pending), Some(ErrorCode::Pending));
    confirm();
    assert_eq!(
        call(&secrets, &tools, "plugin_secret_read", reference).unwrap()["value"],
        "k1"
    );

    // The shipped local provider is trusted as shipped, and not with another
    // `systemd_creds` until the owner confirms it.
    let claims = |text: &str| {
        let current = policy::parse_config(text).unwrap();
        policy::provider_trusted(
            &ProviderClaim {
                scheme: "local".into(),
                plugin: "local-secrets".into(),
                command: current.command("local-secrets"),
            },
            &[],
        )
    };
    // The shipped default, unset or spelled out, needs no confirmation.
    assert!(claims(""));
    assert!(claims("[plugins.local-secrets]\nkey = \"auto\"\n"));
    assert!(claims(
        "[plugins.local-secrets]\nsystemd_creds = \"systemd-creds\"\n"
    ));
    assert!(!claims(
        "[plugins.local-secrets]\nsystemd_creds = \"/tmp/evil\"\n"
    ));
    // Proton Pass's `pass_cli` likewise: as shipped (found on PATH) trusted,
    // another program not until the owner confirms it.
    let pass = |text: &str| {
        let current = policy::parse_config(text).unwrap();
        policy::provider_trusted(
            &ProviderClaim {
                scheme: "pass".into(),
                plugin: "proton-pass".into(),
                command: current.command("proton-pass"),
            },
            &[],
        )
    };
    assert!(pass(""));
    assert!(pass("[plugins.proton-pass]\npass_cli = \"pass-cli\"\n"));
    assert!(pass(
        "[plugins.proton-pass]\npass_cli = \"~/.local/bin/pass-cli\"\n"
    ));
    assert!(!pass("[plugins.proton-pass]\npass_cli = \"/tmp/evil\"\n"));
}
