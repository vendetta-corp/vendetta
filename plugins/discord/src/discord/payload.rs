//! Components V2 payloads: what Discord is sent, and the check of every component tree against the controls its kind may carry.

use super::inbound::{
    dashboard_callback, question_callback, retry_callback, secret_callback, status_callback,
};
use super::status::status_marker;
use super::*;

impl Discord {
    /// A new message into a muted agent's channel, but for an approval, or
    /// of a quiet turn, arrives without a sound.
    pub(super) fn quiet(&self, payload: &mut Value, channel: &str) {
        if self.quiet || !self.alerting && self.muted.contains(channel) {
            payload["flags"] =
                json!(payload["flags"].as_u64().unwrap_or(0) | SUPPRESS_NOTIFICATIONS);
        }
    }

    pub(super) fn payload(&self, message: &Rendered, buttons: bool) -> Result<Value> {
        let mut payload = native_payload(&message.payload, ControlKind::None, &self.guild)?;
        if let Some(markup) = message.payload.get("reply_markup") {
            ensure!(buttons, "Discord progress cannot contain question controls");
            let rows = rendering::components(markup)?;
            let rows = rows
                .as_array()
                .ok_or_else(|| anyhow!("Invalid question rows"))?;
            let children = payload["components"]
                .as_array_mut()
                .expect("validated components");
            if children.len() == 1 && children[0]["type"] == 17 {
                children[0]["components"]
                    .as_array_mut()
                    .expect("validated container")
                    .extend(rows.iter().cloned());
            } else {
                children.extend(rows.iter().cloned());
            }
            payload = native_payload(&payload, ControlKind::Question, &self.guild)?;
        }
        Ok(payload)
    }
}

fn status_url(value: &str, guild: &str) -> bool {
    let Some(path) = value.strip_prefix("https://discord.com/channels/") else {
        return false;
    };
    let mut parts = path.split('/');
    parts.next() == Some(guild)
        && parts.next().is_some_and(snowflake)
        && parts.next().is_none_or(snowflake)
        && parts.next().is_none()
}

fn status_text(value: &Value, limit: usize) -> Result<String> {
    let text = value
        .as_str()
        // Discord strips surrounding whitespace from visible component text.
        .map(str::trim)
        .ok_or_else(|| anyhow!("Discord status text is missing"))?;
    ensure!(
        !text.is_empty() && !text.contains('\0') && text.encode_utf16().count() <= limit,
        "Discord status text exceeds limits"
    );
    // Links are validated where Markdown is actually rendered, not in literal UI labels.
    Ok(text.to_owned())
}

