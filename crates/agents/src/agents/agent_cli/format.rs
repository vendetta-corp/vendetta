//! JSON request builders, progress-plan parsing, input readers, and output
//! link/denial/handle formatting.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::io::Read;
use vendetta_protocol::plan::{TodoItem, TodoPhase, TodoSnapshot, TodoStatus, is_change_link};
use vendetta_protocol::reference;
use vendetta_protocol::rpc::Request;

/// `options`' `placement` in words, one line each: what rules deny under
/// `denied` ("mac: claude can't start here: Claude stays off the Mac"), the
/// login a start naming none moves to under `placement_notes`.
pub(super) fn with_denials(value: &mut Value) {
    let Some(places) = value["placement"].as_object() else {
        return;
    };
    // "its own login", "its coordinator Claude login", as the apps say it.
    let login_words = |login: &Value| {
        let provider = login["provider"].as_str().unwrap_or_default();
        if provider == "native" {
            return "its own login".to_owned();
        }
        let source = match login["source"].as_str() {
            Some("coordinator") => "coordinator",
            _ => "own",
        };
        let label = vendetta_protocol::LoginProvider::parse(provider)
            .map_or(provider, |provider| provider.label());
        format!("its {source} {label} login")
    };
    let (mut denied, mut notes) = (Vec::new(), Vec::new());
    for (place, harnesses) in places {
        for (harness, verdict) in harnesses.as_object().into_iter().flatten() {
            if let Some(reason) = verdict["reason"].as_str() {
                denied.push(format!("{place}: {harness} can't start here: {reason}"));
            }
            for login in verdict["logins"].as_array().into_iter().flatten() {
                denied.push(format!(
                    "{place}: {harness} can't use {} here: {}",
                    login_words(login),
                    login["reason"].as_str().unwrap_or_default()
                ));
            }
            if verdict["default_login"].is_object() {
                notes.push(format!(
                    "{place}: {harness} starts on {} when none is named",
                    login_words(&verdict["default_login"])
                ));
            }
        }
    }
    if !denied.is_empty() {
        value["denied"] = json!(denied);
    }
    if !notes.is_empty() {
        value["placement_notes"] = json!(notes);
    }
}

/// Reference links, which agents write for the owner: each listed agent's
/// chat, and each final reply of `conversation` with its `anchor`.
pub(super) fn with_links(value: &mut Value, conversation: Option<&str>) {
    fn chat(entry: &mut Value) {
        let Some(key) = entry
            .get("conversation_key")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
        else {
            return;
        };
        entry["link"] = json!(reference::link(&reference::conversation_hash(key), None));
    }
    let Some(object) = value.as_object_mut() else {
        return;
    };
    for key in ["agents", "entries", "members", "matches"] {
        if let Some(entries) = object.get_mut(key).and_then(Value::as_array_mut) {
            entries.iter_mut().for_each(chat);
        }
    }
    if let Some(manager) = object
        .get_mut("manager")
        .filter(|manager| manager.is_object())
    {
        chat(manager);
    }
    let (Some(conversation), Some(messages)) = (
        conversation,
        object.get_mut("messages").and_then(Value::as_array_mut),
    ) else {
        return;
    };
    let hash = reference::conversation_hash(conversation);
    for message in messages {
        if message.get("owner") == Some(&json!(true))
            || message.get("response") == Some(&json!(true))
        {
            continue;
        }
        let Some(text) = message
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
        else {
            continue;
        };
        // Transcript entries carry their anchor, over text they may cut.
        let anchor = message
            .get("anchor")
            .and_then(Value::as_str)
            .map_or_else(|| reference::reply_anchor(text), str::to_owned);
        message["link"] = json!(reference::link(&hash, Some(&anchor)));
        message["anchor"] = json!(anchor);
    }
}

