//! The harnesses as clients get them (`harnesses`, `harness_logo`): each
//! registered declaration with its logo, checked and drawn once, then each
//! a plugin declared (`harness_plugins`).

use super::logos::{self, Variant};
use anyhow::{Context, Result};
use std::sync::LazyLock;
use vendetta_base::harnesses as registry;
use vendetta_protocol::{Capability, Declaration, HarnessInfo, IconRef, LogoFormat, LogoRef};

/// A harness's logo: its light variant and, when declared, its dark one.
pub(crate) type Variants = (Variant, Option<Variant>);

/// Each registered harness's logo, drawn on first use; none when it declared
/// none or its logo was refused.
static LOGOS: LazyLock<Vec<Option<Variants>>> = LazyLock::new(|| {
    registry::all()
        .iter()
        .map(|harness| logo_of(&harness.declaration))
        .collect()
});

pub(crate) fn logo_of(declaration: &Declaration) -> Option<Variants> {
    let logo = declaration.icon.logo.as_ref()?;
    let variants = logos::variant(&logo.svg).and_then(|light| {
        let dark = logo.svg_dark.as_deref().map(logos::variant).transpose()?;
        Ok((light, dark))
    });
    variants
        .inspect_err(|error| eprintln!("Harness {}'s logo refused: {error:#}", declaration.id))
        .ok()
}

/// A harness as clients get it: what it declared, its logo, and whether it
/// is up.
fn info(declaration: &Declaration, logo: Option<&Variants>, running: bool) -> HarnessInfo {
    let launchable = declaration.has(Capability::Launch)
        && super::harnesses::launchable(Some(declaration.id.as_str())).is_ok()
        && super::harnesses::resolves(declaration.id.as_str());
    HarnessInfo {
        id: declaration.id.clone(),
        name: declaration.name.clone(),
        icon: IconRef {
            glyph: declaration.icon.glyph.clone(),
            fallback: declaration.icon.fallback.clone(),
            color: declaration.icon.color.clone(),
            large_glyph: declaration.icon.large_glyph,
            logo: logo.map(|(light, dark)| LogoRef {
                hash: light.hash.clone(),
                dark: dark.as_ref().map(|dark| dark.hash.clone()),
            }),
        },
        capabilities: declaration.capabilities.clone(),
        efforts: declaration.efforts.clone(),
        launchable,
        running,
        reset_refusal: declaration.refusals.reset.clone(),
    }
}

/// Every harness as clients get it, in order: the built-in ones, which are
/// always up, then those plugins declared.
pub fn list() -> Vec<HarnessInfo> {
    let built_in = registry::all()
        .iter()
        .zip(LOGOS.iter())
        .map(|(harness, logo)| info(&harness.declaration, logo.as_ref(), true));
    built_in.chain(super::harness_plugins::each(info)).collect()
}

/// A logo variant of harness `id` by its hash, as SVG text or a PNG.
pub fn logo(id: &str, hash: &str, format: LogoFormat) -> Result<Vec<u8>> {
    let logo = match registry::all()
        .iter()
        .position(|harness| harness.declaration.id == id)
    {
        Some(index) => LOGOS[index].clone(),
        None => {
            super::harness_plugins::logo(id).with_context(|| format!("Unknown harness: {id}"))?
        }
    };
    let (light, dark) = logo.with_context(|| format!("Harness {id} has no logo"))?;
    let variant = std::iter::once(light)
        .chain(dark)
        .find(|variant| variant.hash == hash)
        .with_context(|| format!("Harness {id} has no logo {hash}"))?;
    Ok(match format {
        LogoFormat::Svg => variant.svg,
        LogoFormat::Png => variant.png,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_logo_is_kept() {
        for (harness, variants) in registry::all().iter().zip(LOGOS.iter()) {
            let id = harness.id().as_str();
            if [
                vendetta_layers_testing::BRIDGED,
                vendetta_layers_testing::STRICT,
                registry::PROGRAM,
            ]
            .contains(&id)
            {
                continue;
            }
            let (light, dark) = variants.as_ref().expect("a logo");
            for variant in std::iter::once(light).chain(dark) {
                assert_eq!(
                    logo(id, &variant.hash, LogoFormat::Svg).unwrap(),
                    variant.svg
                );
                assert_eq!(
                    logo(id, &variant.hash, LogoFormat::Png).unwrap(),
                    variant.png
                );
            }
        }
        assert!(logo("codex", "00", LogoFormat::Png).is_err());
        assert!(logo("unknown", "00", LogoFormat::Png).is_err());
    }

    #[test]
    fn listed_harnesses_carry_launchable_and_logo_hashes() {
        vendetta_layers_testing::serve();
        let listed = list();
        let ids: Vec<_> = listed.iter().map(|harness| harness.id.as_str()).collect();
        use vendetta_base::harnesses::PROGRAM;
        use vendetta_layers_testing::{
            BRIDGED, CARRIED, KEYED, MATCHED, RECORDED, ROUTED, SCREENED, SELF_SHOWN, SHARED,
            STORED, STRICT, TITLED, WATCHED,
        };
        assert_eq!(
            ids,
            [
                "fixture", BRIDGED, STRICT, RECORDED, WATCHED, STORED, TITLED, SCREENED, KEYED,
                MATCHED, SHARED, SELF_SHOWN, ROUTED, CARRIED, PROGRAM
            ]
        );
        for harness in &listed {
            // Launchable only while its program, here its id, is on PATH.
            assert_eq!(
                harness.launchable,
                harness.has(Capability::Launch)
                    && crate::agents::harnesses::resolves(harness.id.as_str())
            );
            assert!(harness.running);
            if [
                BRIDGED, STRICT, RECORDED, WATCHED, STORED, TITLED, SCREENED, KEYED, MATCHED,
                SHARED, SELF_SHOWN, ROUTED, CARRIED, PROGRAM,
            ]
            .contains(&harness.id.as_str())
            {
                assert!(harness.icon.logo.is_none(), "the fixtures declare none");
                continue;
            }
            let logo = harness.icon.logo.as_ref().expect("a logo");
            assert_eq!(logo.hash.len(), 64);
        }
    }

    #[test]
    fn a_bad_logo_leaves_the_harness_without_one_and_a_bad_icon_is_refused() {
        vendetta_layers_testing::serve();
        let mut declaration = registry::get("fixture").unwrap().declaration.clone();
        declaration.icon.logo.as_mut().unwrap().svg_dark = Some("<svg><script/></svg>".into());
        assert!(vendetta_harness::check(&declaration).is_ok());
        assert!(logo_of(&declaration).is_none());
        declaration.icon.color = "red".into();
        assert!(vendetta_harness::check(&declaration).is_err());
    }
}
