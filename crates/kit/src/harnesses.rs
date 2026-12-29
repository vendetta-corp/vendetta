//! The harnesses an app knows, from its snapshot and `harnesses` events, as
//! the bindings pass them: the wire's JSON list.
use vendetta_app_wire::Harness;

/// A JSON list of harnesses; an entry it cannot read is left out, and text
/// that is not a list reads as none.
pub fn read(json: &str) -> Vec<Harness> {
    serde_json::from_str::<Vec<serde_json::Value>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect()
}

/// Whether `provider` declares the `headless` capability.
pub fn supports_headless(harnesses: &[Harness], provider: Option<&str>) -> bool {
    let Some(provider) = provider else {
        return false;
    };
    harnesses
        .iter()
        .find(|h| h.id == provider)
        .is_some_and(|h| h.capabilities.iter().any(|c| c == "headless"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_entries_it_can_and_nothing_from_other_text() {
        let read = super::read(
            r#"[{"id": "alpha", "name": "Alpha", "capabilities": ["launch"], "efforts": [],
                 "launchable": true, "running": true}, {"id": 3}]"#,
        );
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].name, "Alpha");
        assert!(super::read("").is_empty());
        assert!(super::read("{}").is_empty());
    }
}
