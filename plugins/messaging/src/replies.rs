use anyhow::{Result, ensure};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Reference {
    File(PathBuf),
    Local(PathBuf),
}

pub(crate) fn load(
    references: &[String],
    cwd: &Path,
    local_root: Option<&Path>,
) -> Result<Vec<muxscope_media::Image>> {
    image_paths(references, cwd)?
        .into_iter()
        .map(|reference| match reference {
            Reference::File(path) => muxscope_media::Image::read(&path),
            Reference::Local(path) => muxscope_media::Image::read_scoped(
                local_root
                    .ok_or_else(|| anyhow::anyhow!("Exact session artifact root is unavailable"))?,
                &path,
            ),
        })
        .collect()
}

/// The local images and videos a final reply links, resolved against the
/// agent's working directory, images first, for history copies. Artifact
/// (`local://`) images are left out: their session root is not known here.
pub(crate) fn reply_files(text: &str, cwd: &Path) -> Vec<PathBuf> {
    let resolve = |path: PathBuf| {
        if path.is_absolute() {
            Some(path)
        } else {
            cwd.is_absolute().then(|| cwd.join(path))
        }
    };
    let images = muxscope_media::image_references(text)
        .unwrap_or_default()
        .into_iter()
        .filter_map(
            |target| match muxscope_media::image_reference_path(&target) {
                Ok(Some((false, path))) => resolve(path),
                _ => None,
            },
        );
    let videos = muxscope_media::video::media_references(text)
        .into_iter()
        .filter_map(|target| {
            muxscope_media::video::media_reference_path(&target)
                .filter(|(kind, _)| *kind == muxscope_media::video::Linked::Video)
                .and_then(|(_, path)| resolve(path))
        });
    let mut seen = HashSet::new();
    images
        .chain(videos)
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

/// Resolve only the references extracted from the whole accepted final reply.
fn image_paths(references: &[String], cwd: &Path) -> Result<Vec<Reference>> {
    ensure!(
        references.len() <= 10,
        "An assistant reply may attach at most ten images"
    );
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for target in references {
        let Some((scoped, path)) = muxscope_media::image_reference_path(target)? else {
            continue;
        };
        let reference = if scoped {
            Reference::Local(path)
        } else if path.is_absolute() {
            Reference::File(path)
        } else {
            ensure!(
                cwd.is_absolute(),
                "Relative image requires the agent's exact working directory"
            );
            Reference::File(cwd.join(path))
        };
        if seen.insert(reference.clone()) {
            paths.push(reference);
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_extracted_references_without_reparsing_markdown() {
        let references = muxscope_media::image_references(
            "![plot](out/plot%20one.PNG) [same](/work/project/out/plot%20one.PNG)\n\
             ![absolute](file:///tmp/photo.webp) ![artifact](local://images/plot.png)",
        )
        .unwrap();
        assert_eq!(
            image_paths(&references, Path::new("/work/project")).unwrap(),
            [
                Reference::File(PathBuf::from("/work/project/out/plot one.PNG")),
                Reference::File(PathBuf::from("/tmp/photo.webp")),
                Reference::Local(PathBuf::from("images/plot.png"))
            ]
        );
        assert!(image_paths(&["relative.png".into()], Path::new("")).is_err());
        assert!(image_paths(&["local://../private.png".into()], Path::new("/work")).is_err());
        // A supplied reference is a URL, not another Markdown document.
        assert!(
            image_paths(&["![x](/tmp/private.png)".into()], Path::new("/work"))
                .unwrap()
                .is_empty()
        );
    }
}
