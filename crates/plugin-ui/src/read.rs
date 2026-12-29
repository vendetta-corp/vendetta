//! Plugin UI's readers (docs/dev/plugin-ui.md): what each app draws of a
//! slot's contributions and of a page's clicks, asks, toggle rows, actions,
//! segmented controls, pickers, and figures, read defensively from the
//! plugin's JSON as the iOS app read it.
use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};
use serde_json::{Map, Value};
use std::collections::HashMap;

use super::{FIELD_MAX, MULTILINE_MAX, ROUTES, page_view};

/// The longest web link an `on` may open, and the most a `copy` puts on the
/// clipboard, in UTF-8 bytes.
pub const URL_MAX: usize = 2000;
pub const COPY_MAX: usize = 4096;

/// What a click does. It serializes as the plugin writes it, `{page: ID}`,
/// `{navigate: {ROUTE: {FIELD: TEXT}}}`, and so on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum On {
    Page(String),
    /// An app page: the route's name and its text fields.
    Navigate(String, HashMap<String, String>),
    Action(String),
    Filter(HashMap<String, Vec<String>>),
    /// A web page outside the app: https, at most [`URL_MAX`] characters.
    Url(String),
    /// Text for the device's clipboard, at most [`COPY_MAX`] bytes.
    Copy(String),
}

impl Serialize for On {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        match self {
            On::Page(page) => map.serialize_entry("page", page)?,
            On::Navigate(route, fields) => {
                map.serialize_entry("navigate", &HashMap::from([(route, fields)]))?;
            }
            On::Action(action) => map.serialize_entry("action", action)?,
            On::Filter(facets) => map.serialize_entry("filter", facets)?,
            On::Url(url) => map.serialize_entry("url", url)?,
            On::Copy(text) => map.serialize_entry("copy", text)?,
        }
        map.end()
    }
}

fn text(value: &Value) -> Option<&str> {
    value.as_str()
}

/// A string that is not empty.
fn some_text(value: &Value) -> Option<String> {
    value.as_str().filter(|t| !t.is_empty()).map(str::to_owned)
}

fn object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

/// Tab and Unicode space separators, never a line break (`CharacterSet.whitespaces`).
fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// Whether a page may open this web link: https with a host, no spaces, at
/// most [`URL_MAX`] characters.
pub fn web_url(link: &str) -> bool {
    if link.chars().count() > URL_MAX || link.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Some((scheme, rest)) = link.split_once("://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    scheme.eq_ignore_ascii_case("https") && !host.is_empty()
}

/// A click this app can follow; nothing for an unknown kind or route, or a
/// route missing what it needs: a `forward` its draft, a `chat` or
/// `terminal` its topic, a `plugin_page` its plugin and page, a `page_view`
/// a page's name.
pub fn on(value: &Value) -> Option<On> {
    let fields = object(value)?;
    if let Some(page) = text(&value["page"]) {
        return Some(On::Page(page.to_owned()));
    }
    if let Some(url) = fields.get("url") {
        return url
            .as_str()
            .filter(|u| web_url(u))
            .map(|u| On::Url(u.to_owned()));
    }
    if let Some(copy) = fields.get("copy") {
        return copy
            .as_str()
            .filter(|t| !t.is_empty() && t.len() <= COPY_MAX)
            .map(|t| On::Copy(t.to_owned()));
    }
    if let Some(action) = text(&value["action"]) {
        return Some(On::Action(action.to_owned()));
    }
    if let Some(facets) = object(&value["filter"]) {
        let facets = facets
            .iter()
            .map(|(facet, values)| (facet.clone(), strings(values)))
            .collect();
        return Some(On::Filter(facets));
    }
    let navigate = object(&value["navigate"]).filter(|n| n.len() == 1)?;
    let (name, args) = navigate.iter().next()?;
    if !ROUTES.contains(&name.as_str()) {
        return None;
    }
    let mut fields: HashMap<String, String> = object(args)
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
        .collect();
    let named = |fields: &HashMap<String, String>, key: &str| {
        fields.get(key).is_some_and(|v| !v.is_empty())
    };
    let ok = match name.as_str() {
        "forward" => named(&fields, "draft"),
        "chat" | "terminal" => named(&fields, "topic"),
        "plugin_page" => named(&fields, "plugin") && named(&fields, "page"),
        "page_view" => {
            let view = page_view(&value["navigate"])?;
            fields = HashMap::from([("page".to_owned(), view.page)]);
            if view.preview {
                fields.insert("preview".into(), "true".into());
            }
            if let Some(topic) = view.topic {
                fields.insert("topic".into(), topic);
            }
            true
        }
        _ => true,
    };
    ok.then(|| On::Navigate(name.clone(), fields))
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// An icon as a plugin gives it: a symbol, and a small picture only when it
/// is a PNG or SVG data URL (any other is dropped).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Icon {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

pub fn icon(value: &Value) -> Icon {
    Icon {
        symbol: text(&value["symbol"]).map(str::to_owned),
        image: text(&value["image"])
            .filter(|i| {
                i.starts_with("data:image/png;base64,") || i.starts_with("data:image/svg+xml")
            })
            .map(str::to_owned),
    }
}

/// A `nav` entry's status: a short figure in a tone, drawn where its count
/// goes; `dot` when it asks for the owner or is past that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    pub dot: bool,
}

/// The most characters a status shows.
pub const STATUS_MOST: usize = 12;

/// A contribution's `status`: its text trimmed and cut to [`STATUS_MOST`];
/// nothing without text.
pub fn status(value: &Value) -> Option<Status> {
    let text = value["text"].as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    let tone = some_text(&value["tone"]);
    Some(Status {
        text: text.chars().take(STATUS_MOST).collect(),
        dot: matches!(tone.as_deref(), Some("ask" | "alarm")),
        tone,
    })
}

/// A button a plugin put into one of the app's slots.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Contribution {
    pub plugin: String,
    /// The plugin's own id for it, which an action call names.
    pub id: String,
    pub slot: String,
    pub label: String,
    pub icon: Icon,
    pub badge: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    /// `nav`: the letter its plugin asks for, and the one the worker gave it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub letter: Option<String>,
    pub home: bool,
    /// `people`: its page drawn in each person's card.
    pub inline: bool,
    pub order: f64,
    /// `when.live`: only chats whose agent is live (true) or gone (false).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<bool>,
    /// When the computer running this plugin is off (e.g. "Issues runs on laptop, which is off").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub away: Option<String>,
    pub on: On,
}

