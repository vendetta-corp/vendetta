//! The app protocol's wire types (docs/app-protocol.md). Items marked
//! `#[typeshare]` generate the web client's `web/src/kit/wire.ts` and the iOS
//! kit's `Wire.swift`; `wire_types_are_current` fails while those are stale.
//!
//! The server derives what clients show (clean titles, question cards, plans,
//! button roles, links, and history match keys), so clients only render.
use serde::Serialize;

pub mod conversation;
pub mod frames;
pub mod live;
pub mod names;
pub mod people;
pub mod schema;
pub mod ui;
pub mod workers;

pub use frames::*;
pub use people::*;

mod cards;
mod common;
mod declared;
mod groups;
mod launch;
mod log;
mod marks;
mod messages;
mod overview;
mod progress;
mod session;
mod sharing;
mod tools;
mod topics;
mod voice;

pub use cards::*;
pub use common::*;
pub use declared::*;
pub use groups::*;
pub use launch::*;
pub use log::*;
pub use marks::*;
pub use messages::*;
pub use overview::*;
pub use progress::*;
pub use session::*;
pub use sharing::*;
pub use tools::*;
pub use topics::*;
pub use voice::*;
/// A frame of the given `type` with the value's fields.
pub fn frame<T: Serialize>(kind: &str, value: &T) -> serde_json::Value {
    let mut frame = serde_json::to_value(value).expect("wire types serialize");
    frame["type"] = kind.into();
    frame
}

/// The status symbol the router leads a topic name with, split from the rest.
pub fn parse_name(name: &str) -> (TopicState, &str) {
    let Some((symbol, rest)) = name.split_once(' ') else {
        return (TopicState::Unknown, name);
    };
    let state = match symbol {
        "⚠" => TopicState::Approval,
        "?" => TopicState::Question,
        "▶" => TopicState::Running,
        "◑" => TopicState::Limited,
        "✓" => TopicState::Idle,
        "◌" => TopicState::Starting,
        "▷" => TopicState::TeamWorking,
        "○" => TopicState::Unknown,
        "■" => TopicState::Exited,
        _ => return (TopicState::Unknown, name),
    };
    (state, rest)
}

/// A name as people read it: without Nerd Font icons, the `project / `
/// prefix, or a harness's title markers such as ✳ and spinner frames.
pub fn clean_title(name: &str, project: Option<&str>) -> String {
    let visible: String = name
        .chars()
        .filter(|c| !matches!(*c as u32, 0xE000..=0xF8FF | 0xF0000..))
        .collect();
    let mut title = visible.trim();
    if let Some(rest) = project.and_then(|project| {
        title
            .strip_prefix(project)
            .and_then(|rest| rest.strip_prefix(" / "))
    }) {
        title = rest;
    }
    loop {
        let mut chars = title.chars();
        match (chars.next(), chars.next()) {
            (Some(first), Some(' '))
                if matches!(first as u32, 0x2800..=0x28FF) || "✳✱✶✻✽*·•".contains(first) =>
            {
                title = chars.as_str();
            }
            _ => break,
        }
    }
    let title = title.trim_start();
    if title.is_empty() {
        name.trim().to_owned()
    } else {
        title.to_owned()
    }
}

/// Yes on a deletion confirms it; Cancel and No back out.
pub fn button_role(text: &str, data: &str) -> Option<ButtonRole> {
    let lower = text.to_lowercase();
    if data.starts_with("x:") && data.ends_with(":yes") {
        Some(ButtonRole::Destructive)
    } else if data.starts_with("q:") && (data.contains(":custom-") || data.contains(":note-")) {
        Some(ButtonRole::Reply)
    } else if lower == "cancel"
        || lower == "no"
        || data.ends_with(":no")
        || ((data.starts_with("a:") || data.starts_with("k:")) && data.ends_with(":deny"))
        || (data.starts_with("a:") && data.ends_with(":reject"))
    {
        Some(ButtonRole::Cancel)
    } else {
        None
    }
}

