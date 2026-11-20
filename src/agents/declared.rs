//! The harnesses as the worker knows them: each declaration checked once, its
//! logo drawn, in the order clients list them (`harnesses`, `harness_logo`).

use super::logos::{self, Variant};
use anyhow::{Context, Result, ensure};
use std::sync::LazyLock;
use vendetta_protocol::{
    Capability, Declaration, HarnessInfo, IconRef, LogoFormat, LogoRef, Provider,
};

pub(crate) struct Declared {
    pub(crate) declaration: Declaration,
    /// The logo's light and dark variants; none when it declared none or
    /// its logo was refused.
    logo: Option<(Variant, Option<Variant>)>,
}

static DECLARED: LazyLock<Vec<Declared>> = LazyLock::new(|| {
    Provider::ALL
        .into_iter()
        .filter_map(|provider| declare(super::providers::registry::plugin(provider).declaration()))
        .collect()
});

/// Every declared harness, in order.
pub(crate) fn all() -> &'static [Declared] {
    &DECLARED
}

/// A declaration the worker keeps: a refused one is left out, and a refused
/// logo leaves the harness with none.
fn declare(declaration: Declaration) -> Option<Declared> {
    let id = declaration.id.clone();
    if let Err(error) = check(&declaration) {
        eprintln!("Harness {id} refused: {error:#}");
        return None;
    }
    let logo = declaration.icon.logo.as_ref().and_then(|logo| {
        let variants = logos::variant(&logo.svg).and_then(|light| {
            let dark = logo.svg_dark.as_deref().map(logos::variant).transpose()?;
            Ok((light, dark))
        });
        variants
            .inspect_err(|error| eprintln!("Harness {id}'s logo refused: {error:#}"))
            .ok()
    });
    Some(Declared { declaration, logo })
}

fn check(declaration: &Declaration) -> Result<()> {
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

impl Declared {
    /// The harness as clients get it.
    pub(crate) fn info(&self) -> HarnessInfo {
        let declaration = &self.declaration;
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
                logo: self.logo.as_ref().map(|(light, dark)| LogoRef {
                    hash: light.hash.clone(),
                    dark: dark.as_ref().map(|dark| dark.hash.clone()),
                }),
            },
            capabilities: declaration.capabilities.clone(),
            efforts: declaration.efforts.clone(),
            launchable,
            running: true,
            reset_refusal: declaration.refusals.reset.clone(),
        }
    }
}

/// Every harness as clients get it.
pub(crate) fn list() -> Vec<HarnessInfo> {
    all().iter().map(Declared::info).collect()
}

/// A logo variant of harness `id` by its hash, as SVG text or a PNG.
pub(crate) fn logo(id: &str, hash: &str, format: LogoFormat) -> Result<&'static [u8]> {
    let declared = all()
        .iter()
        .find(|declared| declared.declaration.id == id)
        .with_context(|| format!("Unknown harness: {id}"))?;
    let (light, dark) = declared
        .logo
        .as_ref()
        .with_context(|| format!("Harness {id} has no logo"))?;
    let variant = std::iter::once(light)
        .chain(dark)
        .find(|variant| variant.hash == hash)
        .with_context(|| format!("Harness {id} has no logo {hash}"))?;
    Ok(match format {
        LogoFormat::Svg => &variant.svg,
        LogoFormat::Png => &variant.png,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_declaration_and_logo_is_kept() {
        assert_eq!(all().len(), Provider::ALL.len());
        for (declared, provider) in all().iter().zip(Provider::ALL) {
            assert_eq!(declared.declaration.id, provider.as_str());
            let (light, dark) = declared.logo.as_ref().expect("a logo");
            for variant in std::iter::once(light).chain(dark) {
                let id = provider.as_str();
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
    fn a_bad_logo_leaves_the_harness_without_one() {
        let mut declaration =
            super::super::providers::registry::plugin(Provider::Codex).declaration();
        declaration.icon.logo.as_mut().unwrap().svg_dark = Some("<svg><script/></svg>".into());
        let declared = declare(declaration.clone()).unwrap();
        assert!(declared.logo.is_none());
        assert!(declared.info().icon.logo.is_none());
        declaration.icon.color = "red".into();
        assert!(declare(declaration).is_none());
    }
}
