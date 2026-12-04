use super::Rendered;
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

pub(crate) const FLAG: u64 = 1 << 15;
pub(crate) const MAX_TEXT_UNITS: usize = 4000;
pub(crate) const AGENT_MARKER: &str = "-# Vendetta · Agent panel";
pub(crate) const DASHBOARD_MARKER: &str = "-# Vendetta · Control dashboard";
pub(crate) const VIEW_MARKER: &str = "-# Vendetta · Dashboard view";
pub(crate) const INACTIVE_MARKER: &str = "-# Vendetta · Inactive dashboard";
pub(crate) const QUESTION_MARKER: &str = "-# Vendetta · Question";

pub(crate) fn text(value: impl Into<String>) -> Value {
    json!({"type": 10, "content": value.into()})
}

pub(crate) fn container(children: Vec<Value>, accent: Option<u32>) -> Value {
    let mut value = json!({"type": 17, "components": children});
    if let Some(accent) = accent {
        value["accent_color"] = json!(accent);
    }
    value
}

pub(crate) fn message(components: Vec<Value>) -> Rendered {
    Rendered {
        payload: json!({
            "components": components,
            "flags": FLAG | 4,
            "allowed_mentions": {"parse": []},
        }),
    }
}

// Bound both structural traversal and text allocation before returning any result.
// Unknown component types fail closed rather than concealing text or controls.
#[derive(Default)]
struct Budget {
    nodes: usize,
    units: usize,
}

impl Budget {
    fn visit(&mut self, value: &Value, depth: usize) -> Result<u64> {
        self.nodes += 1;
        ensure!(
            depth <= 8 && self.nodes <= 40,
            "component tree exceeds bounds"
        );
        let kind = value["type"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("missing component type"))?;
        ensure!(matches!(kind, 1..=14 | 17), "unsupported message component");
        ensure!(kind != 4, "modal input in message");
        if kind == 10 {
            let content = value["content"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("missing visible text"))?;
            let remaining = MAX_TEXT_UNITS - self.units;
            let units = content.encode_utf16().take(remaining + 1).count();
            ensure!(units <= remaining, "visible text exceeds bounds");
            self.units += units;
        }
        if !matches!(kind, 1 | 9 | 17) {
            ensure!(
                value.get("components").is_none(),
                "unexpected nested components"
            );
        }
        if kind != 9 {
            ensure!(value.get("accessory").is_none(), "unexpected accessory");
        }
        Ok(kind)
    }
}

fn children(value: &Value) -> Result<&Vec<Value>> {
    value["components"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing component children"))
}

/// The parent `nodes` gives a section's accessory.
pub(crate) const ACCESSORY: u64 = u64::MAX;

/// Each node of `message`'s components, depth first, a section's accessory (a
/// button or thumbnail) after its children: at most 40. `admit` sees each with
/// its type, its parent's (0 at the top, [`ACCESSORY`]), and its depth, before
/// its children are read; none when it refuses one.
pub(crate) fn nodes<'a>(
    message: &'a Value,
    mut admit: impl FnMut(&'a Value, u64, u64, usize) -> bool,
) -> Option<Vec<&'a Value>> {
    type Admit<'a, 'f> = &'f mut dyn FnMut(&'a Value, u64, u64, usize) -> bool;
    fn walk<'a>(
        node: &'a Value,
        parent: u64,
        depth: usize,
        admit: Admit<'a, '_>,
        out: &mut Vec<&'a Value>,
    ) -> Option<()> {
        let kind = node["type"].as_u64()?;
        if out.len() >= 40 || !admit(node, kind, parent, depth) {
            return None;
        }
        out.push(node);
        if matches!(kind, 1 | 9 | 17) {
            for child in node["components"].as_array()? {
                walk(child, kind, depth + 1, admit, out)?;
            }
        }
        if kind == 9
            && let Some(accessory) = node.get("accessory")
        {
            if !matches!(accessory["type"].as_u64(), Some(2 | 11)) {
                return None;
            }
            walk(accessory, ACCESSORY, depth + 1, admit, out)?;
        }
        Some(())
    }
    let mut out = Vec::new();
    for node in message["components"].as_array()? {
        walk(node, 0, 0, &mut admit, &mut out)?;
    }
    Some(out)
}

pub(crate) fn text_content(message: &Value) -> Option<String> {
    if message["flags"].as_u64().unwrap_or(0) & FLAG == 0 {
        return message["content"]
            .as_str()
            .filter(|text| text.encode_utf16().take(MAX_TEXT_UNITS + 1).count() <= MAX_TEXT_UNITS)
            .map(str::to_owned);
    }
    let mut budget = Budget::default();
    let blocks: Vec<&str> = nodes(message, |node, _, _, depth| {
        budget.visit(node, depth).is_ok()
    })?
    .into_iter()
    .filter(|node| node["type"] == 10)
    .map(|node| node["content"].as_str().unwrap())
    .collect();
    (!blocks.is_empty()).then(|| blocks.join("\n"))
}

