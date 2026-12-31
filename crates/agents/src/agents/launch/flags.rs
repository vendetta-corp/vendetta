//! The flags a harness takes a model and an effort as, found among a
//! launch's other arguments.
use anyhow::Result;
use std::collections::BTreeMap;

/// One, as its harness writes it: `--name=value`, or `--name=setting=value`
/// for one setting of a flag that takes many.
#[derive(Clone)]
struct Flag {
    name: String,
    setting: Option<String>,
    /// The one-letter name its harness declares for it, as `-m`.
    short: Option<String>,
    /// It gives the model, not the effort.
    model: bool,
}

#[derive(Clone)]
pub(crate) struct ChoiceFlags(Vec<Flag>);

/// `own`, a saved launch's arguments, without the model it was started on where
/// `provider`'s harness refuses one by now: its terminal would end on it.
pub(super) fn still_taken(provider: &str, own: Vec<String>) -> Vec<String> {
    let refused = vendetta_base::harnesses::get(provider)
        .is_some_and(|harness| harness.declaration.refusals.model.is_some());
    if !refused {
        return own;
    }
    let model = ChoiceFlags::written(&["--model=".into()], &BTreeMap::new());
    let (dropped, kept) = model.split(&own);
    if !dropped.is_empty() {
        eprintln!(
            "A {provider} agent is resumed without the model it was started on: {provider} takes none at launch"
        );
    }
    kept
}

/// `model` as `provider`'s harness writes it, without the effort its id may name.
pub(crate) fn model_apart(provider: &str, model: &str) -> Result<Option<String>> {
    let choice = crate::agents::harnesses::Choice {
        model: Some(model.to_owned()),
        effort: None,
    };
    let written = crate::agents::harnesses::arguments(provider, &choice)?;
    Ok(ChoiceFlags::of(provider)?.parts().0.value(&written))
}

impl ChoiceFlags {
    /// Those that give the model, and those that give the effort.
    fn parts(self) -> (Self, Self) {
        let (models, efforts) = self.0.into_iter().partition(|flag| flag.model);
        (Self(models), Self(efforts))
    }

    /// `kept`, flags that stay beside `own`, a launch's own arguments, as they
    /// fit those: where `own` picks an effort alone, a model among them is
    /// written without the effort its id may name; where it picks a model
    /// alone, an effort that model doesn't take goes.
    pub(crate) fn fitting(
        self,
        provider: &str,
        kept: Vec<String>,
        own: &[String],
    ) -> Result<Vec<String>> {
        use crate::agents::harnesses::{Choice, arguments, takes};
        let (models, efforts) = self.parts();
        match (models.value(own), efforts.value(own)) {
            (None, Some(_)) => {
                let Some(model) = models.value(&kept) else {
                    return Ok(kept);
                };
                let choice = Choice {
                    model: Some(model),
                    effort: None,
                };
                let (mut written, _) = models.split(&arguments(provider, &choice)?);
                written.extend(models.split(&kept).1);
                Ok(written)
            }
            (Some(model), None)
                if efforts
                    .value(&kept)
                    .is_some_and(|effort| !takes(provider, &model, &effort)) =>
            {
                Ok(efforts.split(&kept).1)
            }
            _ => Ok(kept),
        }
    }

    /// The value the last of these flags in `arguments` gives.
    fn value(&self, mut arguments: &[String]) -> Option<String> {
        let mut last = None;
        while !arguments.is_empty() {
            let found = self.found(arguments);
            let taken = found.as_ref().map_or(1, |(taken, _)| *taken);
            last = found.and_then(|(_, value)| value).or(last);
            arguments = &arguments[taken..];
        }
        last
    }