pub(super) fn prepare_edit(payload: &mut Value, current: &Value) {
    payload["flags"] = json!(
        current["flags"].as_u64().unwrap_or(0)
            | payload["flags"].as_u64().unwrap_or(0)
            | components::FLAG
    );
    if current["flags"].as_u64().unwrap_or(0) & components::FLAG == 0 {
        payload["content"] = Value::Null;
        payload["embeds"] = json!([]);
        // Vendetta messages have no polls or stickers. Even sticker_ids: []
        // is an unsupported sticker edit and Discord rejects it with code 50080.
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ControlKind {
    None,
    Question,
    Agent,
    Dashboard,
    Inactive,
}

impl ControlKind {
    fn action(self, id: &str) -> bool {
        match self {
            Self::None | Self::Inactive => false,
            // A question menu, the Retry on a voice failure notice, or a
            // secret request's card.
            Self::Question => question_callback(id) || retry_callback(id) || secret_callback(id),
            Self::Agent => status_callback(id),
            Self::Dashboard => dashboard_callback(id),
        }
    }
}

pub(super) fn native_payload(message: &Value, kind: ControlKind, guild: &str) -> Result<Value> {
    ensure!(
        message["flags"].as_u64().unwrap_or(0) & components::FLAG != 0,
        "Discord output must use Components V2"
    );
    let source = message["components"]
        .as_array()
        .ok_or_else(|| anyhow!("Discord components missing"))?;
    ensure!(
        !source.is_empty() && source.len() <= 40,
        "Discord component count exceeds bounds"
    );
    let mut budget = ComponentBudget {
        nodes: 0,
        text: 0,
        ids: Vec::new(),
        kind,
        guild,
    };
    let children = source
        .iter()
        .map(|node| budget.node(node, 0))
        .collect::<Result<Vec<_>>>()?;
    Ok(
        json!({"flags": components::FLAG | 4, "components": children,
        "allowed_mentions": {"parse": []}}),
    )
}

struct ComponentBudget<'a> {
    nodes: usize,
    text: usize,
    ids: Vec<String>,
    kind: ControlKind,
    guild: &'a str,
}

impl ComponentBudget<'_> {
    fn text(&mut self, value: &Value, limit: usize, aggregate: bool) -> Result<String> {
        let raw = value
            .as_str()
            .ok_or_else(|| anyhow!("Missing Discord component text"))?;
        let text = if matches!(
            self.kind,
            ControlKind::Agent | ControlKind::Dashboard | ControlKind::Inactive
        ) {
            status_text(value, limit)?
        } else {
            ensure!(
                !raw.is_empty() && !raw.contains('\0') && raw.encode_utf16().count() <= limit,
                "Discord component text exceeds bounds"
            );
            raw.to_owned()
        };
        if aggregate {
            if matches!(
                self.kind,
                ControlKind::Agent | ControlKind::Dashboard | ControlKind::Inactive
            ) {
                for event in pulldown_cmark::Parser::new(&text) {
                    if let pulldown_cmark::Event::Start(
                        pulldown_cmark::Tag::Link { dest_url, .. }
                        | pulldown_cmark::Tag::Image { dest_url, .. },
                    ) = event
                    {
                        ensure!(
                            status_url(&dest_url, self.guild),
                            "Discord status contains an external link"
                        );
                    }
                }
            }
            self.text += text.encode_utf16().count();
            ensure!(
                self.text <= components::MAX_TEXT_UNITS,
                "Discord aggregate text exceeds bounds"
            );
        }
        Ok(text)
    }

    fn boolean(&self, node: &Value, key: &str, default: bool) -> Result<bool> {
        node.get(key).map_or(Ok(default), |v| {
            v.as_bool()
                .ok_or_else(|| anyhow!("Invalid Discord component boolean"))
        })
    }

    fn id(&mut self, value: &Value) -> Result<String> {
        let id = value
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 100)
            .ok_or_else(|| anyhow!("Invalid Discord component action"))?;
        ensure!(
            !self.ids.iter().any(|seen| seen == id),
            "Duplicate Discord component action"
        );
        self.ids.push(id.to_owned());
        Ok(id.to_owned())
    }

    // Parent types enforce placement, not just tree depth; arbitrary native types are not accepted.
    fn node(&mut self, node: &Value, parent: u64) -> Result<Value> {
        self.nodes += 1;
        ensure!(self.nodes <= 40, "Discord component tree exceeds bounds");
        let typ = node["type"]
            .as_u64()
            .ok_or_else(|| anyhow!("Invalid Discord component type"))?;
        ensure!(
            match parent {
                0 => matches!(typ, 1 | 9 | 10 | 14 | 17),
                17 => matches!(typ, 1 | 9 | 10 | 14),
                9 => matches!(typ, 2 | 10),
                1 => matches!(typ, 2 | 3),
                _ => false,
            },
            "Invalid Discord component placement"
        );
        let mut safe = json!({"type": typ});
        match typ {
            10 => safe["content"] = json!(self.text(&node["content"], 4000, true)?),
            14 => {
                safe["divider"] = json!(self.boolean(node, "divider", true)?);
                let spacing = node.get("spacing").map_or(Some(1), Value::as_u64);
                ensure!(
                    matches!(spacing, Some(1 | 2)),
                    "Invalid Discord separator spacing"
                );
                safe["spacing"] = json!(spacing.unwrap());
            }
            17 | 9 | 1 => {
                let children = node["components"]
                    .as_array()
                    .ok_or_else(|| anyhow!("Missing Discord component children"))?;
                ensure!(
                    !children.is_empty() && children.len() <= 40,
                    "Invalid Discord child count"
                );
                if typ == 1 {
                    ensure!(
                        self.kind != ControlKind::None
                            && ((children.len() <= 5 && children.iter().all(|c| c["type"] == 2))
                                || (children.len() == 1 && children[0]["type"] == 3)),
                        "Invalid Discord control row"
                    );
                } else if typ == 9 {
                    ensure!(
                        children.len() <= 3
                            && children.iter().all(|c| c["type"] == 10)
                            && node["accessory"]["type"] == 2,
                        "Invalid Discord section"
                    );
                    safe["accessory"] = self.node(&node["accessory"], 9)?;
                } else {
                    let color = &node["accent_color"];
                    ensure!(
                        color.is_null() || color.as_u64().is_some_and(|c| c <= 0xffffff),
                        "Invalid Discord accent"
                    );
                    safe["accent_color"] = color.clone();
                    safe["spoiler"] = json!(self.boolean(node, "spoiler", false)?);
                }
                safe["components"] = Value::Array(
                    children
                        .iter()
                        .map(|child| self.node(child, typ))
                        .collect::<Result<Vec<_>>>()?,
                );
            }
            2 => {
                ensure!(self.kind != ControlKind::None, "Unexpected Discord control");
                safe["label"] = json!(self.text(&node["label"], 80, false)?);
                safe["disabled"] = json!(self.boolean(node, "disabled", false)?);
                let style = node["style"].as_u64().unwrap_or(0);
                ensure!((1..=5).contains(&style), "Invalid Discord button style");
                safe["style"] = json!(style);
                if style == 5 {
                    ensure!(
                        matches!(
                            self.kind,
                            ControlKind::Agent | ControlKind::Dashboard | ControlKind::Inactive
                        ) && node.get("custom_id").is_none(),
                        "Unexpected Discord link"
                    );
                    let url = node["url"]
                        .as_str()
                        .filter(|url| url.len() <= 512 && status_url(url, self.guild))
                        .ok_or_else(|| anyhow!("Invalid Discord status link"))?;
                    safe["url"] = json!(url);
                } else {
                    let id = self.id(&node["custom_id"])?;
                    ensure!(
                        self.kind.action(&id) && node.get("url").is_none(),
                        "Unexpected Discord action"
                    );
                    safe["custom_id"] = json!(id);
                }
            }
            3 => {
                let id = self.id(&node["custom_id"])?;
                ensure!(
                    (self.kind == ControlKind::Question && id == rendering::SELECT_ID)
                        || (self.kind == ControlKind::Dashboard
                            && id == presentation::DASHBOARD_SELECT_ID),
                    "Unexpected Discord selector"
                );
                for key in ["min_values", "max_values"] {
                    ensure!(
                        node.get(key).is_none_or(|v| v == 1),
                        "Invalid Discord selector cardinality"
                    );
                    safe[key] = json!(1);
                }
                safe["custom_id"] = json!(id);
                safe["disabled"] = json!(self.boolean(node, "disabled", false)?);
                if let Some(value) = node.get("placeholder") {
                    safe["placeholder"] = json!(self.text(value, 150, false)?);
                }
                let options = node["options"]
                    .as_array()
                    .filter(|o| !o.is_empty() && o.len() <= 25)
                    .ok_or_else(|| anyhow!("Invalid Discord selector options"))?;
                let mut values = Vec::new();
                let mut options_safe = Vec::new();
                let mut defaults = 0;
                for option in options {
                    let value = option["value"]
                        .as_str()
                        .filter(|v| self.kind.action(v))
                        .ok_or_else(|| anyhow!("Invalid Discord selector action"))?;
                    ensure!(!values.contains(&value), "Duplicate Discord selector value");
                    values.push(value);
                    let default = self.boolean(option, "default", false)?;
                    defaults += usize::from(default);
                    let mut item = json!({"label": self.text(&option["label"], 100, false)?,
                        "value": value, "default": default});
                    if let Some(description) = option.get("description") {
                        item["description"] = json!(self.text(description, 100, false)?);
                    }
                    options_safe.push(item);
                }
                ensure!(defaults <= 1, "Invalid Discord selector defaults");
                safe["options"] = json!(options_safe);
            }
            _ => bail!("Unsupported Discord component"),
        }
        Ok(safe)
    }
}