fn strip(value: &Value, depth: usize, budget: &mut Budget) -> Result<Vec<Value>> {
    let kind = budget.visit(value, depth)?;
    if matches!(kind, 1 | 9 | 17) {
        let mut kept = Vec::new();
        for child in children(value)? {
            kept.extend(strip(child, depth + 1, budget)?);
        }
        let accessory = if let Some(accessory) = value.get("accessory") {
            ensure!(
                matches!(accessory["type"].as_u64(), Some(2 | 11)),
                "invalid section accessory"
            );
            strip(accessory, depth + 1, budget)?.pop()
        } else {
            None
        };
        if kind == 1 {
            ensure!(kept.is_empty(), "visible content inside action row");
            return Ok(Vec::new());
        }
        if kind == 9 && accessory.is_none() {
            return Ok(kept);
        }
        if kept.is_empty() {
            ensure!(accessory.is_none(), "section would lose its media");
            return Ok(Vec::new());
        }
        let mut result = json!({"type": kind, "components": kept});
        if let Some(accessory) = accessory {
            result["accessory"] = accessory;
        }
        for key in ["accent_color", "spoiler"] {
            if let Some(field) = value.get(key) {
                ensure!(
                    field.is_boolean() || field.is_number() || field.is_null(),
                    "invalid component metadata"
                );
                result[key] = field.clone();
            }
        }
        return Ok(vec![result]);
    }
    if matches!(kind, 2..=8) {
        return Ok(Vec::new());
    }
    let keys: &[&str] = match kind {
        10 => &["content"],
        11 => &["media", "description", "spoiler"],
        12 => &["items"],
        13 => &["file", "spoiler"],
        14 => &["divider", "spacing"],
        _ => bail!("unsupported message component"),
    };
    let mut result = json!({"type": kind});
    for key in keys {
        if let Some(field) = value.get(*key) {
            bounded_media(field, 0, &mut 0)?;
            result[*key] = field.clone();
        }
    }
    Ok(vec![result])
}

// Receipt media metadata is preserved, but never permits arbitrary deep JSON or
// nested component trees to ride through a nominally leaf component.
fn bounded_media(value: &Value, depth: usize, nodes: &mut usize) -> Result<()> {
    *nodes += 1;
    ensure!(depth <= 4 && *nodes <= 256, "media metadata exceeds bounds");
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                ensure!(
                    !matches!(key.as_str(), "components" | "accessory" | "custom_id"),
                    "controls in media metadata"
                );
                bounded_media(field, depth + 1, nodes)?;
            }
        }
        Value::Array(fields) => {
            for field in fields {
                bounded_media(field, depth + 1, nodes)?;
            }
        }
        Value::String(text) => ensure!(text.len() <= 16_000, "media metadata exceeds bounds"),
        _ => {}
    }
    Ok(())
}

