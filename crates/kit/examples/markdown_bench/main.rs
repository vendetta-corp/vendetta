//! Times reading Markdown: `cargo run --release -p vendetta-kit --example markdown_bench`.
//! Each update of a reply that grows by 24 bytes (`fixtures/markdown/`), a whole one, and the
//! slowest hostile texts of 256 KiB (`hostile.rs`).
use std::hint::black_box;
use std::time::Instant;
use vendetta_kit::{excerpt, markdown};

mod hostile;

/// The best of three runs, in milliseconds.
fn best(work: impl Fn()) -> f64 {
    let run = |_| {
        let start = Instant::now();
        work();
        start.elapsed().as_secs_f64() * 1e3
    };
    (0..3).map(run).fold(f64::MAX, f64::min)
}

fn main() {
    for (name, text) in [
        (
            "rich",
            include_str!("../../../../fixtures/markdown/rich.md"),
        ),
        (
            "plain",
            include_str!("../../../../fixtures/markdown/plain.md"),
        ),
    ] {
        let cuts: Vec<&str> = (24..text.len()).step_by(24).map(|at| &text[..at]).collect();
        let read = |text: &str| drop(black_box(excerpt::rendered(text)));
        let updates = best(|| cuts.iter().for_each(|text| read(text)));
        println!(
            "{name} reply, {} bytes: {:.3} ms per update, {:.3} ms whole",
            text.len(),
            updates / cuts.len() as f64,
            best(|| read(text))
        );
    }
    let texts = hostile::texts(256 * 1024);
    let mut times: Vec<(f64, f64, String)> = Vec::new();
    for text in &texts {
        let blocks = best(|| drop(black_box(excerpt::rendered(text))));
        let inline = best(|| {
            black_box(markdown::inline(text));
            black_box(markdown::linked(text));
            black_box(markdown::split_tool_lines(text));
            black_box(markdown::without_tool_calls(text));
        });
        times.push((blocks, inline, text.chars().take(24).collect()));
    }
    times.sort_by(|a, b| b.0.max(b.1).total_cmp(&a.0.max(a.1)));
    println!("{} hostile texts of 256 KiB, the slowest:", texts.len());
    println!("  blocks ms  inline and tool lines ms");
    for (blocks, inline, start) in times.iter().take(8) {
        println!("  {blocks:9.1}  {inline:24.1}  {start:?}");
    }
}