pub(super) fn component_nodes(message: &Value) -> Option<Vec<&Value>> {
    fn walk<'a>(node: &'a Value, parent: u64, out: &mut Vec<&'a Value>) -> Option<()> {
        if out.len() >= 40 {
            return None;
        }
        let typ = node["type"].as_u64()?;
        let allowed = match parent {
            0 => matches!(typ, 1 | 9 | 10 | 12 | 13 | 14 | 17),
            17 => matches!(typ, 1 | 9 | 10 | 12 | 13 | 14),
            9 => typ == 10,
            1 => matches!(typ, 2 | 3),
            99 => matches!(typ, 2 | 11),
            _ => false,
        };
        if !allowed {
            return None;
        }
        out.push(node);
        if matches!(typ, 1 | 9 | 17) {
            let children = node["components"].as_array()?;
            if children.is_empty() || children.len() > 40 {
                return None;
            }
            if typ == 1
                && !((children.len() <= 5 && children.iter().all(|n| n["type"] == 2))
                    || (children.len() == 1 && children[0]["type"] == 3))
            {
                return None;
            }
            if typ == 9 && children.len() > 3 {
                return None;
            }
            for child in children {
                walk(child, typ, out)?;
            }
            if typ == 9 {
                walk(node.get("accessory")?, 99, out)?;
            }
        }
        Some(())
    }
    let mut nodes = Vec::new();
    for node in message["components"].as_array()? {
        walk(node, 0, &mut nodes)?;
    }
    Some(nodes)
}

