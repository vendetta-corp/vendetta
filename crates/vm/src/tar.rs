//! A tar writer just big enough for `mke2fs -d`: folders and regular files
//! with their owners and modes, which `mke2fs` keeps where a folder would
//! take ours.

use anyhow::{Result, ensure};
use std::io::Write;

pub struct Entry<'a> {
    /// Relative, `/`-separated; a folder's ends without `/`.
    pub path: &'a str,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    /// `None` for a folder.
    pub contents: Option<&'a [u8]>,
    /// A hard link to this earlier entry's path instead of contents.
    pub link: Option<&'a str>,
}

/// Writes `entries` as one ustar archive.
pub fn write(out: &mut impl Write, entries: &[Entry<'_>]) -> Result<()> {
    for entry in entries {
        let contents = entry.contents.unwrap_or_default();
        let name = match entry.contents {
            Some(_) => entry.path.to_owned(),
            None => format!("{}/", entry.path),
        };
        ensure!(name.len() <= 100, "A tar name past 100 bytes: {name}");
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        octal(&mut header[100..108], u64::from(entry.mode & 0o7777));
        octal(&mut header[108..116], u64::from(entry.uid));
        octal(&mut header[116..124], u64::from(entry.gid));
        octal(&mut header[124..136], contents.len() as u64);
        octal(&mut header[136..148], 0);
        header[156] = if entry.contents.is_some() { b'0' } else { b'5' };
        if let Some(target) = entry.link {
            ensure!(target.len() <= 100, "A tar link past 100 bytes: {target}");
            header[156] = b'1';
            header[157..157 + target.len()].copy_from_slice(target.as_bytes());
        }
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        header[148..156].fill(b' ');
        let sum: u32 = header.iter().map(|&byte| u32::from(byte)).sum();
        octal(&mut header[148..155], u64::from(sum));
        header[155] = b' ';
        out.write_all(&header)?;
        out.write_all(contents)?;
        let pad = (512 - contents.len() % 512) % 512;
        out.write_all(&vec![0u8; pad])?;
    }
    out.write_all(&[0u8; 1024])?;
    Ok(())
}

/// `value` in octal, zero-padded, NUL-terminated, filling `field`.
fn octal(field: &mut [u8], value: u64) {
    let digits = field.len() - 1;
    let text = format!("{value:0digits$o}");
    field[..digits].copy_from_slice(&text.as_bytes()[text.len() - digits..]);
    field[digits] = 0;
}
