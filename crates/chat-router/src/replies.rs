//! Extraction and bounded loading of reply file attachments.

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
) -> Result<Vec<vendetta_media::Image>> {
    image_paths(references, cwd)?
        .into_iter()
        .map(|reference| match reference {
            Reference::File(path) => vendetta_media::Image::read(&path),
            Reference::Local(path) => vendetta_media::Image::read_scoped(
                local_root
                    .ok_or_else(|| anyhow::anyhow!("Exact session artifact root is unavailable"))?,
                &path,
            ),
        })
        .collect()
}

/// The local images, videos, audio files, subtitle files, and documents a final reply links, resolved against the
/// agent's working directory, images first, for history copies. Artifact
/// (`local://`) images are left out: their session root is not known here.
pub fn reply_files(text: &str, cwd: &Path) -> Vec<PathBuf> {
    let resolve = |path: PathBuf| {
        if path.is_absolute() {
            Some(path)
        } else {
            cwd.is_absolute().then(|| cwd.join(path))
        }
    };
    let images = vendetta_media::image_references(text)
        .unwrap_or_default()
        .into_iter()
        .filter_map(
            |target| match vendetta_media::image_reference_path(&target) {
                Ok(Some((false, path))) => resolve(path),
                _ => None,
            },
        );
    // Past a kind's bound live delivery attaches none of that kind, so the
    // history copy takes none either.
    use vendetta_media::video::Linked;
    let linked: Vec<(Linked, PathBuf)> = vendetta_media::video::media_references(text)
        .into_iter()
        .filter_map(|reference| vendetta_media::video::media_reference_path(&reference.target))
        .collect();
    let over = |kind: Linked, bound: usize| {
        linked.iter().filter(|(found, _)| *found == kind).count() > bound
    };
    let refused: Vec<Linked> = [
        (Linked::Video, vendetta_media::video::MAX_VIDEOS),
        (Linked::Audio, vendetta_media::video::MAX_AUDIO),
        (Linked::Subtitles, vendetta_media::subtitles::MAX_LINKS),
        (Linked::File, vendetta_media::file::MAX_FILES),
    ]
    .into_iter()
    .filter(|(kind, bound)| over(*kind, *bound))
    .map(|(kind, _)| kind)
    .collect();
    let videos = linked
        .into_iter()
        .filter(|(kind, _)| !refused.contains(kind))
        .filter_map(|(_, path)| resolve(path));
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
        let Some((scoped, path)) = vendetta_media::image_reference_path(target)? else {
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
    fn history_files_refuse_a_kind_past_its_bound_as_live_delivery_does() {
        let links = |count: usize, extension: &str| -> String {
            (0..count)
                .map(|i| format!("[f](/w/{i}.{extension}) "))
                .collect()
        };
        let files = |text: &str| reply_files(text, Path::new("/w"));
        // Within every bound, all of them.
        let within = format!(
            "{}{}{}",
            links(10, "mp4"),
            links(20, "mp3"),
            links(16, "srt")
        );
        assert_eq!(files(&within).len(), 46);
        // One past a kind's bound drops that kind alone.
        assert_eq!(
            files(&format!("{}{}", links(21, "mp3"), links(2, "mp4"))),
            [PathBuf::from("/w/0.mp4"), PathBuf::from("/w/1.mp4")]
        );
        assert_eq!(
            files(&format!("{}{}", links(11, "mp4"), links(1, "wav"))),
            [PathBuf::from("/w/0.wav")]
        );
        assert_eq!(
            files(&format!("{}{}", links(17, "vtt"), links(1, "mov"))),
            [PathBuf::from("/w/0.mov")]
        );
        // Documents too, linked absolutely; a relative one stays text.
        assert_eq!(
            files(&format!("{}[r](rel.pdf)", links(10, "pdf"))).len(),
            10
        );
        assert_eq!(
            files(&format!("{}{}", links(11, "pdf"), links(1, "mp4"))),
            [PathBuf::from("/w/0.mp4")]
        );
    }

    #[test]
    fn resolves_extracted_references_without_reparsing_markdown() {
        let references = vendetta_media::image_references(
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