#[cfg(test)]
pub(crate) const WIRE_SOURCES: &[(&str, &str)] = &[
    ("common.rs", include_str!("common.rs")),
    ("marks.rs", include_str!("marks.rs")),
    ("cards.rs", include_str!("cards.rs")),
    ("progress.rs", include_str!("progress.rs")),
    ("messages.rs", include_str!("messages.rs")),
    ("sharing.rs", include_str!("sharing.rs")),
    ("declared.rs", include_str!("declared.rs")),
    ("topics.rs", include_str!("topics.rs")),
    ("tools.rs", include_str!("tools.rs")),
    ("voice.rs", include_str!("voice.rs")),
    ("session.rs", include_str!("session.rs")),
    ("launch.rs", include_str!("launch.rs")),
    ("overview.rs", include_str!("overview.rs")),
    ("log.rs", include_str!("log.rs")),
    ("groups.rs", include_str!("groups.rs")),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use typeshare_core::{
        context::{ParseContext, ParseFileContext},
        language::{CrateName, Language, Swift, TypeScript},
    };

    fn generate(language: &mut dyn Language) -> String {
        let mut combined = typeshare_core::parser::ParsedData::new(
            CrateName::from("vendetta_app_wire"),
            "lib.rs".into(),
            false,
        );
        for (file_name, source) in crate::WIRE_SOURCES {
            if let Some(parsed) = typeshare_core::parser::parse(
                &ParseContext::default(),
                ParseFileContext {
                    source_code: (*source).to_owned(),
                    crate_name: CrateName::from("vendetta_app_wire"),
                    file_name: (*file_name).into(),
                    file_path: format!("src/{file_name}").into(),
                },
            )
            .expect("wire types parse")
            {
                combined += parsed;
            }
        }
        let mut out = Vec::new();
        language
            .generate_types(&mut out, &Default::default(), combined)
            .expect("wire types generate");
        String::from_utf8(out).expect("generated text")
    }
    /// TypeScript string enums are runtime objects; the client compares plain
    /// strings, so each becomes a union of its values.
    fn string_unions(typescript: &str) -> String {
        let mut out = String::new();
        let mut lines = typescript.lines();
        while let Some(line) = lines.next() {
            let Some(name) = line
                .strip_prefix("export enum ")
                .and_then(|rest| rest.strip_suffix(" {"))
            else {
                out.push_str(line);
                out.push('\n');
                continue;
            };
            let mut values = Vec::new();
            for line in lines.by_ref() {
                if line == "}" {
                    break;
                }
                if let Some((_, value)) = line.split_once(" = ") {
                    values.push(value.trim_end_matches(',').to_owned());
                }
            }
            out.push_str(&format!("export type {name} = {};\n", values.join(" | ")));
        }
        out
    }

    fn mappings(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs
            .iter()
            .map(|(rust, other)| (rust.to_string(), other.to_string()))
            .collect()
    }

    /// Regenerates the clients' wire types; `UPDATE_WIRE=1` writes them.
    #[test]
    fn wire_types_are_current() {
        const HEADER: &str = "// Generated from crates/app-wire/src/lib.rs by its wire_types_are_current test; do not edit.\n";
        let mut swift = Swift {
            prefix: "Wire".into(),
            no_version_header: true,
            type_mappings: mappings(&[
                ("Millis", "Int64"),
                ("Seq", "UInt64"),
                ("Rev", "UInt64"),
                ("JsonObject", "[String: JSON]"),
            ]),
            default_decorators: vec!["Equatable".into(), "Sendable".into()],
            ..Default::default()
        };
        let mut typescript = TypeScript {
            no_version_header: true,
            type_mappings: mappings(&[
                ("Millis", "number"),
                ("Seq", "number"),
                ("Rev", "number"),
                ("JsonObject", "Record<string, unknown>"),
            ]),
            ..Default::default()
        };
        let root = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
        let outputs = [
            (
                root.join("web/src/kit/wire.ts"),
                format!("{HEADER}{}", string_unions(&generate(&mut typescript))),
            ),
            (
                root.join("ios/Packages/VendettaKit/Sources/VendettaKit/Wire.swift"),
                format!("{HEADER}{}", generate(&mut swift)),
            ),
        ];
        let update = vendetta_instance::var_os("UPDATE_WIRE").is_some();
        for (path, expected) in outputs {
            if update {
                std::fs::write(&path, &expected).unwrap();
            } else {
                let current = std::fs::read_to_string(&path).unwrap_or_default();
                assert!(
                    current == expected,
                    "{} is stale; run UPDATE_WIRE=1 cargo test -p vendetta-app-wire wire_types",
                    path.display()
                );
            }
        }
    }

    /// One left out would leave the clients types that name others they don't have.
    #[test]
    fn every_file_of_shared_types_is_generated_from() {
        let root = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("src");
        for file in std::fs::read_dir(root).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            let shares = path.extension().is_some_and(|end| end == "rs")
                && std::fs::read_to_string(&path)
                    .unwrap()
                    .contains("\n#[typeshare]\n");
            let listed = crate::WIRE_SOURCES
                .iter()
                .any(|(listed, _)| *listed == name);
            assert!(listed || !shares, "{name} is not in WIRE_SOURCES");
        }
    }

    #[test]
    fn sharing_types_keep_their_wire_shape() {
        let origin: Origin = serde_json::from_value(serde_json::json!({
            "kind": "person", "name": "Ana", "via": {"kind": "agent", "name": "Shopper"}}))
        .unwrap();
        assert_eq!(origin.kind, OriginKind::Person);
        for (code, reason) in [
            ("sharer_only", Refusal::SharerOnly),
            ("sandbox_busy", Refusal::Busy),
            ("not_git", Refusal::NotGit),
        ] {
            assert_eq!(Refusal::parse(&format!("{code}: x")), Some((reason, "x")));
        }
    }

    #[test]
    fn secret_cards_keep_their_wire_shape() {
        let card = serde_json::json!({
            "request": "r1", "access": "save", "expires_ms": 600000,
            "requester": {"name": "Release", "provider": "claude", "project": "vendetta"},
            "save": {"provider": "Proton Pass", "title": "Cloudflare deploy",
                     "fields": ["password"], "vault": "v1",
                     "vaults": [{"id": "v1", "name": "Agents"}, {"id": "v2", "name": "Work"}]},
            "reason": "deploy the site",
            "choices": [{"scope": "session", "label": "This session", "data": "k:t:session"},
                        {"scope": "once", "label": "Once", "data": "k:t:once"}],
            "deny": "k:t:deny",
            "decision": {"state": "allowed", "scope": "session", "vault": "Work"}});
        let parsed: SecretCard = serde_json::from_value(card.clone()).unwrap();
        assert_eq!(parsed.access, SecretAccess::Save);
        assert_eq!(parsed.choices[1].scope, SecretScope::Once);
        assert_eq!(
            parsed.decision.as_ref().unwrap().state,
            SecretState::Allowed
        );
        assert_eq!(serde_json::to_value(&parsed).unwrap(), card);
        let _ = (
            SecretState::Denied,
            SecretState::Expired,
            SecretState::Closed,
        );
        let _ = (
            SecretScope::Project,
            SecretScope::Always,
            SecretAccess::Read,
        );
        let _: Option<SecretItem> = None;
    }

    #[test]
    fn titles_drop_markers_icons_and_the_project() {
        assert_eq!(
            clean_title("vendetta / ✳ Fix it", Some("vendetta")),
            "Fix it"
        );
        assert_eq!(clean_title("\u{f121} ⠋ Build", None), "Build");
        assert_eq!(clean_title("Master", None), "Master");
        assert_eq!(clean_title("✳", None), "✳");
        assert_eq!(clean_title("other / x", Some("vendetta")), "other / x");
    }

    #[test]
    fn roles_mark_deletion_and_backing_out() {
        assert_eq!(button_role("Yes", "x:1:yes"), Some(ButtonRole::Destructive));
        assert_eq!(button_role("No", "x:1:no"), Some(ButtonRole::Cancel));
        assert_eq!(
            button_role("Cancel", "q:1:cancel-0"),
            Some(ButtonRole::Cancel)
        );
        assert_eq!(button_role("1", "q:1:0:pick-0:0"), None);
        assert_eq!(button_role("Deny", "k:1:deny"), Some(ButtonRole::Cancel));
        assert_eq!(
            button_role("Reject", "a:1:reject"),
            Some(ButtonRole::Cancel)
        );
        assert_eq!(button_role("Approve", "a:1:approve"), None);
        assert_eq!(
            button_role("Other / custom", "q:0123:0:custom-0"),
            Some(ButtonRole::Reply)
        );
        assert_eq!(
            button_role("Add / edit note", "q:0123:1:note-2"),
            Some(ButtonRole::Reply)
        );
        assert_eq!(button_role("Done", "q:0123:0:done-0"), None);
        assert_eq!(button_role("Once", "k:1:once"), None);
    }
}