/// The plan `items` give, under `phase`, or the JSON stdin holds for "-".
pub(super) fn plan(items: &[String], phase: &str) -> Result<TodoSnapshot> {
    if let [only] = items
        && only == "-"
    {
        let value: Value = serde_json::from_str(&stdin()?).context("Invalid JSON")?;
        return Ok(if value.is_array() {
            TodoSnapshot {
                phases: vec![TodoPhase {
                    name: phase.to_owned(),
                    items: serde_json::from_value(value).context("Invalid plan items")?,
                }],
            }
        } else {
            serde_json::from_value(value).context("Invalid plan")?
        });
    }
    let items = items
        .iter()
        .map(|item| {
            let (status, text) = item
                .split_once(':')
                .and_then(|(status, text)| Some((TodoStatus::parse(status)?, text)))
                .unwrap_or((TodoStatus::Pending, item.as_str()));
            plan_item(text, status).with_context(|| format!("Invalid Progress item: {item:?}"))
        })
        .collect::<Result<_>>()?;
    Ok(TodoSnapshot {
        phases: vec![TodoPhase {
            name: phase.to_owned(),
            items,
        }],
    })
}

/// An item from TEXT whose trailing `vendetta://` words are its links: a
/// chat or reply link, a change link, each at most once.
fn plan_item(text: &str, status: TodoStatus) -> Result<TodoItem> {
    let mut item = TodoItem::new(String::new(), status);
    let mut rest = text.trim();
    loop {
        let (head, word) = rest.rsplit_once(char::is_whitespace).unwrap_or(("", rest));
        if !word.starts_with("vendetta://") {
            break;
        }
        let (slot, link) = if is_change_link(word) {
            (&mut item.change, word.to_owned())
        } else if let Some(parsed) = reference::parse(word) {
            let link = reference::link(&parsed.hash, parsed.anchor.as_deref());
            (&mut item.link, link)
        } else {
            bail!("Not a chat, reply, or change link: {word}");
        };
        ensure!(slot.is_none(), "Two links of one kind");
        *slot = Some(link);
        rest = head.trim_end();
    }
    item.text = rest.to_owned();
    ensure!(!item.text.is_empty(), "Empty Progress item");
    Ok(item)
}

/// `--login PROVIDER[=SOURCE]`, as `create_agent` takes it.
pub(super) fn login_argument(text: &str) -> std::result::Result<Value, String> {
    let (provider, source) = match text.split_once('=') {
        Some((provider, source)) => (provider, Some(source)),
        None => (text, None),
    };
    vendetta_protocol::LoginProvider::parse(provider).ok_or(format!(
        "{provider:?} is no login: claude, codex, google, or native"
    ))?;
    let Some(source) = source else {
        return Ok(json!({"provider": provider}));
    };
    if !matches!(source, "own" | "coordinator") {
        return Err(format!(
            "a login's source is own or coordinator, not {source:?}"
        ));
    }
    Ok(json!({"provider": provider, "source": source}))
}

/// A typed request as this command's method and arguments.
pub(super) fn typed<R: Request>(request: R) -> Result<(&'static str, Value)> {
    Ok((R::METHOD, request.params()?))
}

/// An object of the fields that are not null: the core takes absent
/// optional fields, not nulls.
pub(super) fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(key, value)| (key.to_owned(), value))
            .collect::<Map<_, _>>(),
    )
}

/// Handles are valid only on the connection that listed them, which ends
/// with this command; printing them would only invite their reuse.
pub(super) fn without_handles(value: &mut Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    object.remove("id");
    for key in ["agents", "entries"] {
        if let Some(entries) = object.get_mut(key).and_then(Value::as_array_mut) {
            for entry in entries {
                if let Some(entry) = entry.as_object_mut() {
                    entry.remove("id");
                }
            }
        }
    }
    for key in ["agent", "manager"] {
        if let Some(agent) = object.get_mut(key).and_then(Value::as_object_mut) {
            agent.remove("id");
        }
    }
    if let Some(members) = object.get_mut("members").and_then(Value::as_array_mut) {
        for member in members {
            if let Some(member) = member.as_object_mut() {
                member.remove("id");
            }
        }
    }
}

/// A JSON argument, from stdin when it is "-"; `default` when absent.
pub(super) fn json_argument(argument: Option<&str>, default: &str) -> Result<Value> {
    let text = match argument {
        None => default.to_owned(),
        Some("-") => stdin()?,
        Some(text) => text.to_owned(),
    };
    serde_json::from_str(&text).context("Invalid JSON")
}

/// All of stdin, without the trailing newlines a heredoc or pipe adds.
pub(crate) fn stdin() -> Result<String> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .context("Cannot read stdin")?;
    Ok(text.trim_end_matches(['\n', '\r']).to_owned())
}
