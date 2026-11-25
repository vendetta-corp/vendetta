//! `vendetta page check`'s reading of a page: what keeps its HTML from
//! working in the app, for the core and the plugins that write pages.

/// Above this a page is too large; the app takes none over 2 MiB.
pub const MAX_PAGE_BYTES: u64 = 1024 * 1024;

/// What keeps a page's HTML from working in the app, one fixable problem
/// each: its size, what it loads from the network, the storage the app does
/// not keep, and the head and colours every page needs.
pub fn page_problems(bytes: &[u8]) -> Vec<String> {
    let mut problems = Vec::new();
    if bytes.len() as u64 > MAX_PAGE_BYTES {
        problems.push(format!(
            "is {} KiB; keep a page under 1 MiB (aim under 100 KB): trim it, or keep data in \
             its <page>.state.json.",
            bytes.len() / 1024
        ));
    }
    let text = String::from_utf8_lossy(&bytes);
    // ASCII lowercasing keeps every byte offset.
    let lower = text.to_ascii_lowercase();
    let line = |at: usize| text[..at].matches('\n').count() + 1;
    // Each problem once, with the lines it is on.
    let mut report = |found: Vec<usize>, what: &str| {
        let mut lines: Vec<usize> = found.into_iter().map(line).collect();
        lines.dedup();
        let shown: Vec<String> = lines.iter().take(10).map(usize::to_string).collect();
        let more = if lines.len() > 10 { ", …" } else { "" };
        match lines.len() {
            0 => {}
            1 => problems.push(format!("line {}: {what}", shown[0])),
            _ => problems.push(format!("lines {}{more}: {what}", shown.join(", "))),
        }
    };
    report(
        external(&lower),
        "loads something from the network, which the app blocks; inline it (CSS and \
         scripts in the page, images as inline SVG or data: URLs). Links people tap (<a href>) \
         are fine.",
    );
    for (call, what) in [
        ("fetch(", "fetch"),
        ("xmlhttprequest", "XMLHttpRequest"),
        ("websocket", "WebSocket"),
        ("eventsource", "EventSource"),
        ("sendbeacon", "sendBeacon"),
    ] {
        report(
            words(&lower, call),
            &format!(
                "calls {what}, but the app blocks the network; reach the agent with \
                 vendetta.send(text) and keep data with vendetta.state."
            ),
        );
    }
    for storage in ["localStorage", "sessionStorage", "indexedDB"] {
        report(
            words(&text, storage),
            &format!(
                "uses {storage}, which the app does not keep; use await vendetta.state.load() \
                 and vendetta.state.save(value) instead."
            ),
        );
    }
    let head = &lower[..lower.find("<body").unwrap_or(lower.len())];
    if !["name=\"viewport\"", "name='viewport'", "name=viewport"]
        .iter()
        .any(|name| head.contains(name))
    {
        problems.push(
            "has no viewport; add <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"> \
             to the <head>."
                .into(),
        );
    }
    if !has_title(head) {
        problems.push(
            "has no <title>; add one to the <head>: the app shows it on pins and on what the \
             page sends."
                .into(),
        );
    }
    if !lower.contains("prefers-color-scheme") && !lower.contains("light-dark(") {
        problems.push(
            "has no dark-mode colours; define colours as CSS variables on :root and redefine \
             them in @media (prefers-color-scheme: dark)."
                .into(),
        );
    }
    problems
}

/// Where `word` starts as an identifier, not inside a longer one.
fn words(text: &str, word: &str) -> Vec<usize> {
    let identifier = |ch: char| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$';
    text.match_indices(word)
        .map(|(at, _)| at)
        .filter(|at| !text[..*at].chars().next_back().is_some_and(identifier))
        .filter(|at| {
            !word.ends_with(|ch: char| identifier(ch))
                || !text[at + word.len()..]
                    .chars()
                    .next()
                    .is_some_and(identifier)
        })
        .collect()
}

/// Whether the head has a `<title>` with text.
fn has_title(head: &str) -> bool {
    words(head, "<title").into_iter().any(|at| {
        let rest = &head[at + 6..];
        rest.starts_with(|ch: char| ch == '>' || ch.is_ascii_whitespace())
            && rest.find('>').is_some_and(|open| {
                rest[open + 1..]
                    .find("</title")
                    .is_some_and(|close| !rest[open + 1..open + 1 + close].trim().is_empty())
            })
    })
}

/// Where (lowercased) markup loads an external URL: an attribute that
/// fetches (`src`, a `<link>`'s `href`, `srcset`, `action`, ...), a script
/// setting `.src`, a CSS `url()` or `@import`, or a module `import`.
fn external(lower: &str) -> Vec<usize> {
    let remote = |value: &str| {
        let value = value.trim_start_matches(['"', '\'', '`', ' ']);
        value.starts_with("http:") || value.starts_with("https:") || value.starts_with("//")
    };
    let mut found = Vec::new();
    for attribute in [
        "src",
        "href",
        "srcset",
        "action",
        "formaction",
        "poster",
        "data",
        "background",
    ] {
        for at in words(lower, attribute) {
            let before = lower[..at].chars().next_back();
            let script = before == Some('.');
            if !(script || before.is_some_and(|ch| ch.is_ascii_whitespace())) {
                continue;
            }
            let rest = lower[at + attribute.len()..].trim_start();
            let Some(value) = rest.strip_prefix('=') else {
                continue;
            };
            // An attribute is inside a tag: its `<` comes after the last `>`.
            let inside = lower[..at].rfind('<') > lower[..at].rfind('>');
            if script && attribute != "src" || !script && !inside || !remote(value) {
                continue;
            }
            // Links people tap are navigation, not loads.
            let tag = lower[..at].rfind('<').map(|open| {
                lower[open + 1..]
                    .split(|ch: char| !ch.is_ascii_alphanumeric())
                    .next()
                    .unwrap_or_default()
            });
            if attribute == "href" && !script && matches!(tag, Some("a" | "area")) {
                continue;
            }
            found.push(at);
        }
    }
    for call in ["url(", "@import", "import(", " from "] {
        for (at, _) in lower.match_indices(call) {
            let value = lower[at + call.len()..].trim_start();
            let value = value.strip_prefix("url(").unwrap_or(value);
            if remote(value) {
                found.push(at);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}
