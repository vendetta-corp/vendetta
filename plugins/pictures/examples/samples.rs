//! Draws conversations' pictures into a folder and times a draw, to compare against
//! the reference page (`docs/dev/plans/avatars-styles.html`):
//! `cargo run --release -p vendetta-pictures --example samples -- DIR < samples.tsv`,
//! each line `key<TAB>project<TAB>index`.
#[path = "../src/style.rs"]
#[allow(dead_code)]
mod style;

use std::io::BufRead;
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let dir = std::env::args().nth(1).expect("a folder to write into");
    let mut largest = 0;
    for (n, line) in std::io::stdin().lock().lines().enumerate() {
        let line = line?;
        let mut parts = line.split('\t');
        let (key, project, index) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or("0").parse()?,
        );
        let png = style::render(key, style::Slot { project, index })?;
        largest = largest.max(png.len());
        std::fs::write(format!("{dir}/{n:02}.png"), &png)?;
    }
    let start = Instant::now();
    let mut bytes = 0;
    for i in 0..200 {
        bytes += style::render(
            &format!("vendetta:conversation:v1/6:claude/36:timing-{i}"),
            style::Slot {
                project: "vendetta",
                index: i,
            },
        )?
        .len();
    }
    println!(
        "largest sample {largest} bytes; {:?} a draw and {} bytes on average over 200",
        start.elapsed() / 200,
        bytes / 200
    );
    Ok(())
}
