//! An image's tar stream with the layers a host already has left empty: both
//! runtimes' `load` take a layer they hold from their own store without
//! reading its file, so only the layers the host lacks cross. Both runtimes'
//! `save` name each uncompressed layer file by its own digest, the layer's
//! (`HEX.tar`, `blobs/sha256/HEX`), so the stream is read once, as it goes:
//! a file named by a layer the host holds is that layer. One named otherwise
//! crosses whole.

use anyhow::{Context, Result, bail};
use std::{
    collections::HashSet,
    io::{Read, Write},
};

const BLOCK: usize = 512;

/// A layer digest's hex: `sha256:HEX` → `HEX`.
pub fn hex(digest: &str) -> &str {
    digest.trim().trim_start_matches("sha256:")
}

fn clean(name: &str) -> &str {
    name.trim_start_matches("./")
}

fn octal(field: &[u8]) -> Option<u64> {
    if field.first().is_some_and(|byte| byte & 0x80 != 0) {
        // Base-256, for entries past 8 GiB.
        return Some(
            field[1..]
                .iter()
                .fold(u64::from(field[0] & 0x7f), |sum, byte| {
                    (sum << 8) | u64::from(*byte)
                }),
        );
    }
    let text = std::str::from_utf8(field).ok()?;
    let text = text.trim_matches(|c: char| c == '\0' || c == ' ');
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

fn text(field: &[u8]) -> String {
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

/// The header with no data: its size zero and its checksum made again.
fn emptied(header: &[u8; BLOCK]) -> [u8; BLOCK] {
    let mut header = *header;
    header[124..136].copy_from_slice(b"00000000000\0");
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    header
}

fn read_block(input: &mut impl Read, block: &mut [u8; BLOCK]) -> Result<bool> {
    let mut filled = 0;
    while filled < BLOCK {
        match input.read(&mut block[filled..])? {
            0 if filled == 0 => return Ok(false),
            0 => bail!("The image stream ended inside a block"),
            read => filled += read,
        }
    }
    Ok(true)
}

fn padded(size: u64) -> u64 {
    size.div_ceil(BLOCK as u64) * BLOCK as u64
}

/// Copies `size` bytes of data and its padding, or skips them.
fn data(input: &mut impl Read, output: &mut impl Write, size: u64, keep: bool) -> Result<()> {
    let mut left = padded(size);
    let mut buffer = vec![0; 1 << 20];
    while left > 0 {
        let chunk = left.min(buffer.len() as u64) as usize;
        input.read_exact(&mut buffer[..chunk])?;
        if keep {
            output.write_all(&buffer[..chunk])?;
        }
        left -= chunk as u64;
    }
    Ok(())
}

/// The layer a file of a save holds, by its name: `HEX.tar` (Podman) or
/// `blobs/sha256/HEX` (Docker), its own sha256.
pub fn layer_of(name: &str) -> Option<&str> {
    let name = clean(name);
    let hex = name
        .strip_suffix(".tar")
        .or_else(|| name.strip_prefix("blobs/sha256/"))?;
    (hex.len() == 64
        && hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
    .then_some(hex)
}

/// Copies an image's tar stream, each regular file holding a layer in
/// `present` (hex) made empty. Returns how many were.
pub fn filter(
    mut input: impl Read,
    mut output: impl Write,
    present: &HashSet<String>,
) -> Result<usize> {
    let mut block = [0; BLOCK];
    let mut long_name: Option<String> = None;
    // A pax header naming a size keeps the next entry whole.
    let mut pax_size = false;
    let mut count = 0;
    while read_block(&mut input, &mut block)? {
        if block.iter().all(|byte| *byte == 0) {
            // The end: the rest is padding, copied as it is.
            output.write_all(&block)?;
            std::io::copy(&mut input, &mut output)?;
            break;
        }
        let size = octal(&block[124..136]).context("The image stream has a malformed header")?;
        let kind = block[156];
        if kind == b'L' || kind == b'x' {
            let mut extended = vec![0; size as usize];
            input.read_exact(&mut extended)?;
            let mut pad = vec![0; (padded(size) - size) as usize];
            input.read_exact(&mut pad)?;
            if kind == b'L' {
                long_name = Some(text(&extended));
            } else {
                for record in String::from_utf8_lossy(&extended).lines() {
                    let value = record.split_once(' ').map_or("", |(_, rest)| rest);
                    if let Some(path) = value.strip_prefix("path=") {
                        long_name = Some(path.to_owned());
                    }
                    pax_size |= value.starts_with("size=");
                }
            }
            output.write_all(&block)?;
            output.write_all(&extended)?;
            output.write_all(&pad)?;
            continue;
        }
        let name = long_name.take().unwrap_or_else(|| {
            let name = text(&block[..100]);
            let prefix = if &block[257..262] == b"ustar" {
                text(&block[345..500])
            } else {
                String::new()
            };
            if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            }
        });
        let regular = (kind == b'0' || kind == 0) && !pax_size;
        pax_size = false;
        let skip =
            regular && size > 0 && layer_of(&name).is_some_and(|layer| present.contains(layer));
        if skip {
            output.write_all(&emptied(&block))?;
            count += 1;
        } else {
            output.write_all(&block)?;
        }
        data(&mut input, &mut output, size, !skip)?;
    }
    output.flush()?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(name: &str, size: usize) -> [u8; BLOCK] {
        let mut block = [0; BLOCK];
        block[..name.len()].copy_from_slice(name.as_bytes());
        block[100..108].copy_from_slice(b"0000444\0");
        block[156] = b'0';
        block[257..263].copy_from_slice(b"ustar\0");
        block[263..265].copy_from_slice(b"00");
        sized(&mut block, size);
        block
    }

    fn sized(block: &mut [u8; BLOCK], size: usize) {
        block[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        block[148..156].fill(b' ');
        let sum: u32 = block.iter().map(|byte| u32::from(*byte)).sum();
        block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    }

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, bytes) in entries {
            out.extend_from_slice(&header(name, bytes.len()));
            out.extend_from_slice(bytes);
            out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
        }
        out.extend_from_slice(&[0; BLOCK * 2]);
        out
    }

    /// Each entry's name and data, read back, its checksum checked.
    fn entries(mut bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut found = Vec::new();
        let mut block = [0; BLOCK];
        while read_block(&mut bytes, &mut block).unwrap() && block.iter().any(|b| *b != 0) {
            let size = octal(&block[124..136]).unwrap() as usize;
            let mut fresh = block;
            sized(&mut fresh, size);
            assert_eq!(block[148..156], fresh[148..156], "a header's checksum");
            let mut data = vec![0; size.div_ceil(BLOCK) * BLOCK];
            bytes.read_exact(&mut data).unwrap();
            data.truncate(size);
            found.push((text(&block[..100]), data));
        }
        found
    }

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    /// Podman's layout (`HEX.tar`) and Docker's (`blobs/sha256/HEX`), and a
    /// legacy one named by no digest.
    fn image() -> Vec<u8> {
        archive(&[
            (&format!("{A}.tar"), &[1; 1500]),
            (&format!("blobs/sha256/{B}"), &[2; 700]),
            (&format!("{C}/layer.tar"), &[3; 10]),
            ("blobs/sha256/cfg", b"{}"),
            ("manifest.json", b"[]"),
        ])
    }

    #[test]
    fn a_layer_file_is_named_by_its_digest() {
        assert_eq!(layer_of(&format!("{A}.tar")), Some(A));
        assert_eq!(layer_of(&format!("./{A}.tar")), Some(A));
        assert_eq!(layer_of(&format!("blobs/sha256/{B}")), Some(B));
        assert_eq!(layer_of(&format!("{C}/layer.tar")), None);
        assert_eq!(layer_of("blobs/sha256/cfg"), None);
        assert_eq!(layer_of("manifest.json"), None);
        assert_eq!(layer_of(&format!("{}.tar", A.to_uppercase())), None);
        assert_eq!(layer_of(&format!("{}.tar", &A[1..])), None);
    }

    #[test]
    fn layers_the_box_has_cross_as_empty_files_and_the_rest_whole() {
        let input = image();
        let present: HashSet<String> = [A.into(), B.into(), C.into()].into();
        let mut output = Vec::new();
        assert_eq!(filter(&input[..], &mut output, &present).unwrap(), 2);
        let read = entries(&output);
        assert_eq!(read[0], (format!("{A}.tar"), Vec::new()));
        assert_eq!(read[1], (format!("blobs/sha256/{B}"), Vec::new()));
        assert_eq!(read[2], (format!("{C}/layer.tar"), vec![3; 10]));
        assert_eq!(read[3], ("blobs/sha256/cfg".into(), b"{}".to_vec()));
        assert_eq!(read[4].0, "manifest.json");
        assert!(output.len() < input.len());
    }

    #[test]
    fn a_layer_the_box_lacks_crosses_whole() {
        let input = image();
        let present: HashSet<String> = [B.into()].into();
        let mut output = Vec::new();
        assert_eq!(filter(&input[..], &mut output, &present).unwrap(), 1);
        let read = entries(&output);
        assert_eq!(read[0], (format!("{A}.tar"), vec![1; 1500]));
        assert_eq!(read[1], (format!("blobs/sha256/{B}"), Vec::new()));
    }

    #[test]
    fn nothing_to_empty_copies_the_stream_unchanged() {
        let input = image();
        let mut output = Vec::new();
        assert_eq!(filter(&input[..], &mut output, &HashSet::new()).unwrap(), 0);
        assert_eq!(output, input);
    }
}
