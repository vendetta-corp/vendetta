//! The library by hand, for tests/vms_image.py: bases, disks, volumes, seeds,
//! and the guest agent, in `VENDETTA_VMS_DIR` under `VENDETTA_VMS_BUDGET`.
//!
//! vm-tool base IMAGE                      → the base's JSON
//! vm-tool disk NAME IMAGE_ID SIZE         → the OS disk's path
//! vm-tool volume NAME UID:GID SIZE        → the volume's path
//! vm-tool seed PATH SEED_JSON_FILE
//! vm-tool token
//! vm-tool remove NAME | volume-remove NAME | prune
//! vm-tool wait (cid:N|socket:PATH) TOKEN SECONDS
//! vm-tool exec (cid:N|socket:PATH) TOKEN [--user U] -- ARGV…

use anyhow::{Context, Result, bail};
use std::{path::PathBuf, time::Duration};
use vendetta_provision::vm_settings as settings;
use vendetta_vm::{
    budget::Budget,
    disk,
    guest::{self, Dial, Hello},
    image::{self, Images},
    layout::Layout,
    seed, volume,
};

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("vm-tool: {error:#}");
            std::process::exit(2);
        }
    }
}

fn dial(text: &str) -> Result<Dial> {
    if let Some(cid) = text.strip_prefix("cid:") {
        return Ok(Dial::Kernel { cid: cid.parse()? });
    }
    if let Some(socket) = text.strip_prefix("socket:") {
        return Ok(Dial::Hybrid {
            socket: PathBuf::from(socket),
        });
    }
    bail!("cid:N or socket:PATH")
}

fn run() -> Result<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let layout =
        Layout::new(vendetta_instance::var("VENDETTA_VMS_DIR").context("VENDETTA_VMS_DIR")?);
    let budget = Budget {
        total: settings::bytes(
            &vendetta_instance::var("VENDETTA_VMS_BUDGET").unwrap_or_else(|_| "12G".into()),
        )?,
        min_free: settings::bytes(
            &vendetta_instance::var("VENDETTA_VMS_MIN_FREE").unwrap_or_else(|_| "0".into()),
        )?,
    };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        ["base", image] => {
            let images = Images {
                program: vendetta_provision::find_on_path("podman").context("podman")?,
            };
            let base = image::base_for(&layout, &budget, &images, image)?;
            println!(
                "{}",
                serde_json::json!({
                    "dir": base.dir, "rootfs": base.rootfs, "kernel": base.kernel,
                    "initrd": base.initrd, "meta": base.meta,
                })
            );
        }
        ["disk", name, image_id, size] => {
            let base = image::base(&layout, image_id)?.context("No such base")?;
            let path = disk::os_disk(&layout, &budget, name, &base, settings::bytes(size)?)?;
            println!("{}", path.display());
        }
        ["volume", name, owner, size] => {
            let (uid, gid) = owner.split_once(':').context("UID:GID")?;
            volume::create(
                &layout,
                &budget,
                name,
                &[],
                (uid.parse()?, gid.parse()?),
                settings::bytes(size)?,
            )?;
            println!("{}", layout.volume(name).display());
        }
        ["seed", path, file] => {
            let seed: seed::Seed = serde_json::from_slice(&std::fs::read(file)?)?;
            seed::write(path.as_ref(), &seed)?;
        }
        ["token"] => println!("{}", seed::token()?),
        ["remove", name] => disk::remove(&layout, name)?,
        ["volume-remove", name] => volume::remove(&layout, name)?,
        ["prune"] => println!("{}", image::prune(&layout)?),
        ["wait", address, token, seconds] => {
            guest::wait_ready(
                &dial(address)?,
                token,
                Duration::from_secs_f64(seconds.parse()?),
            )?;
        }
        ["exec", address, token, ref rest @ ..] => {
            let (user, command) = match rest {
                ["--user", user, "--", command @ ..] => (Some((*user).to_owned()), command),
                ["--", command @ ..] => (None, command),
                _ => bail!("exec ADDRESS TOKEN [--user U] -- ARGV"),
            };
            let hello = Hello {
                token: (*token).to_owned(),
                user,
                workdir: None,
                env: vec![],
                command: command.iter().map(|word| (*word).to_owned()).collect(),
                tty: None,
            };
            return guest::exec(&dial(address)?, &hello);
        }
        _ => bail!("see the file's header"),
    }
    Ok(0)
}
