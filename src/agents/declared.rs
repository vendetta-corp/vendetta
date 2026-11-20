//! The harnesses as clients get them (`harnesses`, `harness_logo`): each
//! registered declaration with its logo, checked and drawn once, then each
//! a plugin declared (`harness_plugins`).

use super::logos::{self, Variant};
use super::providers::registry;
use anyhow::{Context, Result, ensure};
use std::sync::LazyLock;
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

/// A declaration the worker keeps: one short name, a terminal icon, and
/// single-word efforts.
pub(crate) fn check(declaration: &Declaration) -> Result<()> {
    let line = |text: &str, max: usize| {
        !text.trim().is_empty()
            && text.chars().count() <= max
            && !text.chars().any(char::is_control)
    };
    ensure!(
        line(&declaration.name, 64),
        "its name is not one short line"
    );
    let icon = &declaration.icon;
    ensure!(
        line(&icon.glyph, 4) && line(&icon.fallback, 32),
        "its glyph or fallback is not a short line"
    );
    ensure!(
        icon.color.len() == 7
            && icon.color.starts_with('#')
            && icon.color[1..].bytes().all(|byte| byte.is_ascii_hexdigit()),
        "its color is not #rrggbb"
    );
    ensure!(
        declaration
            .efforts
            .iter()
            .all(|effort| vendetta_provider::valid_model(effort)),
        "its efforts are not single words"
    );
    if let Some(reset) = &declaration.refusals.reset {
        ensure!(line(reset, 512), "its reset refusal is not one line");
    }
    Ok(())
}

/// A harness as clients get it: what it declared, its logo, and whether it
/// is up.
fn info(declaration: &Declaration, logo: Option<&Variants>, running: bool) -> HarnessInfo {
    let launchable = declaration.has(Capability::Launch)
        && super::harnesses::launchable(Some(declaration.id.as_str())).is_ok();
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
pub(crate) fn list() -> Vec<HarnessInfo> {
    let built_in = registry::all()
        .iter()
        .zip(LOGOS.iter())
        .map(|(harness, logo)| info(&harness.declaration, logo.as_ref(), true));
    built_in.chain(super::harness_plugins::each(info)).collect()
}

/// A logo variant of harness `id` by its hash, as SVG text or a PNG.
pub(crate) fn logo(id: &str, hash: &str, format: LogoFormat) -> Result<Vec<u8>> {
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
        let listed = list();
        let ids: Vec<_> = listed.iter().map(|harness| harness.id.as_str()).collect();
        assert_eq!(
            ids,
            ["codex", "omp", "claude", "opencode", "gemini", "aider"]
        );
        for harness in &listed {
            assert_eq!(harness.launchable, harness.has(Capability::Launch));
            assert!(harness.running);
            let logo = harness.icon.logo.as_ref().expect("a logo");
            assert_eq!(logo.hash.len(), 64);
        }
    }

    #[test]
    fn a_bad_logo_leaves_the_harness_without_one_and_a_bad_icon_is_refused() {
        let mut declaration = registry::get("codex").unwrap().declaration.clone();
        declaration.icon.logo.as_mut().unwrap().svg_dark = Some("<svg><script/></svg>".into());
        assert!(check(&declaration).is_ok());
        assert!(logo_of(&declaration).is_none());
        declaration.icon.color = "red".into();
        assert!(check(&declaration).is_err());
    }
}