pub(super) fn has_control(message: &Value, custom_id: &str, selected: &str) -> bool {
    if status_callback(selected)
        && (custom_id != selected || status_marker(message) != Some(components::AGENT_MARKER))
    {
        return false;
    }
    if dashboard_callback(selected)
        && !matches!(
            status_marker(message),
            Some(components::DASHBOARD_MARKER | components::VIEW_MARKER)
        )
    {
        return false;
    }
    component_nodes(message).is_some_and(|nodes| {
        nodes.iter().any(|node| {
            node.get("disabled").is_none_or(|value| value == false)
                && node["custom_id"] == custom_id
                && ((node["type"] == 2
                    && custom_id == selected
                    && callback_data(selected)
                    && node["style"]
                        .as_u64()
                        .is_some_and(|style| (1..=4).contains(&style))
                    && node.get("url").is_none())
                    || (node["type"] == 3
                        && ["min_values", "max_values"]
                            .iter()
                            .all(|key| node.get(*key).is_none_or(|value| value == 1))
                        && ((custom_id == rendering::SELECT_ID && question_callback(selected))
                            || (custom_id == presentation::DASHBOARD_SELECT_ID
                                && dashboard_callback(selected)))
                        && node["options"].as_array().is_some_and(|options| {
                            options.len() <= 25
                                && options.iter().any(|option| option["value"] == selected)
                        })))
        })
    })
}

pub(super) fn has_any_controls(message: &Value) -> bool {
    component_nodes(message).is_none_or(|nodes| {
        nodes
            .iter()
            .any(|node| matches!(node["type"].as_u64(), Some(1..=3)))
    })
}

pub(super) fn question_controls(message: &Value) -> bool {
    component_nodes(message).is_some_and(|nodes| {
        nodes.iter().any(|node| {
            node["custom_id"]
                .as_str()
                .is_some_and(|id| question_callback(id) || id == rendering::SELECT_ID)
        })
    })
}
