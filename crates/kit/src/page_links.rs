//! Agents' pages as both apps name them: the page a link in a message names,
//! a page's title, what `open` answers for a page by name, and a page's pin
//! in its chat.
use serde::Serialize;
use serde_json::Value;

/// A page's name: its file name without `.html`; nothing when empty.
fn page_name(file_name: &str) -> Option<String> {
    let name = file_name.strip_suffix(".html").unwrap_or(file_name);
    (!name.is_empty()).then(|| name.to_owned())
}

/// What a link of the web app at an address of its own names,
/// `https://WEB/#/at/HOST/ROUTE`: the server's host, and the app's route there.
pub fn at_server(href: &str) -> Option<(&str, &str)> {
    let (web, at) = href.trim().split_once("/#/at/")?;
    let (scheme, web) = web.split_once("://")?;
    let (host, route) = at.split_once('/')?;
    let https = scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http");
    (https && !web.is_empty() && !web.contains('/') && !host.is_empty()).then_some((host, route))
}

/// The page a link in an agent's reply names: a `file://` path's `.html`
/// file, or the web client's root with `?page=<name>` (`.html` dropped), or
/// the web app's `#/at/HOST/view/<name>`. Other paths are ordinary links.
pub fn link_name(href: &str) -> Option<String> {
    let href = href.trim();
    if let Some((_, route)) = at_server(href) {
        let name = route.strip_prefix("view/")?;
        return decode(name).filter(|name| !name.is_empty() && !name.contains('/'));
    }
    let (scheme, rest) = href.split_once("://")?;
    let rest = rest.split('#').next().unwrap_or_default();
    let name = match scheme.to_ascii_lowercase().as_str() {
        "file" => {
            let path = rest.split('?').next().unwrap_or_default();
            let file = decode(path.rsplit('/').next()?)?;
            file.strip_suffix(".html")
                .or_else(|| file.strip_suffix(".HTML"))?
                .to_owned()
        }
        "http" | "https" => {
            let (place, query) = rest.split_once('?')?;
            let path = place.find('/').map_or("", |at| &place[at..]);
            if !path.is_empty() && path != "/" {
                return None;
            }
            let value = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("page="))?;
            let value = decode(&value.replace('+', " "))?;
            value.strip_suffix(".html").unwrap_or(&value).to_owned()
        }
        _ => return None,
    };
    (!name.is_empty()).then_some(name)
}

fn decode(part: &str) -> Option<String> {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            out.push(u8::from_str_radix(part.get(at + 1..at + 3)?, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A page's name made readable: "2026-10-25-tcp-handshake" reads as "Tcp
/// handshake"; "Page" when nothing is left.
pub fn readable(name: &str) -> String {
    let name = name.strip_suffix(".html").unwrap_or(name);
    let name = match name.as_bytes() {
        [y, y2, y3, y4, b'-', m, m2, b'-', d, d2, b'-', ..]
            if [y, y2, y3, y4, m, m2, d, d2]
                .iter()
                .all(|b| b.is_ascii_digit()) =>
        {
            &name[11..]
        }
        _ => name,
    };
    let words = name
        .split(['-', '_'])
        .filter(|word| !word.trim().is_empty())
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Page".into(),
    }
}

/// A page's title: its document's `<title>`, else its file name made readable.
pub fn title(html: &str, file_name: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let found = lower.find("<title").and_then(|open| {
        let start = open + lower[open..].find('>')? + 1;
        let end = start + lower[start..].find("</title>")?;
        let text = html[start..end].trim();
        (!text.is_empty() && !text.contains('<')).then(|| text.to_owned())
    });
    found.unwrap_or_else(|| readable(file_name))
}

/// What the viewer says of a page that `open` answers a copy of.
const COPY: &str = "A copy from earlier: the page itself can't be reached now";

/// What `open` answers for a page by name: its current blob, its title (else
/// its name made readable), its chat, when it has one, and what the viewer
/// says beside it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Opened {
    pub blob: String,
    pub title: String,
    pub topic: Option<String>,
    pub note: Option<&'static str>,
}

pub fn opened(name: &str, value: &Value) -> Option<Opened> {
    let text = |key: &str| {
        value[key]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    Some(Opened {
        blob: value["blob"]
            .as_str()
            .filter(|blob| !blob.is_empty())?
            .to_owned(),
        title: text("title").unwrap_or_else(|| readable(name)),
        topic: text("topic"),
        note: (value["copy"] == true).then_some(COPY),
    })
}

/// The pin of the page a blob holds, among a chat's pins (`{blob, page}`):
/// the same blob, or a later version of the same page file.
pub fn pin_of(pins: &[Value], blob: &str, file_name: &str) -> Option<usize> {
    let name = page_name(file_name);
    pins.iter().position(|pin| {
        pin["blob"].as_str() == Some(blob)
            || name.is_some() && pin["page"].as_str() == name.as_deref()
    })
}

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

/// [`link_name`].
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = pageLinkName))]
pub fn page_link_name(href: &str) -> Option<String> {
    link_name(href)
}

/// [`title`].
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = pageTitle))]
pub fn page_title(html: &str, file_name: &str) -> String {
    title(html, file_name)
}

/// [`opened`] over JSON: `{blob, title, topic, note}`, or `null`.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = pageOpened))]
pub fn page_opened(name: &str, value: &str) -> String {
    json(&opened(
        name,
        &serde_json::from_str(value).unwrap_or(Value::Null),
    ))
}

/// [`pin_of`] over JSON: the pin's place among `pins`, or nothing.
#[cfg_attr(feature = "ffi", uniffi::export)]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = pagePin))]
pub fn page_pin(pins: &str, blob: &str, file_name: &str) -> Option<u32> {
    let pins: Vec<Value> = serde_json::from_str(pins).unwrap_or_default();
    pin_of(&pins, blob, file_name).map(|at| at as u32)
}

/// The readers by name, as `fixtures/kit/page_links.json` names them.
pub fn by_name(name: &str, input: &Value) -> Option<Value> {
    let text = |key: &str| input[key].as_str().unwrap_or_default();
    Some(match name {
        "link" => serde_json::to_value(link_name(input.as_str()?)).ok()?,
        "title" => Value::from(title(text("html"), text("file_name"))),
        "opened" => serde_json::to_value(opened(text("name"), &input["value"])).ok()?,
        "pin" => serde_json::to_value(pin_of(
            input["pins"].as_array()?,
            text("blob"),
            text("file_name"),
        ))
        .ok()?,
        _ => return None,
    })
}
