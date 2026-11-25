//! An app's files as one page: the entry HTML's relative `<script src>`,
//! `<link rel="stylesheet" href>`, and `<img src>` (SVG, PNG, JPEG, WebP)
//! inlined, so authors write ordinary files and the page is self-contained.

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;

/// Assembles `entry`; `file` gives an app file's bytes by its path.
pub fn assemble<'a>(entry: &str, file: impl Fn(&str) -> Option<&'a [u8]>) -> Result<String> {
    let html = std::str::from_utf8(file(entry).context("No entry file")?)
        .context("The entry is not UTF-8")?;
    let base = entry.rsplit_once('/').map_or("", |(dir, _)| dir);
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    while let Some(found) = lower[at..].find('<') {
        let open = at + found;
        if lower[open..].starts_with("<!--") {
            let end = lower[open..]
                .find("-->")
                .map_or(html.len(), |end| open + end + 3);
            out.push_str(&html[at..end]);
            at = end;
            continue;
        }
        let name: String = lower[open + 1..]
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric())
            .collect();
        let tag_like =
            lower[open + 1..].starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '/');
        if !tag_like {
            // A `<` that opens no tag is text.
            out.push_str(&html[at..open + 1]);
            at = open + 1;
            continue;
        }
        let close = tag_end(html, open).context("A tag is never closed")?;
        if !matches!(name.as_str(), "script" | "link" | "img" | "style") {
            // Any other tag whole, so nothing inside its attribute values is
            // read as a tag; a raw text element's text as it is, too.
            let end = if RAW_TEXT.contains(&name.as_str()) {
                lower[close..]
                    .find(&format!("</{name}"))
                    .map_or(html.len(), |end| close + end)
            } else {
                close
            };
            out.push_str(&html[at..end]);
            at = end;
            continue;
        }
        let tag = &html[open..close];
        let attributes = attributes(&tag[1 + name.len()..tag.len() - 1]);
        out.push_str(&html[at..open]);
        at = close;
        let get = |key: &str| {
            attributes
                .iter()
                .find(|(k, _)| k == key)
                .and_then(|(_, v)| v.as_deref())
        };
        match name.as_str() {
            "script" => {
                let end = lower[close..]
                    .find("</script")
                    .map(|end| close + end)
                    .context("A <script> is never closed")?;
                match get("src").filter(|src| relative(src)) {
                    Some(src) => {
                        // Inlined, defer and async would do nothing, and a
                        // module could import no file: such a script would run
                        // other than written.
                        for (attribute, why) in [
                            ("defer", "an inlined script runs where it stands"),
                            ("async", "an inlined script runs where it stands"),
                        ] {
                            ensure!(
                                get(attribute).is_none()
                                    && !attributes.iter().any(|(k, _)| k == attribute),
                                "<script src=\"{src}\"> is {attribute}, but {why}: drop {attribute} and put the script at the end of <body>"
                            );
                        }
                        ensure!(
                            !get("type")
                                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("module")),
                            "<script src=\"{src}\"> is a module, but an inlined script can import no file: make it a classic script at the end of <body>"
                        );
                        let text = text_file(&file, base, src)?;
                        let lowered = text.to_ascii_lowercase();
                        ensure!(
                            !lowered.contains("<!--") && !lowered.contains("<script"),
                            "{src} holds \"<!--\" or \"<script\", which inlined would end the page's parsing early: write them split, as '<' + '!--'"
                        );
                        ensure!(
                            html[close..end].trim().is_empty(),
                            "<script src=\"{src}\"> has text of its own"
                        );
                        out.push_str(&rebuild("script", &attributes, &["src"]));
                        out.push_str(&escape_end(&text, "</script"));
                    }
                    // An inline script is copied as is, never read for tags.
                    None => out.push_str(&html[open..end]),
                }
                at = end;
            }
            "style" => {
                let end = lower[close..]
                    .find("</style")
                    .map_or(html.len(), |end| close + end);
                out.push_str(&html[open..end]);
                at = end;
            }
            "link" => {
                let stylesheet = get("rel").is_some_and(|rel| {
                    rel.split_ascii_whitespace()
                        .any(|r| r.eq_ignore_ascii_case("stylesheet"))
                });
                match get("href").filter(|href| stylesheet && relative(href)) {
                    Some(href) => {
                        let text = text_file(&file, base, href)?;
                        out.push_str("<style>");
                        out.push_str(&escape_end(&text, "</style"));
                        out.push_str("</style>");
                    }
                    None => out.push_str(tag),
                }
            }
            _ => match get("src").filter(|src| relative(src)) {
                Some(src) => {
                    let path = resolve(base, src)?;
                    let bytes = file(&path).with_context(|| format!("No file {path}"))?;
                    let mime = image_type(&path)
                        .with_context(|| format!("{path}: an <img> is SVG, PNG, JPEG, or WebP"))?;
                    let data = format!(
                        "data:{mime};base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(bytes)
                    );
                    let mut tag = rebuild("img", &attributes, &["src"]);
                    tag.insert_str(tag.len() - 1, &format!(" src=\"{data}\""));
                    out.push_str(&tag);
                }
                None => out.push_str(tag),
            },
        }
    }
    out.push_str(&html[at..]);
    Ok(out)
}

