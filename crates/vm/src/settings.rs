//! `[vms]`: what both VM kinds, sandboxes and hosts, take from the config.
//! The core passes the table as each call's `settings`.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct VmSettings {
    /// The VM folder; `~` is the home folder.
    pub dir: String,
    /// The most the folder may hold, allocated.
    pub budget: String,
    /// The least its filesystem keeps free.
    pub min_free: String,
    /// The container runtime that builds and pulls the images.
    pub images: String,
    /// Each VM's CPUs.
    pub cpus: u32,
    /// Each VM's memory, as `2g`.
    pub memory: String,
    /// Each VM's OS disk's most, thin.
    pub disk: String,
    /// The libvirt connection VMs run under.
    pub libvirt: String,
    /// Programs a micro VM runs, when not found on `PATH`: their paths, `~`
    /// the home folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloud_hypervisor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// `ch-remote`, when not found on `PATH`.
    pub ch_remote: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// `passt`, when not found on `PATH`.
    pub passt: Option<String>,
}

impl Default for VmSettings {
    fn default() -> Self {
        Self {
            dir: "~/.local/share/vendetta/vms".into(),
            budget: "40G".into(),
            min_free: "30G".into(),
            images: "podman".into(),
            cpus: 2,
            memory: "2g".into(),
            disk: "20G".into(),
            libvirt: "qemu:///session".into(),
            cloud_hypervisor: None,
            ch_remote: None,
            passt: None,
        }
    }
}

impl VmSettings {
    /// From a call's `settings`; the defaults when it has none.
    pub fn from_call(settings: Option<&serde_json::Value>) -> Result<Self> {
        match settings {
            None | Some(serde_json::Value::Null) => Ok(Self::default()),
            Some(value) => serde_json::from_value(value.clone()).context("A malformed [vms] table"),
        }
    }

    pub fn dir(&self) -> Result<PathBuf> {
        expand(&self.dir)
    }
}

/// A program: the path `named` when set, else the first of `names` on
/// `PATH`, else the first name, for a probe to report missing.
pub fn program(named: Option<&str>, names: &[&str]) -> PathBuf {
    if let Some(named) = named.filter(|named| !named.trim().is_empty())
        && let Ok(path) = expand(named.trim())
    {
        return path;
    }
    names
        .iter()
        .find_map(|name| vendetta_provision::find_on_path(name))
        .unwrap_or_else(|| PathBuf::from(names.first().copied().unwrap_or_default()))
}

/// `~/` as the home folder.
fn expand(path: &str) -> Result<PathBuf> {
    match path.strip_prefix("~/") {
        Some(rest) => {
            let home = std::env::var_os("HOME").context("No HOME")?;
            Ok(PathBuf::from(home).join(rest))
        }
        None => Ok(PathBuf::from(path)),
    }
}

/// Bytes of a size as the config writes one: `512m`, `2g`, `40G`, `1.5GiB`,
/// `1024`; `k`, `m`, `g`, `t` with or without `b` or `ib` are powers of 1024.
pub fn bytes(text: &str) -> Result<u64> {
    let text = text.trim();
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number
        .parse()
        .with_context(|| format!("Not a size: {text:?}"))?;
    let unit = unit.trim().to_ascii_lowercase();
    let unit = unit.trim_end_matches("ib").trim_end_matches('b');
    let scale: u64 = match unit {
        "" => 1,
        "k" => 1 << 10,
        "m" => 1 << 20,
        "g" => 1 << 30,
        "t" => 1 << 40,
        _ => bail!("Not a size: {text:?}"),
    };
    Ok((number * scale as f64).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_the_config_writes_them() {
        assert_eq!(bytes("2g").unwrap(), 2 << 30);
        assert_eq!(bytes("40G").unwrap(), 40 << 30);
        assert_eq!(bytes("512MiB").unwrap(), 512 << 20);
        assert_eq!(bytes("1.5gb").unwrap(), 3 << 29);
        assert_eq!(bytes("4096").unwrap(), 4096);
        assert!(bytes("lots").is_err());
        assert!(bytes("2x").is_err());
    }

    #[test]
    fn a_missing_table_is_the_defaults_and_unknown_keys_are_refused() {
        assert_eq!(VmSettings::from_call(None).unwrap(), VmSettings::default());
        let some = serde_json::json!({"budget": "12G"});
        assert_eq!(VmSettings::from_call(Some(&some)).unwrap().budget, "12G");
        let named = serde_json::json!({"passt": "/opt/passt/passt"});
        let named = VmSettings::from_call(Some(&named)).unwrap();
        assert_eq!(
            program(named.passt.as_deref(), &["passt"]),
            PathBuf::from("/opt/passt/passt")
        );
        assert_eq!(
            program(None, &["vendetta-no-such-program"]),
            PathBuf::from("vendetta-no-such-program")
        );
        let typo = serde_json::json!({"budjet": "12G"});
        assert!(VmSettings::from_call(Some(&typo)).is_err());
    }
}
