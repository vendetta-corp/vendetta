//! `muxscope page`: what agents run on the pages they write for the app.

use crate::config::Config;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Print a page's web link, which opens it in the web client and, in a
    /// reply, shows it in the app's chat.
    Link {
        /// The page: an .html file in the pages folder.
        file: PathBuf,
    },
}

pub(crate) fn command(config: &Config, command: Command) -> Result<()> {
    match command {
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

    fn config(source: &str) -> Config {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), source).unwrap();
        Config::load(Some(file.path().into())).unwrap()
    }

    #[test]
    fn links_come_from_the_app_endpoint_s_public_url() {
        let app = "[master]\nsocket = '/tmp/muxscope-page-test.sock'\n\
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