/// Elements whose content is text, never tags (raw and escapable raw text).
const RAW_TEXT: [&str; 8] = [
    "textarea",
    "title",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
];

/// Where the tag opening at `open` ends, past its `>`, quotes respected.
fn tag_end(html: &str, open: usize) -> Option<usize> {
    let mut quote = None;
    for (i, ch) in html[open..].char_indices() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '>') => return Some(open + i + 1),
            _ => {}
        }
    }
    None
}

/// A tag's attributes, names lowercased, in order.
fn attributes(text: &str) -> Vec<(String, Option<String>)> {
    let text = text.trim_end_matches('/');
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let name_end = rest
            .find(|ch: char| ch.is_ascii_whitespace() || ch == '=')
            .unwrap_or(rest.len());
        let name = rest[..name_end].to_ascii_lowercase();
        rest = rest[name_end..].trim_start();
        let value = if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let (value, left) = match after.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let end = after[1..].find(q).map_or(after.len(), |e| e + 1);
                    (&after[1..end], after.get(end + 1..).unwrap_or(""))
                }
                _ => {
                    let end = after
                        .find(|ch: char| ch.is_ascii_whitespace())
                        .unwrap_or(after.len());
                    (&after[..end], &after[end..])
                }
            };
            rest = left.trim_start();
            Some(decode_entities(value))
        } else {
            None
        };
        if !name.is_empty() {
            out.push((name, value));
        }
    }
    out
}

fn decode_entities(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The tag again without `drop`'s attributes.
fn rebuild(name: &str, attributes: &[(String, Option<String>)], drop: &[&str]) -> String {
    let mut tag = format!("<{name}");
    for (key, value) in attributes {
        if drop.contains(&key.as_str()) {
            continue;
        }
        match value {
            Some(value) => tag.push_str(&format!(
                " {key}=\"{}\"",
                value.replace('&', "&amp;").replace('"', "&quot;")
            )),
            None => tag.push_str(&format!(" {key}")),
        }
    }
    tag.push('>');
    tag
}

/// A reference to one of the app's own files, not an address elsewhere.
fn relative(reference: &str) -> bool {
    let reference = reference.trim();
    !reference.is_empty()
        && !reference.starts_with(['/', '#'])
        && !reference
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|first| first.contains(':'))
}

/// `reference` from the entry's folder, as an app file's path.
fn resolve(base: &str, reference: &str) -> Result<String> {
    let reference = reference.split(['?', '#']).next().unwrap_or_default();
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    for part in reference.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                ensure!(parts.pop().is_some(), "{reference} is outside the app");
            }
            part => parts.push(part),
        }
    }
    Ok(parts.join("/"))
}

fn text_file<'a>(
    file: &impl Fn(&str) -> Option<&'a [u8]>,
    base: &str,
    reference: &str,
) -> Result<String> {
    let path = resolve(base, reference)?;
    let bytes = file(&path).with_context(|| format!("No file {path}"))?;
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_owned()),
        Err(_) => bail!("{path} is not UTF-8 text"),
    }
}

/// Keeps inlined text from closing its tag early.
fn escape_end(text: &str, end: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (found, _) in lower.match_indices(end) {
        out.push_str(&text[at..found]);
        out.push_str("<\\/");
        at = found + 2;
    }
    out.push_str(&text[at..]);
    out
}

