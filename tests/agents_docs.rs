//! Agent instructions stay small: the root `AGENTS.md` under 10 KB (Codex reads at most
//! 32 KiB of instructions, the owner's global file included), each area file under 12 KB;
//! and `tests/map.toml` names every test, with globs that match files.

use std::path::{Path, PathBuf};

const ROOT_LIMIT: u64 = 10 * 1024;
const AREA_LIMIT: u64 = 12 * 1024;

fn area_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if !name.starts_with('.') && !matches!(name.as_str(), "target" | "node_modules") {
                area_files(&path, found);
            }
        } else if name == "AGENTS.md" || name == "CLAUDE.md" {
            found.push(path);
        }
    }
}

#[test]
fn agent_instructions_stay_small() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = repo.join("AGENTS.md");
    let size = std::fs::metadata(&root).unwrap().len();
    assert!(
        size < ROOT_LIMIT,
        "AGENTS.md is {size} bytes, over {ROOT_LIMIT}: move area rules into the area's file"
    );

    let mut files = Vec::new();
    for dir in [
        "crates",
        "plugins",
        "integrations",
        "src",
        "web",
        "ios",
        "tests",
        "website",
    ] {
        area_files(&repo.join(dir), &mut files);
    }
    for entry in std::fs::read_dir(repo.join("docs/dev")).unwrap() {
        files.push(entry.unwrap().path());
    }
    assert!(files.len() > 5, "found only {files:?}");
    for file in files {
        let size = std::fs::metadata(&file).unwrap().len();
        assert!(
            size < AREA_LIMIT,
            "{} is {size} bytes, over {AREA_LIMIT}: split the area",
            file.strip_prefix(repo).unwrap().display()
        );
    }
}

#[test]
fn test_map_covers_every_test() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = std::process::Command::new("python3")
        .arg(repo.join("tests/run.py"))
        .arg("--check")
        .current_dir(repo)
        .output()
        .expect("python3 runs tests/run.py");
    assert!(
        output.status.success(),
        "tests/map.toml: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