pub(crate) fn without_controls(message: &Value) -> Result<Vec<Value>> {
    if message["flags"].as_u64().unwrap_or(0) & FLAG == 0 {
        return Ok(Vec::new());
    }
    let mut budget = Budget::default();
    let mut result = Vec::new();
    for value in children(message)? {
        result.extend(strip(value, 0, &mut budget)?);
    }
    ensure!(!result.is_empty(), "refusing to blank a V2 message");
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `text_content` reads of any Components V2 message, and every
    /// shape it refuses rather than return part of its text.
    #[test]
    fn text_content_reads_any_message_within_its_bounds() {
        let read = |components: Vec<Value>| text_content(&message(components).payload);
        let button = || json!({"type": 2, "custom_id": "q:a", "style": 1});
        let nest = |mut value: Value, times: usize| {
            for _ in 0..times {
                value = container(vec![value], None);
            }
            value
        };
        for (components, text) in [
            // Any parent, children before a section's accessory, every type
            // but a modal's input.
            (
                vec![
                    container(vec![container(vec![self::text("a")], None)], None),
                    json!({"type": 1, "components": [self::text("b"), button()]}),
                    json!({"type": 9, "components": [self::text("c")], "accessory": button()}),
                    json!({"type": 9, "components": [self::text("d")]}),
                    json!({"type": 9, "components": [], "accessory": {"type": 11}}),
                    json!({"type": 1, "components": []}),
                ]
                .into_iter()
                .chain([3, 5, 6, 7, 8, 11, 12, 13, 14].map(|kind| json!({"type": kind})))
                .collect(),
                "a
b
c
d",
            ),
            (vec![nest(self::text("deep"), 8)], "deep"),
        ] {
            assert_eq!(
                read(components.clone()).as_deref(),
                Some(text),
                "{components:?}"
            );
        }
        assert_eq!(read(vec![button()]), None, "no text");
        for components in [
            vec![nest(self::text("deep"), 9)],
            (0..41).map(|_| self::text("x")).collect(),
            vec![self::text("x".repeat(MAX_TEXT_UNITS - 1)), self::text("yz")],
            vec![self::text("x"), json!({"type": 4})],
            vec![self::text("x"), json!({"type": 15})],
            vec![self::text("x"), json!({"type": 16})],
            vec![self::text("x"), json!({"content": "x"})],
            vec![json!({"type": 10})],
            vec![json!({"type": 10, "content": 1})],
            vec![json!({"type": 12, "components": []}), self::text("x")],
            vec![json!({"type": 10, "content": "x", "accessory": button()})],
            vec![json!({"type": 17, "components": [self::text("x")], "accessory": button()})],
            vec![json!({"type": 9, "components": [self::text("x")], "accessory": self::text("y")})],
            vec![json!({"type": 9, "components": [self::text("x")], "accessory": null})],
            vec![json!({"type": 17, "content": "x"}), self::text("x")],
        ] {
            assert_eq!(read(components.clone()), None, "{components:?}");
        }
    }

    #[test]
    fn cleanup_preserves_question_text_and_media_but_removes_deep_controls() {
        let gallery = json!({"type": 12, "items": [{
            "media": {"url": "attachment://image.png"}, "description": "not visible text"
        }]});
        let thumbnail = json!({"type": 11, "media": {"url": "attachment://thumb.png"}});
        let original = message(vec![container(
            vec![
                json!({"type": 9, "components": [text("Choose **literally**")],
                "accessory": {"type": 2, "custom_id": "q:guarded", "label": "hidden label", "style": 2}}),
                container(
                    vec![
                        text("Keep the full question."),
                        json!({"type": 1, "components": [{"type": 3, "custom_id": "vendetta:select",
                    "options": [{"label": "hidden option", "value": "hidden value"}]}]}),
                    ],
                    None,
                ),
                json!({"type": 9, "components": [text("Image context")], "accessory": thumbnail}),
                gallery.clone(),
                text(QUESTION_MARKER),
            ],
            Some(0xF59E0B),
        )]);
        let before = text_content(&original.payload).unwrap();
        assert_eq!(
            before,
            format!(
                "Choose **literally**\nKeep the full question.\nImage context\n{QUESTION_MARKER}"
            )
        );
        let cleaned = message(without_controls(&original.payload).unwrap());
        assert_eq!(text_content(&cleaned.payload).unwrap(), before);
        fn inspect(
            value: &Value,
            gallery: &Value,
            saw_gallery: &mut bool,
            saw_thumbnail: &mut bool,
        ) {
            assert!(!matches!(value["type"].as_u64(), Some(1..=8)));
            if value["type"] == 12 {
                assert_eq!(value, gallery);
                *saw_gallery = true;
            }
            if value["type"] == 11 {
                assert_eq!(value["media"]["url"], "attachment://thumb.png");
                *saw_thumbnail = true;
            }
            if let Some(children) = value["components"].as_array() {
                for child in children {
                    inspect(child, gallery, saw_gallery, saw_thumbnail);
                }
            }
            if let Some(accessory) = value.get("accessory") {
                inspect(accessory, gallery, saw_gallery, saw_thumbnail);
            }
        }
        let (mut saw_gallery, mut saw_thumbnail) = (false, false);
        inspect(
            &cleaned.payload,
            &gallery,
            &mut saw_gallery,
            &mut saw_thumbnail,
        );
        assert!(saw_gallery && saw_thumbnail);
        assert_eq!(
            json!(without_controls(&cleaned.payload).unwrap()),
            cleaned.payload["components"]
        );
    }

    #[test]
    fn extraction_and_cleanup_fail_closed_without_partial_text() {
        let mut deep = text("Do not return a partial question");
        for _ in 0..10 {
            deep = container(vec![deep], None);
        }
        for values in [
            vec![text("prefix"), deep],
            (0..41).map(|_| text("text")).collect(),
            vec![text("x".repeat(MAX_TEXT_UNITS + 1))],
            vec![text("prefix"), json!({"type": 99, "content": "unknown"})],
            vec![json!({"type": 10, "content": "visible", "components": [text("hidden")]})],
        ] {
            let original = message(values);
            let unchanged = original.payload.clone();
            assert!(text_content(&original.payload).is_none());
            assert!(without_controls(&original.payload).is_err());
            assert_eq!(original.payload, unchanged);
        }
        assert!(
            without_controls(
                &message(vec![json!({"type": 1, "components": [
                    {"type": 2, "custom_id": "q:guarded", "style": 2}
                ]})])
                .payload
            )
            .is_err()
        );
    }

    #[test]
    fn native_bounds_and_historical_text_are_readable() {
        let boundary = "🦀".repeat(MAX_TEXT_UNITS / 2);
        let original = message(vec![text(&boundary)]);
        assert_eq!(
            text_content(&original.payload).as_deref(),
            Some(boundary.as_str())
        );
        assert!(without_controls(&original.payload).is_ok());
        let forty = message((0..40).map(|_| text("x")).collect());
        assert_eq!(
            text_content(&forty.payload).unwrap(),
            vec!["x"; 40].join("\n")
        );
        assert!(without_controls(&forty.payload).is_ok());
        let legacy = json!({"content": "old question", "components": [
            {"type": 1, "components": [{"type": 2, "label": "not question text"}]}
        ]});
        assert_eq!(text_content(&legacy).as_deref(), Some("old question"));
        assert!(without_controls(&legacy).unwrap().is_empty());
        let mut rich = original.payload;
        rich["content"] = json!("stale legacy content");
        assert_eq!(text_content(&rich).as_deref(), Some(boundary.as_str()));
    }
}
