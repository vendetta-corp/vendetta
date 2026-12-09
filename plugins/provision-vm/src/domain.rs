//! A VM's libvirt domain: direct kernel boot of its base (the guest boot
//! contract, docs/dev/plans/vms.md), the OS disk first, the seed and each
//! volume by serial, passt networking, vhost-vsock with a CID libvirt picks,
//! and a balloon that gives back what the guest frees. Nothing of this host's
//! is named but the VM's own folder and its base.

use serde::{Deserialize, Serialize};
use std::{fmt::Write, path::Path};

/// The kernel's command line every guest boots with.
pub const CMDLINE: &str = "root=/dev/vda rw console=ttyS0 quiet selinux=0";
/// Where the domain's metadata element lives.
pub const NAMESPACE: &str = "https://vendetta.sh/xmlns/vm/1";

/// What a domain is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Sandbox,
    Host,
    /// A throwaway run (`run_once` on volumes): transient, never restarted.
    Once,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Host => "host",
            Self::Once => "once",
        }
    }
}

/// A disk after the OS disk: its file and serial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk<'a> {
    pub file: &'a Path,
    pub serial: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Domain<'a> {
    pub name: &'a str,
    pub role: Role,
    /// RAM in bytes.
    pub memory: u64,
    pub cpus: u32,
    pub kernel: &'a Path,
    pub initrd: &'a Path,
    /// The qcow2 overlay, `vda`.
    pub os: &'a Path,
    /// The seed, `vdb`, serial `seed`.
    pub seed: &'a Path,
    /// Volumes and a host's home disk, `vdc` on.
    pub disks: Vec<Disk<'a>>,
    pub network: bool,
    /// The serial console's log, in the VM's folder.
    pub console: &'a Path,
}

impl Domain<'_> {
    pub fn xml(&self) -> String {
        let mut out = String::new();
        let restart = if self.role == Role::Once {
            "destroy"
        } else {
            "restart"
        };
        let (arch, machine) = match std::env::consts::ARCH {
            "aarch64" => ("aarch64", "virt"),
            _ => ("x86_64", "q35"),
        };
        let _ = write!(
            out,
            "<domain type='kvm'>\n  <name>{name}</name>\n  <metadata>\n    \
             <vendetta:vm xmlns:vendetta='{NAMESPACE}' role='{role}'/>\n  </metadata>\n  \
             <memory unit='b'>{memory}</memory>\n  <currentMemory unit='b'>{memory}</currentMemory>\n  \
             <vcpu>{cpus}</vcpu>\n  <os>\n    <type arch='{arch}' machine='{machine}'>hvm</type>\n    \
             <kernel>{kernel}</kernel>\n    <initrd>{initrd}</initrd>\n    <cmdline>{CMDLINE}</cmdline>\n  \
             </os>\n  <features>\n    <acpi/>\n  </features>\n  <cpu mode='host-passthrough'/>\n  \
             <on_poweroff>destroy</on_poweroff>\n  <on_reboot>restart</on_reboot>\n  \
             <on_crash>{restart}</on_crash>\n  <devices>\n",
            name = escape(self.name),
            role = self.role.name(),
            memory = self.memory,
            cpus = self.cpus.max(1),
            kernel = escape(&self.kernel.display().to_string()),
            initrd = escape(&self.initrd.display().to_string()),
        );
        disk(&mut out, self.os, "qcow2", 0, None);
        disk(
            &mut out,
            self.seed,
            "raw",
            1,
            Some(vendetta_vm::seed::SERIAL),
        );
        for (index, extra) in self.disks.iter().enumerate() {
            disk(&mut out, extra.file, "raw", index + 2, Some(&extra.serial));
        }
        if self.network {
            out.push_str(
                "    <interface type='user'>\n      <backend type='passt'/>\n      \
                 <model type='virtio'/>\n    </interface>\n",
            );
        }
        if arch == "x86_64" {
            // A guest's kernel panic reaches libvirt, whose on_crash restarts it.
            out.push_str("    <panic model='isa'/>\n");
        }
        let _ = write!(
            out,
            "    <serial type='pty'>\n      <log file='{console}' append='off'/>\n      \
             <target port='0'/>\n    </serial>\n    <console type='pty'>\n      \
             <target type='serial' port='0'/>\n    </console>\n    \
             <vsock model='virtio'>\n      <cid auto='yes'/>\n    </vsock>\n    \
             <memballoon model='virtio' freePageReporting='on'/>\n    \
             <rng model='virtio'>\n      <backend model='random'>/dev/urandom</backend>\n    </rng>\n  \
             </devices>\n</domain>\n",
            console = escape(&self.console.display().to_string()),
        );
        out
    }
}

fn disk(out: &mut String, file: &Path, format: &str, index: usize, serial: Option<&str>) {
    let _ = write!(
        out,
        "    <disk type='file' device='disk'>\n      <driver name='qemu' type='{format}' \
         discard='unmap'/>\n      <source file='{file}'/>\n      <target dev='{dev}' bus='virtio'/>\n",
        file = escape(&file.display().to_string()),
        dev = target(index),
    );
    if let Some(serial) = serial {
        let _ = writeln!(out, "      <serial>{}</serial>", escape(serial));
    }
    out.push_str("    </disk>\n");
}

/// `vda`, `vdb`, … `vdz`, `vdaa`, as the guest's kernel names them.
pub fn target(index: usize) -> String {
    let letter = |n: usize| (b'a' + n as u8) as char;
    if index < 26 {
        format!("vd{}", letter(index))
    } else {
        format!("vd{}{}", letter(index / 26 - 1), letter(index % 26))
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&apos;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// The CID libvirt gave a running domain, from its live XML.
pub fn cid(xml: &str) -> Option<u32> {
    let vsock = &xml[xml.find("<vsock")?..];
    let element = &vsock[vsock.find("<cid")?..];
    let element = &element[..element.find('>')?];
    attribute(element, "address")?.parse().ok()
}

/// The role in a domain's metadata, `None` for one Vendetta did not make.
pub fn role(xml: &str) -> Option<Role> {
    let start = xml.find("<vendetta:vm")?;
    let element = &xml[start..];
    let element = &element[..element.find('>')?];
    serde_json::from_value(serde_json::Value::String(
        attribute(element, "role")?.into(),
    ))
    .ok()
}

fn attribute<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    for quote in ['\'', '"'] {
        let key = format!("{name}={quote}");
        if let Some(start) = element.find(&key) {
            let rest = &element[start + key.len()..];
            return Some(&rest[..rest.find(quote)?]);
        }
    }
    None
}
