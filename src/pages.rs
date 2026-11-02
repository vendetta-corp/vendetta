//! `muxscope page`: what agents run on the pages they write for the app.

use crate::config::Config;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Report what would keep a page from working in the Muxscope app, one
    /// fixable problem a line; with none, print its web link.
    Check {
        /// The page: an .html file in the pages folder.
        file: PathBuf,
    },
    /// Print a page's web link, which opens it in the web client and, in a
    /// reply, shows it in the app's chat.
    Link {
        /// The page: an .html file in the pages folder.
        file: PathBuf,
    },
}

pub(crate) fn command(config: &Config, command: Command) -> Result<()> {
    match command {
        Command::Check { file } => {
            let problems = check(&file, &folder())?;
            if !problems.is_empty() {
                for problem in &problems {
                    println!("{}: {problem}", file.display());
                }
                bail!(
                    "{} problem{} to fix; run muxscope page check again after fixing",
                    problems.len(),
                    if problems.len() == 1 { "" } else { "s" }
                );
            }
            let (link, note) = Page::find(&file, &folder())?.link(public_url(config).as_deref());
            println!("ok: link the page as {link}");
            if let Some(note) = note {
                eprintln!("{note}");
            }
            Ok(())
        }
        Command::Link { file } => {
            let page = Page::find(&file, &folder())?;
            let (link, note) = page.link(public_url(config).as_deref());
            println!("{link}");
            if let Some(note) = note {
                eprintln!("{note}");
            }
            Ok(())
        }
    }
}

/// Above this a page is too large; the app takes none over 2 MiB.
const MAX_PAGE_BYTES: u64 = 1024 * 1024;

