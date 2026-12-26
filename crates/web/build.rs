//! Packs the built web app into the program: the files of `VENDETTA_WEB_DIST`, web/dist's whole
//! path. Without it the program holds none and says so when run, so other builds need no Bun.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// What only a page at an address of its own has: a page a computer serves keeps no copy of itself,
/// and on an iPhone its installed app would start unpaired.
const INSTALLED: &str = r#"<link rel="apple-touch-icon" href="./icon-180.png" />
    <link rel="manifest" href="./manifest.webmanifest" />
  </head>"#;

fn main() {
    println!("cargo::rerun-if-env-changed=VENDETTA_WEB_DIST");
    println!("cargo::rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut list = String::from("&[\n");
    if let Some(dist) = env::var_os("VENDETTA_WEB_DIST").filter(|dist| !dist.is_empty()) {
        let dist = PathBuf::from(dist);
        assert!(dist.is_absolute(), "VENDETTA_WEB_DIST is a whole path");
        println!("cargo::rerun-if-changed={}", dist.display());
        let mut files = Vec::new();
        collect(&dist, &mut files);
        files.sort();
        for file in files {
            let name = file.strip_prefix(&dist).unwrap().to_str().unwrap();
            let mut from = file.clone();
            if name == "index.html" {
                // The page reads here that no computer serves it (web/src/model/apart.ts).
                let page = fs::read_to_string(&file).unwrap();
                assert!(
                    page.contains("<html ") && page.contains("</head>"),
                    "index.html has no <html> tag or no </head>"
                );
                let page = page
                    .replacen("<html ", "<html data-apart ", 1)
                    .replacen("</head>", INSTALLED, 1);
                from = out.join("index.html");
                fs::write(&from, page).unwrap();
            }
            list.push_str(&format!(
                "(\"/{name}\", include_bytes!({:?})),\n",
                from.to_str().unwrap()
            ));
        }
        assert!(
            list.contains("(\"/index.html\""),
            "{} holds no built web app: cd web && bun run build",
            dist.display()
        );
    }
    list.push(']');
    fs::write(out.join("files.rs"), list).unwrap();
}

fn collect(folder: &Path, files: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(folder).unwrap_or_else(|e| panic!("{}: {e}", folder.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, files);
        } else {
            files.push(path);
        }
    }
}
