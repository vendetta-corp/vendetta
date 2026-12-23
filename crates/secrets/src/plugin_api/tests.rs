//! Tests for secrets plugin declaration and policy evaluation APIs.

use super::{fake::Fake, *};
use std::sync::Mutex;
use vendetta_protocol::secrets::PluginReference;

#[derive(Default)]
struct Declares(Mutex<BTreeMap<String, Vec<PluginReference>>>);

impl Declared for Declares {
    fn declare(&self, plugin: &str, references: Vec<PluginReference>) -> Result<()> {
        self.0.lock().unwrap().insert(plugin.into(), references);
        Ok(())
    }
    fn read(
        &self,
        plugin: &str,
        reference: &SecretRef,
        _: Duration,
        _: &AtomicBool,
    ) -> Result<SecretValue> {
        let known = self.0.lock().unwrap();
        if known
            .get(plugin)
            .is_some_and(|list| list.iter().any(|r| r.reference == *reference))
        {
            Err(coded(ErrorCode::Pending, ""))
        } else {
            Err(coded(ErrorCode::NotFound, "not declared"))
        }
    }
}

fn call(
    fake: &Fake,
    declared: &Declares,
    plugin: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    serve(
        fake,
        declared,
        plugin,
        method,
        params,
        &AtomicBool::new(false),
    )
}

#[test]
fn a_plugin_saves_updates_and_reads_its_own_item() {
    let (fake, declared) = (Fake::default(), Declares::default());
    let saved = call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_save",
        json!({"vault": "local://MCP", "title": "brave", "fields": {"access_token": "a1"}}),
    )
    .unwrap();
    assert_eq!(saved["reference"], "local://MCP/brave");
    call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_update",
        json!({"reference": "local://MCP/brave", "fields": {"access_token": "a2"}}),
    )
    .unwrap();
    let read = call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_read",
        json!({"reference": "local://MCP/brave/access_token"}),
    )
    .unwrap();
    assert_eq!(read["value"], "a2");
}

#[test]
fn a_saved_item_is_named_whatever_its_provider_answered() {
    let fake = Fake {
        garbled: true,
        ..Fake::default()
    };
    let saved = call(
        &fake,
        &Declares::default(),
        "tools",
        "plugin_secret_save",
        json!({"vault": "local://tools", "title": "A", "fields": {"t": "1"}}),
    )
    .unwrap();
    assert_eq!(saved["reference"], "local://tools/A");
    assert_eq!(fake.items.lock().unwrap().len(), 1);
}

#[test]
fn a_save_no_reference_could_name_is_refused_before_anything_is_saved() {
    let (fake, declared) = (Fake::default(), Declares::default());
    // Each `%` is three bytes in a reference.
    let vault = format!("local://{}", "%25".repeat(200));
    let error = call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_save",
        json!({"vault": vault, "title": "%".repeat(200), "fields": {"t": "1"}}),
    )
    .unwrap_err();
    assert_eq!(code_of(&error), Some(ErrorCode::Failed), "{error:#}");
    assert!(fake.items.lock().unwrap().is_empty());
}

#[test]
fn a_save_to_an_existing_title_is_refused() {
    let (fake, declared) = (Fake::default(), Declares::default());
    let save = json!({"vault": "local://MCP", "title": "brave", "fields": {"t": "1"}});
    call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_save",
        save.clone(),
    )
    .unwrap();
    let error = call(&fake, &declared, "tools", "plugin_secret_save", save).unwrap_err();
    assert_eq!(code_of(&error), Some(ErrorCode::Exists));
}

#[test]
fn another_plugin_neither_updates_nor_reads_it() {
    let (fake, declared) = (Fake::default(), Declares::default());
    call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_save",
        json!({"vault": "local://MCP", "title": "brave", "fields": {"password": "p"}}),
    )
    .unwrap();
    let update = call(
        &fake,
        &declared,
        "webhooks",
        "plugin_secret_update",
        json!({"reference": "local://MCP/brave", "fields": {"password": "x"}}),
    )
    .unwrap_err();
    // Another plugin's item is not there for it, as `local-secrets` hides it.
    assert_eq!(code_of(&update), Some(ErrorCode::NotFound));
    let read = call(
        &fake,
        &declared,
        "webhooks",
        "plugin_secret_read",
        json!({"reference": "local://MCP/brave"}),
    )
    .unwrap_err();
    assert_eq!(
        code_of(&read),
        Some(ErrorCode::NotFound),
        "not declared: {read:#}"
    );
}

#[test]
fn a_declared_reference_waits_for_the_owners_confirmation() {
    let (fake, declared) = (Fake::default(), Declares::default());
    call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_references",
        json!({"references": [{"reference": "pass://Agents/brave", "owner": "mcp:brave"}]}),
    )
    .unwrap();
    let error = call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_read",
        json!({"reference": "pass://Agents/brave"}),
    )
    .unwrap_err();
    assert_eq!(code_of(&error), Some(ErrorCode::Pending));
}