fn letter(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|l| l.len() == 1 && l.bytes().all(|b| b.is_ascii_lowercase()))
        .map(str::to_owned)
}

/// The contributions of a `ui` frame this app can draw, in its order.
pub fn contributions(value: &Value) -> Vec<Contribution> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Contribution {
                plugin: text(&item["plugin"])?.to_owned(),
                id: text(&item["id"])?.to_owned(),
                slot: text(&item["slot"])?.to_owned(),
                label: text(&item["label"])?.to_owned(),
                on: on(&item["on"])?,
                icon: icon(&item["icon"]),
                badge: item["badge"]
                    .as_f64()
                    .filter(|b| b.is_finite() && *b > 0.0)
                    .map_or(0, |b| b.min(f64::from(u32::MAX)) as u32),
                status: status(&item["status"]),
                key: letter(&item["key"]),
                letter: letter(&item["letter"]),
                home: item["home"] == true,
                inline: item["inline"] == true,
                order: item["order"]
                    .as_f64()
                    .filter(|o| o.is_finite())
                    .unwrap_or(0.0),
                live: item["when"]["live"].as_bool(),
                away: some_text(&item["away"]),
            })
        })
        .collect()
}

// MARK: Asks

/// A choice of an `ask`, with its place in `choices`, which `ui_action`'s
/// `choice` names; one without `on` just closes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Choice {
    pub index: u32,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    pub destructive: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<On>,
}

/// A field above an ask's choices: one line of text, text with its
/// newlines (`multiline`), or a switch (`toggle`, starting at `value`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Field {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    pub toggle: bool,
    pub value: bool,
    pub multiline: bool,
    /// The text it starts with.
    pub text: String,
    /// The most it takes, in Unicode scalars.
    pub max: u32,
}

/// A dialog asked before a click acts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Ask {
    pub title: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub cancel: String,
    pub choices: Vec<Choice>,
    pub fields: Vec<Field>,
    /// A field of a kind this app does not know: the ask shows its words and
    /// Cancel alone, so no choice sends what it could not show.
    pub unknown: bool,
    /// What the dialog says beneath its title: the text, then the note.
    pub message: String,
}

/// The most fields an ask has.
pub const ASK_FIELDS: usize = 4;