    /// Those `provider`'s harness starts a picked model and effort with.
    pub(crate) fn of(provider: &str) -> Result<Self> {
        let harness = vendetta_base::harnesses::get(provider);
        let choice = |model: Option<&str>, effort: Option<String>| {
            crate::agents::harnesses::arguments(
                provider,
                &crate::agents::harnesses::Choice {
                    model: model.map(str::to_owned),
                    effort,
                },
            )
        };
        let effort = harness
            .as_ref()
            .and_then(|harness| harness.declaration.efforts.first().cloned());
        // One that takes no model at launch has no flag for it.
        let model = harness
            .as_ref()
            .is_none_or(|harness| harness.declaration.refusals.model.is_none())
            .then_some("model");
        let shorts = harness
            .map(|harness| harness.declaration.short_flags.clone())
            .unwrap_or_default();
        // Apart: a harness may write both as one model.
        let mut flags = Self::written(&choice(model, None)?, &shorts).0;
        for flag in &mut flags {
            flag.model = true;
        }
        flags.extend(Self::written(&choice(None, effort)?, &shorts).0);
        Ok(Self(flags))
    }

    /// Those `written`, a harness's `--name=value` arguments, are, with their
    /// one-letter names among `shorts`.
    pub(crate) fn written(written: &[String], shorts: &BTreeMap<String, String>) -> Self {
        Self(
            written
                .iter()
                .filter_map(|argument| argument.split_once('='))
                .map(|(name, value)| Flag {
                    name: name.to_owned(),
                    setting: value.split_once('=').map(|(setting, _)| setting.to_owned()),
                    short: shorts
                        .get(name)
                        .filter(
                            |short| matches!(short.as_bytes(), [b'-', letter] if *letter != b'-'),
                        )
                        .cloned(),
                    model: false,
                })
                .collect(),
        )
    }

    /// How many of `arguments`' first are one of these flags: `--name=value`,
    /// `--name value`, `-n value`, `-nvalue`, or `-n=value`.
    pub(crate) fn leads(&self, arguments: &[String]) -> Option<usize> {
        self.found(arguments).map(|(taken, _)| taken)
    }

    /// [`Self::leads`], with the value given.
    fn found(&self, arguments: &[String]) -> Option<(usize, Option<String>)> {
        let first = arguments.first()?;
        self.0.iter().find_map(|flag| {
            let joined = first
                .strip_prefix(&flag.name)
                .and_then(|rest| rest.strip_prefix('='))
                .or_else(|| {
                    let rest = first.strip_prefix(flag.short.as_deref()?)?;
                    (!rest.is_empty()).then(|| rest.strip_prefix('=').unwrap_or(rest))
                });
            let (value, length) = match joined {
                Some(value) => (Some(value), 1),
                None if *first == flag.name || flag.short.as_ref() == Some(first) => {
                    (arguments.get(1).map(String::as_str), 2)
                }
                None => return None,
            };
            let value = match &flag.setting {
                Some(setting) => Some(value?.strip_prefix(setting.as_str())?.strip_prefix('=')?),
                None => value,
            };
            Some((length.min(arguments.len()), value.map(str::to_owned)))
        })
    }

    /// `arguments` as these flags, with their values, and all the others.
    pub(crate) fn split(&self, mut arguments: &[String]) -> (Vec<String>, Vec<String>) {
        let (mut flags, mut others) = (Vec::new(), Vec::new());
        while !arguments.is_empty() {
            let found = self.leads(arguments);
            let (taken, rest) = arguments.split_at(found.unwrap_or(1));
            if found.is_some() {
                flags.extend_from_slice(taken);
            } else {
                others.extend_from_slice(taken);
            }
            arguments = rest;
        }
        (flags, others)
    }

    /// Those of them that `arguments` give.
    pub(crate) fn given_by(self, arguments: &[String]) -> Self {
        Self(
            self.0
                .into_iter()
                .filter(|flag| !Self(vec![flag.clone()]).split(arguments).0.is_empty())
                .collect(),
        )
    }

    /// `configured` without the flags `own`, a launch's own arguments, gives
    /// too: a harness may refuse a flag given twice.
    pub(crate) fn beside(self, configured: &[String], own: &[String]) -> Vec<String> {
        self.given_by(own).split(configured).1
    }
}