#[test]
fn a_provider_without_update_holds_no_plugin_items() {
    // SAFETY: first in the test, before any thread; nextest runs one test per process.
    unsafe { std::env::set_var("VENDETTA_TEST_PLUGIN_PROVIDER_MS", "50") };
    let fake = Fake {
        plain: true,
        ..Default::default()
    };
    let declared = Declares::default();
    for vault in ["local://MCP", "pass://MCP"] {
        let error = call(
            &fake,
            &declared,
            "tools",
            "plugin_secret_save",
            json!({"vault": vault, "title": "x", "fields": {"t": "1"}}),
        )
        .unwrap_err();
        assert_eq!(code_of(&error), Some(ErrorCode::Unavailable), "{vault}");
        assert!(format!("{error:#}").contains("update"), "{error:#}");
    }
    let error = call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_save",
        json!({"vault": "nope://MCP", "title": "x", "fields": {"t": "1"}}),
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("no provider serves nope://"));
}

#[test]
fn malformed_calls_are_refused() {
    let (fake, declared) = (Fake::default(), Declares::default());
    for params in [
        json!({"vault": "local://", "title": "x", "fields": {"t": "1"}}),
        json!({"vault": "local://MCP/extra", "title": "x", "fields": {"t": "1"}}),
        json!({"vault": "MCP", "title": "x", "fields": {"t": "1"}}),
        json!({"vault": "local://MCP", "title": "x", "fields": {}}),
        json!({"vault": "local://MCP", "title": "", "fields": {"t": "1"}}),
    ] {
        assert!(
            call(
                &fake,
                &declared,
                "tools",
                "plugin_secret_save",
                params.clone()
            )
            .is_err(),
            "{params}"
        );
    }
}

/// A provider that declares a moment after the plugin asks.
struct Late<'a>(&'a Fake, std::sync::atomic::AtomicUsize);

impl Provide for Late<'_> {
    fn provider(&self, scheme: &str) -> Provider {
        if self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 3 {
            Provider::None
        } else {
            self.0.provider(scheme)
        }
    }
    fn call(
        &self,
        scheme: &str,
        method: &str,
        args: Value,
        on_behalf: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<Value> {
        self.0.call(scheme, method, args, on_behalf, stop)
    }
}

#[test]
fn a_read_waits_for_a_provider_that_declares_a_moment_later() {
    let (fake, declared) = (Fake::default(), Declares::default());
    let saved = call(
        &fake,
        &declared,
        "tools",
        "plugin_secret_save",
        json!({"vault": "local://MCP", "title": "brave", "fields": {"password": "p-1"}}),
    )
    .unwrap();
    let late = Late(&fake, Default::default());
    let read = serve(
        &late,
        &declared,
        "tools",
        "plugin_secret_read",
        json!({"reference": saved["reference"]}),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(read["value"], "p-1");
}

/// A provider that is enabled and takes `ticks` looks to declare, as a plugin
/// does on a cold start.
struct Slow<'a>(&'a Fake, std::sync::atomic::AtomicUsize, usize, Provider);

impl Provide for Slow<'_> {
    fn provider(&self, scheme: &str) -> Provider {
        if self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < self.2 {
            self.3
        } else {
            self.0.provider(scheme)
        }
    }
    fn call(
        &self,
        scheme: &str,
        method: &str,
        args: Value,
        on_behalf: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<Value> {
        self.0.call(scheme, method, args, on_behalf, stop)
    }
}

#[test]
fn a_save_waits_longer_for_an_enabled_provider_that_is_starting_than_for_none() {
    // SAFETY: first in the test, before any thread; nextest runs one test per process.
    unsafe {
        std::env::set_var("VENDETTA_TEST_PLUGIN_PROVIDER_MS", "50");
        std::env::set_var("VENDETTA_TEST_PLUGIN_STARTING_MS", "5000");
    }
    let (fake, declared) = (Fake::default(), Declares::default());
    let params = json!({"vault": "local://MCP", "title": "x", "fields": {"t": "1"}});
    let starting = Slow(&fake, Default::default(), 10, Provider::Starting);
    assert!(
        serve(
            &starting,
            &declared,
            "tools",
            "plugin_secret_save",
            params.clone(),
            &AtomicBool::new(false)
        )
        .is_ok(),
        "a starting provider is waited for"
    );
    let none = Slow(&fake, Default::default(), 10, Provider::None);
    let error = serve(
        &none,
        &declared,
        "tools",
        "plugin_secret_save",
        params,
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(code_of(&error), Some(ErrorCode::Unavailable));
}

#[test]
fn a_read_waits_for_provider_and_confirmation_within_its_one_wait() {
    // SAFETY: first in the test, before any thread; nextest runs one test per process.
    unsafe { std::env::set_var("VENDETTA_TEST_PLUGIN_STARTING_MS", "20000") };
    let (fake, declared) = (Fake::default(), Declares::default());
    let never = Slow(&fake, Default::default(), usize::MAX, Provider::Starting);
    let begun = std::time::Instant::now();
    let _ = serve(
        &never,
        &declared,
        "tools",
        "plugin_secret_read",
        json!({"reference": "local://MCP/x", "wait_ms": 300}),
        &AtomicBool::new(false),
    );
    assert!(
        begun.elapsed() < Duration::from_secs(2),
        "{:?}",
        begun.elapsed()
    );
    let stop = AtomicBool::new(true);
    let begun = std::time::Instant::now();
    let _ = serve(
        &never,
        &declared,
        "tools",
        "plugin_secret_save",
        json!({"vault": "local://MCP", "title": "x", "fields": {"t": "1"}}),
        &stop,
    );
    assert!(
        begun.elapsed() < Duration::from_secs(2),
        "{:?}",
        begun.elapsed()
    );
}
