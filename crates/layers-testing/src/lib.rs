//! What the layer crates' and the binary's tests share: the harnesses a test
//! process serves itself in place of the owner's plugins ([`serve`]), and a
//! short temporary directory ([`tempdir`]), and what ends a test's tmux
//! servers however it ends ([`reaper::OnExit`]). Only
//! dev-dependencies name this crate, so no build the owner runs has them.

pub mod fixture;
pub mod reaper;

use std::sync::Once;
use vendetta_harness::Plugin;
use vendetta_protocol::Declaration;

/// The harness the tests of what the worker does for a harness with a native
/// bridge reach: its declaration alone, and none built in declares one.
pub const BRIDGED: &str = "bridged";

/// The harness the tests of what the worker does for a harness whose
/// transcript header holds the directory a conversation resumes in reach:
/// the fixture's transcripts, declared `transcript_cwd`; it takes a name at launch.
pub const STRICT: &str = "strict";

/// Makes this a test process serving the fixture harnesses
/// (`vendetta_base::harnesses::serve_in_process`). Every test that reaches a
/// harness, tmux, or the plugins calls it first; later calls do nothing.
pub fn serve() {
    static SERVED: Once = Once::new();
    SERVED.call_once(|| {
        vendetta_base::harnesses::serve_in_process(vec![&fixture::Fixture, &Bridged, &Strict])
    });
}

struct Bridged;

impl Plugin for Bridged {
    fn id(&self) -> &'static str {
        BRIDGED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": BRIDGED,
            "name": "Bridged",
            "icon": {"glyph": "B", "fallback": "Bridged", "color": "#123456"},
            "capabilities": [
                "mod_bridge",
                "native_interaction",
                "names_at_launch",
                "idle_bookkeeping",
                "titles_pane",
            ],
            "detect": {"names": ["bridged-agent"]},
        }))
        .unwrap()
    }
}

struct Strict;

impl Plugin for Strict {
    fn id(&self) -> &'static str {
        STRICT
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": STRICT,
            "name": "Strict",
            "icon": {"glyph": "S", "fallback": "Strict", "color": "#654321"},
            "capabilities": ["launch", "transcripts", "transcript_cwd", "names_at_launch"],
            "detect": {"names": ["strict-agent"]},
        }))
        .unwrap()
    }
    fn session_roots(&self, home: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
        fixture::Fixture.session_roots(home)
    }
    fn session_layout(&self, id: &str) -> Option<vendetta_harness::SessionLayout> {
        fixture::Fixture.session_layout(id)
    }
    fn session_header(
        &self,
        reader: &mut dyn std::io::BufRead,
        id: &str,
    ) -> Option<(String, String)> {
        fixture::Fixture.session_header(reader, id)
    }
    fn resume_arguments<'a>(
        &self,
        target: &vendetta_harness::ResumeTarget<'a>,
    ) -> anyhow::Result<Vec<&'a str>> {
        fixture::Fixture.resume_arguments(target)
    }
    fn name_arguments(&self, name: &str) -> Vec<String> {
        vec!["--name".into(), name.into()]
    }
}

/// A temporary directory with a short, canonical path. On macOS the usual
/// one lies behind the `/var` symlink and is long for a socket's path.
pub fn tempdir() -> std::io::Result<tempfile::TempDir> {
    if cfg!(target_os = "macos") {
        tempfile::Builder::new()
            .prefix("mx")
            .tempdir_in("/private/tmp")
    } else {
        tempfile::tempdir()
    }
}