/// `text` cut to `max` Unicode scalars, as messaging counts.
pub fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// A field id: a lowercase word, `_` allowed, of 1 to 32 characters.
fn field_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// A node's or action's `ask`; nothing unless it is an object. A choice
/// whose `on` this app cannot follow is left out.
pub fn ask(value: &Value) -> Option<Ask> {
    object(value)?;
    let given = value["fields"].as_array().map_or(&[][..], Vec::as_slice);
    let unknown = given.iter().any(|field| match &field["kind"] {
        Value::Null => false,
        Value::String(kind) => kind != "toggle" && kind != "multiline",
        _ => true,
    });
    let fields = if unknown {
        Vec::new()
    } else {
        given
            .iter()
            .filter_map(|field| {
                let id = text(&field["id"]).filter(|id| field_id(id))?;
                let label = some_text(&field["label"])?;
                let multiline = field["kind"] == "multiline";
                let max = if multiline { MULTILINE_MAX } else { FIELD_MAX };
                Some(Field {
                    id: id.to_owned(),
                    label,
                    placeholder: some_text(&field["placeholder"]),
                    toggle: field["kind"] == "toggle",
                    value: field["value"] == true,
                    multiline,
                    text: cut(field["value"].as_str().unwrap_or(""), max),
                    max: max as u32,
                })
            })
            .take(ASK_FIELDS)
            .collect()
    };
    let choices = if unknown {
        Vec::new()
    } else {
        value["choices"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, choice)| {
                let label = text(&choice["label"])?.to_owned();
                let followed = on(&choice["on"]);
                if followed.is_none() && !choice["on"].is_null() {
                    return None;
                }
                let style = text(&choice["style"]).map(str::to_owned);
                Some(Choice {
                    index: index as u32,
                    label,
                    destructive: matches!(style.as_deref(), Some("destructive" | "danger")),
                    style,
                    on: followed,
                })
            })
            .collect()
    };
    let text = value["text"].as_str().unwrap_or("").to_owned();
    let note = some_text(&value["note"]);
    let message = [
        text.as_str(),
        note.as_deref().unwrap_or(""),
        if unknown {
            "Update the app to answer this."
        } else {
            ""
        },
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n");
    Some(Ask {
        title: value["title"].as_str().unwrap_or("").to_owned(),
        text,
        note,
        cancel: some_text(&value["cancel"]).unwrap_or_else(|| "Cancel".into()),
        choices,
        fields,
        unknown,
        message,
    })
}

/// What a choice sends of an ask's fields, `{fields: {ID: text}}`: each
/// one's text (else what it started with), one line trimmed, or a multiline
/// one's as typed with its newlines, cut to its bound; a switch's `"true"`
/// or `"false"`. Nothing for an ask without fields.
pub fn ask_context(
    fields: &[Field],
    typed: &HashMap<String, String>,
    switches: &HashMap<String, bool>,
) -> Option<Value> {
    if fields.is_empty() {
        return None;
    }
    let mut sent = Map::new();
    for field in fields {
        let value = if field.toggle {
            let on = switches.get(&field.id).copied().unwrap_or(field.value);
            (if on { "true" } else { "false" }).to_owned()
        } else {
            let given = typed.get(&field.id).unwrap_or(&field.text);
            let text = if field.multiline {
                given.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                given
                    .split([
                        '\n', '\r', '\u{0B}', '\u{0C}', '\u{85}', '\u{2028}', '\u{2029}',
                    ])
                    .collect::<Vec<_>>()
                    .join(" ")
                    .trim_matches(is_space)
                    .to_owned()
            };
            cut(&text, field.max as usize)
        };
        sent.insert(field.id.clone(), Value::String(value));
    }
    Some(serde_json::json!({ "fields": sent }))
}

// MARK: Actions, toggle rows, segments, pickers

/// One of a node's `actions` this app can follow (a row's, a card's, a diff
/// element's, a toggle row's), with its place, the `item` a call names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NodeAction {
    pub item: u32,
    pub label: String,
    pub on: On,
    /// Its icon; none when it names neither a symbol nor a picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<Icon>,
    pub pressed: bool,
    /// Its accessible name, when its label alone does not say it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aria: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
}

/// A node's actions this app can follow; one it can't is left out, keeping
/// the others' items.
pub fn node_actions(node: &Value) -> Vec<NodeAction> {
    node["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(item, action)| {
            Some(NodeAction {
                item: item as u32,
                label: some_text(&action["label"])?,
                on: on(&action["on"])?,
                icon: Some(icon(&action["icon"])).filter(|i| *i != Icon::default()),
                pressed: action["pressed"] == true,
                aria: some_text(&action["aria"]),
                ask: ask(&action["ask"]),
            })
        })
        .collect()
}

