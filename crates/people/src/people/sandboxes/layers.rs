//! An image's tar stream with the layers a host already has left empty: both
//! runtimes' `load` take a layer they hold from their own store without
//! reading its file, so only the layers the host lacks cross. Which file holds
//! which layer is the archive's own `manifest.json` and config, read first.

use anyhow::{Context, Result, bail};
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
};

const BLOCK: usize = 512;
/// The most an entry kept while scanning holds: manifests and configs.
const SMALL: u64 = 4 << 20;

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

/// What a reading does with each regular file.
enum Mode<'a> {
    /// Copies the stream, the files named here made empty.
    Copy(&'a HashSet<String>),
    /// Keeps the small files, writing nothing.
    Scan(&'a mut HashMap<String, Vec<u8>>),
}

/// Reads an image's tar stream once. Returns how many files it emptied.
fn read(mut input: impl Read, mut output: impl Write, mut mode: Mode) -> Result<usize> {
    let mut block = [0; BLOCK];
    let mut long_name: Option<String> = None;
    // A pax header naming a size keeps the next entry whole.
    let mut pax_size = false;
    let mut count = 0;
    let copying = matches!(mode, Mode::Copy(_));
    while read_block(&mut input, &mut block)? {
        if block.iter().all(|byte| *byte == 0) {
            // The end: the rest is padding, copied as it is.
            if copying {
                output.write_all(&block)?;
                std::io::copy(&mut input, &mut output)?;
            }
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
            if copying {
                output.write_all(&block)?;
                output.write_all(&extended)?;
                output.write_all(&pad)?;
            }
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
        let name = clean(&name).to_owned();
        let regular = (kind == b'0' || kind == 0) && !pax_size;
        pax_size = false;
        match &mut mode {
            Mode::Copy(empty) => {
                let skip = regular && size > 0 && empty.contains(&name);
                if skip {
                    output.write_all(&emptied(&block))?;
                    count += 1;
                } else {
                    output.write_all(&block)?;
                }
                data(&mut input, &mut output, size, !skip)?;
            }
            Mode::Scan(kept) if regular && size <= SMALL => {
                let mut bytes = vec![0; padded(size) as usize];
                input.read_exact(&mut bytes)?;
                bytes.truncate(size as usize);
                kept.insert(name, bytes);
            }
            Mode::Scan(_) => data(&mut input, &mut std::io::sink(), size, false)?,
        }
    }
    output.flush()?;
    Ok(count)
}

/// Each layer file of an image's tar stream and the layer it holds (hex),
/// as its `manifest.json` lists the files and its config their digests.
pub fn scan(input: impl Read) -> Result<HashMap<String, String>> {
    let mut small = HashMap::new();
    read(input, std::io::sink(), Mode::Scan(&mut small))?;
    let manifest: serde_json::Value = serde_json::from_slice(
        small
            .get("manifest.json")
            .context("The image stream has no manifest.json")?,
    )
    .context("The image stream's manifest.json")?;
    let mut layers = HashMap::new();
    for image in manifest.as_array().into_iter().flatten() {
        let Some(config) = image["Config"]
            .as_str()
            .and_then(|path| small.get(clean(path)))
        else {
            continue;
        };
        let config: serde_json::Value = serde_json::from_slice(config)?;
        let digests = config["rootfs"]["diff_ids"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let files = image["Layers"].as_array().cloned().unwrap_or_default();
        for (file, digest) in files.iter().zip(digests) {
            if let (Some(file), Some(digest)) = (file.as_str(), digest.as_str()) {
                layers.insert(clean(file).to_owned(), hex(digest).to_owned());
            }
        }
    }
    Ok(layers)
}

/// Copies an image's tar stream, each regular file in `empty` made empty.
/// Returns how many were.
pub fn filter(input: impl Read, output: impl Write, empty: &HashSet<String>) -> Result<usize> {
    read(input, output, Mode::Copy(empty))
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

    /// `docker save`'s layout: compressed blobs named by their own digest.
    fn image() -> Vec<u8> {
        let manifest = br#"[{"Config":"blobs/sha256/cfg","Layers":["blobs/sha256/za","blobs/sha256/zb","c.tar"]}]"#;
        let config =
            br#"{"rootfs":{"type":"layers","diff_ids":["sha256:aa","sha256:bb","sha256:cc"]}}"#;
        archive(&[
            ("blobs/sha256/za", &[1; 1500]),
            ("blobs/sha256/zb", &[2; 700]),
            ("c.tar", &[3; 10]),
            ("blobs/sha256/cfg", config),
            ("manifest.json", manifest),
        ])
    }

    #[test]
    fn the_manifest_and_config_say_which_file_holds_which_layer() {
        let layers = scan(&image()[..]).unwrap();
        assert_eq!(layers["blobs/sha256/za"], "aa");
        assert_eq!(layers["blobs/sha256/zb"], "bb");
        assert_eq!(layers["c.tar"], "cc");
        assert_eq!(layers.len(), 3);
    }

    #[test]
    fn layers_the_box_has_cross_as_empty_files_and_the_rest_whole() {
        let input = image();
        let empty: HashSet<String> = ["blobs/sha256/za".into(), "blobs/sha256/zb".into()].into();
        let mut output = Vec::new();
        assert_eq!(filter(&input[..], &mut output, &empty).unwrap(), 2);
        let read = entries(&output);
        assert_eq!(read[0], ("blobs/sha256/za".into(), Vec::new()));
        assert_eq!(read[1], ("blobs/sha256/zb".into(), Vec::new()));
        assert_eq!(read[2], ("c.tar".into(), vec![3; 10]));
        assert_eq!(read[4].0, "manifest.json");
        assert!(output.len() < input.len());
    }

    #[test]
    fn nothing_to_empty_copies_the_stream_unchanged() {
        let input = image();
        let mut output = Vec::new();
        assert_eq!(filter(&input[..], &mut output, &HashSet::new()).unwrap(), 0);
        assert_eq!(output, input);
    }
}