/// What keeps a page from working in the app, one fixable problem each:
/// where it lives, its size, what it loads from the network, the storage
/// the app does not keep, and the head and colours every page needs.
fn check(file: &Path, folder: &Path) -> Result<Vec<String>> {
    let bytes = std::fs::read(file).with_context(|| format!("Cannot read {}", file.display()))?;
    let mut problems = Vec::new();
    if let Err(error) = Page::find(file, folder) {
        problems.push(format!("{error:#}."));
    }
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
                 muxscope.send(text) and keep data with muxscope.state."
            ),
        );
    }
    for storage in ["localStorage", "sessionStorage", "indexedDB"] {
        report(
            words(&text, storage),
            &format!(
                "uses {storage}, which the app does not keep; use await muxscope.state.load() \
                 and muxscope.state.save(value) instead."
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
    Ok(problems)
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

/// Where agents write pages.
pub(crate) fn folder() -> PathBuf {
    muxscope_protocol::state_directory().join("pages")
}

/// The app endpoint's `public_url`, while the messaging plugin runs it.
fn public_url(config: &Config) -> Option<String> {
    let messaging = config
        .plugins
        .get(crate::plugins::MESSAGING)
        .filter(|plugin| plugin.enabled)?;
    Some(
        messaging
            .setting(&["app", "public_url"])?
            .as_str()?
            .to_owned(),
    )
}

/// A page file: its canonical path and its name without `.html`.
struct Page {
    path: PathBuf,
    name: String,
}

impl Page {
    /// A regular `.html` file directly inside the pages folder.
    fn find(file: &Path, folder: &Path) -> Result<Self> {
        let path = std::fs::canonicalize(file)
            .with_context(|| format!("{} does not exist", file.display()))?;
        ensure!(path.is_file(), "{} is not a file", file.display());
        let inside = std::fs::canonicalize(folder)
            .is_ok_and(|folder| path.parent() == Some(folder.as_path()));
        ensure!(
            inside,
            "{} is outside the pages folder; save it in {}",
            file.display(),
            folder.display()
        );
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".html"))
            .filter(|name| !name.is_empty() && !name.starts_with('.'))
            .with_context(|| format!("Name {} <name>.html", file.display()))?
            .to_owned();
        Ok(Self { path, name })
    }

    /// The page's web link for `public_url`, else its `file://` URL and why.
    fn link(&self, public_url: Option<&str>) -> (String, Option<&'static str>) {
        match public_url.and_then(|url| muxscope_protocol::page_link(url, &self.name)) {
            Some(link) => (link, None),
            None => (
                format!("file://{}", self.path.display()).replace(' ', "%20"),
                Some(
                    "No [plugins.messaging.app] public_url is configured, so this is the file's \
                     own link: it opens on this computer, and the app still shows the page in \
                     the chat.",
                ),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The starter template the pages skill gives agents.
    fn template() -> String {
        let skill = include_str!("../integrations/skills/muxscope-pages/SKILL.md");
        let start = skill.find("## Starter").unwrap();
        let html = &skill[start..];
        let html = &html[html.find("```html\n").unwrap() + 8..];
        html[..html.find("\n```").unwrap()].to_owned()
    }

    fn checked(html: &str) -> Vec<String> {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("pages");
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("page.html");
        std::fs::write(&file, html).unwrap();
        check(&file, &folder).unwrap()
    }

    #[test]
    fn the_skill_s_starter_template_passes() {
        let template = template();
        assert!(template.starts_with("<!doctype html>") && template.ends_with("</html>"));
        assert_eq!(checked(&template), Vec::<String>::new());
    }

    #[test]
    fn checks_report_each_problem_on_its_line_with_its_fix() {
        let page = "<!doctype html><html><head>\n\
            <link rel=\"stylesheet\" href=\"https://cdn.example/x.css\">\n\
            <script src='//cdn.example/x.js'></script>\n\
            <style>@import url(https://fonts.example/a.css); .x { background: url( \"http://x/y.png\" ) }</style>\n\
            </head><body>\n\
            <a href=\"https://www.strengthlog.com/ez-curl/\">Form</a> <img data-src=\"https://x/y.png\">\n\
            <script>\n\
            const saved = localStorage.getItem('k'); localStorage.setItem('k', 1);\n\
            sessionStorage.clear(); indexedDB.open('x');\n\
            fetch('/api'); prefetch(1); new XMLHttpRequest(); new WebSocket('wss://x');\n\
            img.src = 'https://x/y.png'; const data = 'https://not-loaded.example';\n\
            import('https://x/m.js');\n\
            </script></body></html>";
        let problems = checked(page);
        let starts = |prefix: &str| {
            problems
                .iter()
                .filter(|line| line.starts_with(prefix))
                .count()
        };
        assert_eq!(
            problems
                .iter()
                .filter(|line| line.contains("network, which the app blocks"))
                .count(),
            1,
            "{problems:#?}"
        );
        assert!(
            problems.contains(&"lines 2, 3, 4, 11, 12: loads something from the network, which the app blocks; inline it (CSS and scripts in the page, images as inline SVG or data: URLs). Links people tap (<a href>) are fine.".to_owned()),
            "{problems:#?}"
        );
        assert_eq!(starts("line 8: uses localStorage"), 1, "{problems:#?}");
        assert_eq!(starts("line 9: uses sessionStorage"), 1);
        assert_eq!(starts("line 9: uses indexedDB"), 1);
        assert_eq!(starts("line 10: calls fetch"), 1);
        assert_eq!(starts("line 10: calls XMLHttpRequest"), 1);
        assert_eq!(starts("line 10: calls WebSocket"), 1);
        assert!(
            problems
                .iter()
                .any(|line| line.starts_with("has no viewport"))
        );
        assert!(
            problems
                .iter()
                .any(|line| line.starts_with("has no <title>"))
        );
        assert!(
            problems
                .iter()
                .any(|line| line.starts_with("has no dark-mode colours"))
        );
        assert_eq!(problems.len(), 10, "{problems:#?}");
    }

    #[test]
    fn pages_outside_the_folder_or_too_large_are_reported() {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("pages");
        std::fs::create_dir(&folder).unwrap();
        let outside = directory.path().join("page.html");
        std::fs::write(&outside, template()).unwrap();
        let problems = check(&outside, &folder).unwrap();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("outside the pages folder"),
            "{problems:?}"
        );
        let large = folder.join("large.html");
        std::fs::write(&large, template() + &" ".repeat(1024 * 1024)).unwrap();
        let problems = check(&large, &folder).unwrap();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("is 1"), "{problems:?}");
        assert!(check(&folder.join("missing.html"), &folder).is_err());
    }

    fn config(source: &str) -> Config {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), source).unwrap();
        Config::load(Some(file.path().into())).unwrap()
    }

    #[test]
    fn links_come_from_the_app_endpoint_s_public_url() {
        let app = "[plugins.host-tmux]\nsocket = '/tmp/muxscope-page-test.sock'\n\
                   [plugins.messaging.app]\npublic_url = 'wss://arch.example.ts.net:8743/v1'\n";
        assert_eq!(
            public_url(&config(app)).as_deref(),
            Some("wss://arch.example.ts.net:8743/v1")
        );
        let disabled = format!("{app}[plugins.messaging]\nenabled = false\n");
        assert!(
            config(&disabled).plugins["messaging"]
                .setting(&["app", "public_url"])
                .is_some()
        );
        assert_eq!(public_url(&config(&disabled)), None);
        assert_eq!(public_url(&config("")), None);

        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("pages");
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("2026-10-29-arms delts.html");
        std::fs::write(&file, "<title>Arms</title>").unwrap();
        let page = Page::find(&file, &folder).unwrap();
        assert_eq!(
            page.link(public_url(&config(app)).as_deref()),
            (
                "https://arch.example.ts.net:8743/?page=2026-10-29-arms%20delts".to_owned(),
                None
            )
        );
        let (link, note) = page.link(None);
        let canonical = std::fs::canonicalize(&file).unwrap();
        assert_eq!(
            link,
            format!("file://{}", canonical.display()).replace(' ', "%20")
        );
        assert!(note.unwrap().contains("public_url"));

        std::fs::write(directory.path().join("outside.html"), "x").unwrap();
        std::fs::write(folder.join("notes.txt"), "x").unwrap();
        std::os::unix::fs::symlink(
            directory.path().join("outside.html"),
            folder.join("link.html"),
        )
        .unwrap();
        for refused in [
            "outside.html",
            "pages/notes.txt",
            "pages/link.html",
            "pages/missing.html",
        ] {
            assert!(
                Page::find(&directory.path().join(refused), &folder).is_err(),
                "{refused}"
            );
        }
    }
}