pub fn image_type(path: &str) -> Option<&'static str> {
    let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match extension.as_str() {
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn run(files: &[(&str, &str)]) -> Result<String> {
        let map: HashMap<&str, &[u8]> = files.iter().map(|(p, b)| (*p, b.as_bytes())).collect();
        assemble("index.html", |path| map.get(path).copied())
    }

    #[test]
    fn scripts_styles_and_images_are_inlined() {
        let page = run(&[
            (
                "index.html",
                "<head><link rel=\"stylesheet\" href=\"style.css\"><link rel=icon href=\"https://x/i.png\">\
                 <script src='./js/app.js'></script>\
                 <script>const t = '<img src=\"x.png\">';</script></head>\
                 <body><!-- <script src=\"gone.js\"></script> -->\
                 <img alt=\"Logo\" src=\"img/logo.svg\"><img src=\"https://x/y.png\"></body>",
            ),
            ("style.css", "body { color: red }"),
            ("js/app.js", "document.title = '</script>';"),
            ("img/logo.svg", "<svg/>"),
        ])
        .unwrap();
        assert!(
            page.contains("<style>body { color: red }</style>"),
            "{page}"
        );
        assert!(
            page.contains("<link rel=icon href=\"https://x/i.png\">"),
            "{page}"
        );
        assert!(
            page.contains("<script>document.title = '<\\/script>';</script>"),
            "{page}"
        );
        assert!(page.contains("const t = '<img src=\"x.png\">';"), "{page}");
        assert!(
            page.contains("<!-- <script src=\"gone.js\"></script> -->"),
            "{page}"
        );
        assert!(
            page.contains("<img alt=\"Logo\" src=\"data:image/svg+xml;base64,PHN2Zy8+\">"),
            "{page}"
        );
        assert!(page.contains("<img src=\"https://x/y.png\">"), "{page}");
    }

    /// Every app the repository ships assembles to a page whose scripts and
    /// styles are its files' text, in the entry's order, and nothing it
    /// referred to is left to load.
    #[test]
    fn every_shipped_app_assembles_whole() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../marketplace");
        let folders = crate::manifest::read_folders(&dir).unwrap();
        assert!(!folders.is_empty());
        for folder in folders {
            let app = &folder.app;
            let bytes = |path: &str| {
                app.files
                    .iter()
                    .position(|f| f.path == path)
                    .map(|i| folder.bytes[i].as_slice())
            };
            let page = assemble(&app.entry, bytes).unwrap();
            let entry = std::str::from_utf8(bytes(&app.entry).unwrap()).unwrap();
            let lower = page.to_ascii_lowercase();
            for (tag, attribute) in [("<script", "src="), ("<link", "stylesheet")] {
                assert!(
                    !lower.match_indices(tag).any(|(at, _)| {
                        let end = lower[at..].find('>').map_or(lower.len(), |e| at + e);
                        lower[at..end].contains(attribute)
                    }),
                    "{}: a {tag} still loads a file",
                    app.id
                );
            }
            let mut at = 0;
            for reference in entry
                .match_indices("src=\"")
                .chain(entry.match_indices("href=\""))
                .map(|(i, m)| {
                    let rest = &entry[i + m.len()..];
                    (i, &rest[..rest.find('"').unwrap()])
                })
                .filter(|(_, r)| r.ends_with(".js") || r.ends_with(".css"))
                .collect::<std::collections::BTreeMap<_, _>>()
                .into_values()
            {
                let text = std::str::from_utf8(bytes(reference).unwrap()).unwrap();
                let found = page[at..].find(text).unwrap_or_else(|| {
                    panic!("{}: {reference} is not inlined whole, in order", app.id)
                });
                at += found + text.len();
            }
        }
    }

    #[test]
    fn tags_inside_attribute_values_and_raw_text_stay_as_written() {
        let page = run(&[
            (
                "index.html",
                "<button onclick=\"show('<img src=a.png>')\">x</button>\
                 <textarea><img src=a.png></textarea><title>a <img src=a.png></title>\
                 <template><img src=a.png></template>",
            ),
            ("a.png", "png"),
        ])
        .unwrap();
        assert!(
            page.contains("onclick=\"show('<img src=a.png>')\""),
            "{page}"
        );
        assert!(
            page.contains("<textarea><img src=a.png></textarea>"),
            "{page}"
        );
        assert!(page.contains("<title>a <img src=a.png></title>"), "{page}");
        // A template's content is markup: its image is inlined like any other.
        assert!(
            page.contains("<template><img src=\"data:image/png;base64,"),
            "{page}"
        );
        assert!(run(&[("index.html", "a < b and 1<2")]).unwrap() == "a < b and 1<2");
    }

    #[test]
    fn scripts_that_would_run_otherwise_inlined_are_refused() {
        for (tag, says) in [
            ("<script defer src=\"app.js\"></script>", "is defer"),
            ("<script async src=\"app.js\"></script>", "is async"),
            (
                "<script type=\"module\" src=\"app.js\"></script>",
                "is a module",
            ),
        ] {
            let error = run(&[("index.html", tag), ("app.js", "x()")]).unwrap_err();
            assert!(format!("{error:#}").contains(says), "{tag}: {error:#}");
        }
        let error = run(&[
            ("index.html", "<script src=\"app.js\"></script><p>after</p>"),
            ("app.js", "const s = '<!--<script>';"),
        ])
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("ending")
                || format!("{error:#}").contains("end the page"),
            "{error:#}"
        );
    }

    #[test]
    fn a_missing_or_outside_file_fails() {
        let missing = run(&[("index.html", "<script src=\"app.js\"></script>")]).unwrap_err();
        assert!(format!("{missing:#}").contains("No file app.js"));
        let outside = run(&[("index.html", "<img src=\"../x.png\">")]).unwrap_err();
        assert!(format!("{outside:#}").contains("outside the app"));
        let kind = run(&[("index.html", "<img src=\"a.gif\">"), ("a.gif", "x")]).unwrap_err();
        assert!(format!("{kind:#}").contains("SVG, PNG"));
    }
}