/// A `toggle_row`: a switch showing `value` that runs `on` (none without
/// one), after `ask`, or, flipped off, after `confirm_off`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToggleRow {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    pub value: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<On>,
    pub locked: bool,
    /// The plugin is still applying it: a spinner, the switch disabled.
    pub busy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    /// The sentence asked before flipping it off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm_off: Option<String>,
    /// After its status: "From coordinator", "Set here"; nothing for the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub actions: Vec<NodeAction>,
}

pub fn toggle_row(node: &Value) -> ToggleRow {
    ToggleRow {
        title: node["title"].as_str().unwrap_or("").to_owned(),
        detail: some_text(&node["detail"]),
        status: some_text(&node["status"]),
        tone: some_text(&node["tone"]),
        value: node["value"] == true,
        on: on(&node["on"]),
        locked: node["locked"] == true,
        busy: node["busy"] == true,
        ask: ask(&node["ask"]),
        confirm_off: some_text(&node["confirm_off"]),
        source: setting_source(&node["source"]).map(str::to_owned),
        actions: node_actions(node),
    }
}

/// Where a setting's value comes from, as its row says it.
pub fn setting_source(source: &Value) -> Option<&'static str> {
    match source.as_str()? {
        "coordinator" => Some("From coordinator"),
        "here" => Some("Set here"),
        _ => None,
    }
}

/// One of a `segmented` node's options: this page's (`selected`, nothing to
/// follow), or another view to open; `title` and `narrow_title` with its count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Segment {
    pub item: u32,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    pub selected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<On>,
    pub title: String,
    pub narrow_title: String,
}

fn options(node: &Value) -> impl Iterator<Item = (u32, &Value, bool, Option<On>)> {
    node["options"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(item, option)| {
            let selected = option["selected"] == true;
            let follows = if selected { None } else { on(&option["on"]) };
            (selected || follows.is_some()).then_some((item as u32, option, selected, follows))
        })
}

/// A `segmented` node's options this app can draw.
pub fn segments(node: &Value) -> Vec<Segment> {
    options(node)
        .filter_map(|(item, option, selected, on)| {
            let label = text(&option["label"])?.to_owned();
            let short = some_text(&option["short"]);
            let count = option["count"]
                .as_f64()
                .filter(|c| c.is_finite() && *c >= 0.0)
                .map(|c| c as u64);
            let titled =
                |name: &str| count.map_or_else(|| name.to_owned(), |c| format!("{name} {c}"));
            Some(Segment {
                item,
                title: titled(&label),
                narrow_title: titled(short.as_deref().unwrap_or(&label)),
                label,
                short,
                count,
                selected,
                on,
            })
        })
        .collect()
}

/// One of a `picker`'s options: its label and the row spans of its quiet
/// line; the one shown (`selected`), or one opening another view.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PickOption {
    pub item: u32,
    pub label: String,
    pub spans: Vec<Value>,
    pub selected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<On>,
}

pub fn pick_options(node: &Value) -> Vec<PickOption> {
    options(node)
        .filter_map(|(item, option, selected, on)| {
            Some(PickOption {
                item,
                label: some_text(&option["label"])?,
                spans: option["spans"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|span| span.is_object())
                    .cloned()
                    .collect(),
                selected,
                on,
            })
        })
        .collect()
}

/// The JSON readers by name, as `fixtures/kit/ui_read.json` names them.
pub fn by_name(name: &str, input: &Value) -> Option<Value> {
    let out = match name {
        "on" => serde_json::to_value(on(input)),
        "contributions" => serde_json::to_value(contributions(input)),
        "status" => serde_json::to_value(status(input)),
        "ask" => serde_json::to_value(ask(input)),
        "ask_context" => {
            let typed = serde_json::from_value(input["typed"].clone()).unwrap_or_default();
            let switches = serde_json::from_value(input["switches"].clone()).unwrap_or_default();
            serde_json::to_value(
                ask(&input["ask"]).and_then(|a| ask_context(&a.fields, &typed, &switches)),
            )
        }
        "node_actions" => serde_json::to_value(node_actions(input)),
        "toggle_row" => serde_json::to_value(toggle_row(input)),
        "segments" => serde_json::to_value(segments(input)),
        "pick_options" => serde_json::to_value(pick_options(input)),
        "meter" => serde_json::to_value(super::figures::meter(input)),
        "sparkline" => serde_json::to_value(super::figures::sparkline(input)),
        "table" => serde_json::to_value(super::figures::table(
            &input["node"],
            input["narrow"] == true,
        )),
        _ => return None,
    };
    out.ok()
}
