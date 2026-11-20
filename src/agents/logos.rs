//! Harness logos: each SVG variant a declaration carries, checked to be a
//! static square mark, and drawn once as a PNG for clients that draw no SVG.

use anyhow::{Context, Result, bail, ensure};
use resvg::usvg::{self, roxmltree};
use sha2::{Digest, Sha256};

/// The PNG's width and height.
pub(crate) const PNG_SIZE: u32 = 96;
/// The most a PNG may take.
pub(crate) const MAX_PNG_BYTES: usize = 64 * 1024;

/// One checked variant: the SVG as declared, by hash, and its PNG.
#[derive(Clone, Debug)]
pub(crate) struct Variant {
    pub(crate) hash: String,
    pub(crate) svg: Vec<u8>,
    pub(crate) png: Vec<u8>,
}

/// The hex SHA-256 of an SVG's text, which clients cache it by.
pub(crate) fn hash(svg: &str) -> String {
    Sha256::digest(svg.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Checks `svg` and draws it.
pub(crate) fn variant(svg: &str) -> Result<Variant> {
    ensure!(
        svg.len() <= vendetta_protocol::Logo::MAX_BYTES,
        "The logo is over {} KiB",
        vendetta_protocol::Logo::MAX_BYTES / 1024
    );
    check(svg)?;
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).context("The logo's SVG")?;
    let png = draw(&tree)?;
    Ok(Variant {
        hash: hash(svg),
        svg: svg.as_bytes().to_vec(),
        png,
    })
}

/// Elements that run, move, or load something.
const REFUSED: &[&str] = &[
    "script",
    "foreignObject",
    "image",
    "iframe",
    "audio",
    "video",
    "animate",
    "animateMotion",
    "animateTransform",
    "animateColor",
    "set",
    "discard",
];

/// A static SVG: a square `viewBox`, nothing that runs or moves, and no
/// reference to anything outside it.
fn check(svg: &str) -> Result<()> {
    let document = roxmltree::Document::parse(svg).context("The logo is not XML")?;
    let root = document.root_element();
    ensure!(root.tag_name().name() == "svg", "The logo is not an SVG");
    let view_box: Vec<f64> = root
        .attribute("viewBox")
        .context("The logo has no viewBox")?
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .context("The logo's viewBox")?;
    let [_, _, width, height] = view_box[..] else {
        bail!("The logo's viewBox is not four numbers");
    };
    ensure!(
        width > 0.0 && width == height,
        "The logo's viewBox is not square"
    );
    for node in document.descendants() {
        if node.is_element() {
            let name = node.tag_name().name();
            ensure!(!REFUSED.contains(&name), "The logo has <{name}>");
            for attribute in node.attributes() {
                let (attribute, value) = (attribute.name(), attribute.value());
                ensure!(
                    !attribute.to_ascii_lowercase().starts_with("on"),
                    "The logo has an event handler"
                );
                if attribute == "href" {
                    ensure!(value.starts_with('#'), "The logo links outside itself");
                }
                local_urls(value)?;
            }
        } else if let Some(text) = node.text() {
            local_urls(text)?;
            ensure!(
                !text.contains("@import"),
                "The logo's style imports another"
            );
        }
    }
    Ok(())
}

/// Every `url(...)` in `value` names an element of the same document.
fn local_urls(value: &str) -> Result<()> {
    let lowered = value.to_ascii_lowercase();
    let mut rest = lowered.as_str();
    while let Some(at) = rest.find("url(") {
        rest = &rest[at + 4..];
        let target = rest.trim_start().trim_start_matches(['"', '\'']);
        ensure!(target.starts_with('#'), "The logo links outside itself");
    }
    Ok(())
}

fn draw(tree: &usvg::Tree) -> Result<Vec<u8>> {
    let size = tree.size();
    let scale = PNG_SIZE as f32 / size.width().max(size.height());
    let mut pixmap = resvg::tiny_skia::Pixmap::new(PNG_SIZE, PNG_SIZE).context("A logo pixmap")?;
    let offset = |side: f32| (PNG_SIZE as f32 - side * scale) / 2.0;
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale)
        .post_translate(offset(size.width()), offset(size.height()));
    resvg::render(tree, transform, &mut pixmap.as_mut());
    let png = pixmap.encode_png().context("The logo's PNG")?;
    ensure!(png.len() <= MAX_PNG_BYTES, "The logo's PNG is over 64 KiB");
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="16" height="16"><defs><linearGradient id="g"><stop offset="0" stop-color="#f00"/></linearGradient></defs><path d="M2 2H22V22H2Z" fill="url(#g)"/></svg>"##;

    #[test]
    fn a_square_static_mark_is_drawn_as_a_png() {
        let variant = variant(SQUARE).unwrap();
        assert_eq!(variant.hash, hash(SQUARE));
        assert_eq!(variant.hash.len(), 64);
        assert_eq!(variant.svg, SQUARE.as_bytes());
        assert!(variant.png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let header = &variant.png[16..24];
        assert_eq!(header, [0, 0, 0, 96, 0, 0, 0, 96]);
    }

    #[test]
    fn anything_that_runs_moves_or_loads_is_refused() {
        let wrap = |inner: &str| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 10 10">{inner}</svg>"#
            )
        };
        for bad in [
            wrap("<script>alert(1)</script>"),
            wrap("<foreignObject><div/></foreignObject>"),
            wrap(r#"<image href="data:image/png;base64,AA"/>"#),
            wrap(r#"<use xlink:href="https://example.invalid/a.svg#x"/>"#),
            wrap(r#"<use href="other.svg#x"/>"#),
            wrap(r#"<rect width="1" height="1" fill="url(https://example.invalid/x)"/>"#),
            wrap(r#"<rect width="1" height="1" style="fill: url( 'other.svg#x')"/>"#),
            wrap("<style>@import 'x.css';</style>"),
            wrap("<style>rect { fill: url(x.svg#a) }</style>"),
            wrap(r#"<rect width="1" height="1"><animate attributeName="x" to="5"/></rect>"#),
            wrap(r#"<rect width="1" height="1"><set attributeName="x" to="5"/></rect>"#),
            wrap(r#"<rect width="1" height="1" onclick="x()"/>"#),
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 20"><rect width="1" height="1"/></svg>"#.into(),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="1" height="1"/></svg>"#.into(),
            r#"<!DOCTYPE svg [<!ENTITY x "y">]><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">&x;</svg>"#.into(),
            "<html/>".into(),
            "not xml".into(),
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><!-- {} --></svg>"#,
                "x".repeat(vendetta_protocol::Logo::MAX_BYTES)
            ),
        ] {
            assert!(variant(&bad).is_err(), "{bad}");
        }
    }
}
