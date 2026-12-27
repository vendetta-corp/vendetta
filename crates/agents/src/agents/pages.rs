//! `vendetta page`: what agents run on the pages they write for the app.

use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};

#[derive(clap::Subcommand)]
pub enum Command {
    /// Report what would keep a page from working in the Vendetta app, one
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

pub fn command(command: Command) -> Result<()> {
    match command {
        Command::Check { file } => {
            let problems = check(&file, &folder())?;
            if !problems.is_empty() {
                for problem in &problems {
                    println!("{}: {problem}", file.display());
                }
                bail!(
                    "{} problem{} to fix; run vendetta page check again after fixing",
                    problems.len(),
                    if problems.len() == 1 { "" } else { "s" }
                );
            }
            let page = Page::find(&file, &folder())?;
            let (link, note) = page.link(web_link(&page.name));
            println!("ok: link the page as {link}");
            if let Some(note) = note {
                eprintln!("{note}");
            }
            Ok(())
        }
        Command::Link { file } => {
            let page = Page::find(&file, &folder())?;
            let (link, note) = page.link(web_link(&page.name));
            println!("{link}");
            if let Some(note) = note {
                eprintln!("{note}");
            }
            Ok(())
        }
    }
}

/// What keeps a page from working in the app, one fixable problem each:
/// where it lives, then what `page_problems` finds in its HTML.
fn check(file: &Path, folder: &Path) -> Result<Vec<String>> {
    let bytes = std::fs::read(file).with_context(|| format!("Cannot read {}", file.display()))?;
    let mut problems = Vec::new();
    if let Err(error) = Page::find(file, folder) {
        problems.push(format!("{error:#}."));
    }
    problems.extend(vendetta_protocol::page_problems(&bytes));
    Ok(problems)
}

/// Where agents write pages.
pub(super) fn folder() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("pages")
}

/// A page's web link, as this worker's connections make them, and whether it opens in a web app.
fn web_link(page: &str) -> Option<(String, bool)> {
    let socket = vendetta_protocol_rt::socket_path().ok()?;
    let client = vendetta_protocol_rt::Client::connect(&socket, "page").ok()?;
    let (web, name) = client.page_web(page)?;
    Some((web.page(&name), web.has_app()))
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

    /// The page's web link, else its `file://` URL, and what to know of it.
    fn link(&self, web: Option<(String, bool)>) -> (String, Option<String>) {
        let file = format!("file://{}", self.path.display()).replace(' ', "%20");
        match web {
            Some((link, true)) => (link, None),
            Some((link, false)) => {
                let note = format!(
                    "Vendetta's apps open that link. No `web_address` is set, so a browser on \
                     this computer opens the page at {file}"
                );
                (link, Some(note))
            }
            None => (
                file,
                Some(
                    "No app endpoint address is known (no worker, or no app endpoint), so this \
                     is the file's own link: it opens on this host, and the app still shows \
                     the page in the chat."
                        .into(),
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
        let skill = include_str!("../../../../integrations/skills/vendetta-pages/SKILL.md");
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

    #[test]
    fn a_page_without_a_web_link_is_linked_by_its_file() {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("pages");
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("2026-10-29-arms delts.html");
        std::fs::write(&file, "<title>Arms</title>").unwrap();
        let page = Page::find(&file, &folder).unwrap();
        let web = "https://desk.example.ts.net:8743/?page=2026-10-29-arms%20delts".to_owned();
        assert_eq!(page.link(Some((web.clone(), true))), (web.clone(), None));
        let canonical = std::fs::canonicalize(&file).unwrap();
        let local = format!("file://{}", canonical.display()).replace(' ', "%20");
        // Without a web app a browser on this computer needs the file's own.
        let (link, note) = page.link(Some((web.clone(), false)));
        assert_eq!(link, web);
        assert!(note.unwrap().ends_with(&local));
        let (link, note) = page.link(None);
        assert_eq!(link, local);
        assert!(note.unwrap().contains("No app endpoint address"));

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
