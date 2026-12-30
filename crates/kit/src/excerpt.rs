//! How much of a long message's Markdown shows while it is collapsed: whole
//! blocks from the start, or for live progress the end, totalling about the
//! limit in characters.
use crate::markdown::{Block, BlockItem, TextRun};
use serde::Serialize;
use unicode_segmentation::UnicodeSegmentation;

/// What a block counts toward the limit, in characters.
pub fn length(block: &Block) -> usize {
    let count = |text: &str| text.chars().count();
    let runs = |runs: &Vec<TextRun>| runs.iter().map(|run| count(&run.text)).sum::<usize>();
    let all = |blocks: &[Block]| blocks.iter().map(length).sum::<usize>();
    match block {
        Block::Heading { runs: text, .. } | Block::Paragraph { runs: text } => runs(text),
        Block::Code { text, .. } => count(text),
        Block::Quote { blocks, .. } => all(blocks),
        Block::List { items, .. } => items.iter().map(item_length).sum(),
        Block::Table { header, rows } => header.iter().chain(rows.iter().flatten()).map(runs).sum(),
        Block::Rule => 1,
        Block::Tool { name, detail, .. } => count(name) + detail.as_deref().map_or(0, count),
    }
}

fn item_length(item: &BlockItem) -> usize {
    item.blocks.iter().map(length).sum()
}

/// Text this much longer than the limit collapses.
pub const SLACK: usize = 200;

/// A message's text shows about this many characters collapsed.
pub const LIMIT: usize = 1_200;
/// A running turn's shows this many of its newest.
pub const PROGRESS_LIMIT: usize = 500;
/// A voice message's transcript, this many, once it runs [`TRANSCRIPT_SLACK`] past it.
pub const TRANSCRIPT_LIMIT: usize = 280;
pub const TRANSCRIPT_SLACK: usize = 60;

/// Plain text as it shows collapsed: its first `limit` characters and "…",
/// once it runs more than `slack` past them. Characters count as Unicode
/// scalars, and the cut steps back to the start of the letter or emoji it
/// would split.
pub fn short(text: &str, limit: usize, slack: usize) -> Option<String> {
    text.char_indices().nth(limit + slack).map(|_| {
        let end = text
            .char_indices()
            .nth(limit)
            .map_or(text.len(), |(at, _)| at);
        let end = text
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .take_while(|&at| at <= end)
            .last()
            .unwrap_or(0);
        format!("{}…", &text[..end])
    })
}

/// Where a message's Markdown cuts collapsed: from the start at [`LIMIT`],
/// and for a running turn from the end at [`PROGRESS_LIMIT`]; each
/// collapsible only once the text runs [`SLACK`] past its limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Cuts {
    pub start: Shown,
    pub end: Shown,
}

/// [`Cuts`] of blocks this long.
pub fn cuts(lengths: &[usize]) -> Cuts {
    Cuts {
        start: shown(lengths, Some(LIMIT), false, true, true),
        end: shown(lengths, Some(PROGRESS_LIMIT), true, true, true),
    }
}

/// The blocks shown, `start..end`, and whether the message collapses at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Shown {
    pub start: usize,
    pub end: usize,
    pub collapsible: bool,
}

/// What shows of blocks this long: everything unless the message has a
/// toggle, runs past `limit` by more than [`SLACK`], and is `collapsed`; then
/// whole blocks from the start (from the end for `tail`) until the next would
/// pass `limit`, at least one. It collapses only if that hides some.
pub fn shown(
    lengths: &[usize],
    limit: Option<usize>,
    tail: bool,
    collapsed: bool,
    toggle: bool,
) -> Shown {
    let all = Shown {
        start: 0,
        end: lengths.len(),
        collapsible: false,
    };
    let total: usize = lengths.iter().sum();
    let Some(limit) = limit.filter(|&l| toggle && total > l + SLACK) else {
        return all;
    };
    let mut sum = 0;
    let mut count = 0;
    let order: Box<dyn Iterator<Item = &usize>> = if tail {
        Box::new(lengths.iter().rev())
    } else {
        Box::new(lengths.iter())
    };
    for &length in order {
        if count > 0 && sum + length > limit {
            break;
        }
        sum += length;
        count += 1;
    }
    // One long block is no shorter collapsed.
    if count == lengths.len() {
        return all;
    }
    if !collapsed {
        return Shown {
            collapsible: true,
            ..all
        };
    }
    let (start, end) = if tail {
        (lengths.len() - count, lengths.len())
    } else {
        (0, count)
    };
    Shown {
        start,
        end,
        collapsible: true,
    }
}

/// A message's Markdown blocks and where they cut collapsed, parsed once.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Rendered {
    pub blocks: Vec<Block>,
    #[serde(flatten)]
    pub cuts: Cuts,
}

/// [`Rendered`] of a message's text. A list is cut between its items, into lists that are `joined`.
pub fn rendered(text: &str) -> Rendered {
    let blocks = crate::markdown::blocks(text);
    let mut lengths = Vec::new();
    for block in &blocks {
        match block {
            Block::List { items, .. } => lengths.extend(items.iter().map(item_length)),
            _ => lengths.push(length(block)),
        }
    }
    let mut cuts = cuts(&lengths);
    let at = [cuts.start.end, cuts.end.start];
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len() + at.len());
    // The block each of `lengths` is in, and past the last.
    let mut places = Vec::with_capacity(lengths.len() + 1);
    for block in blocks {
        let Block::List { items, .. } = block else {
            places.push(out.len());
            out.push(block);
            continue;
        };
        for (index, item) in items.into_iter().enumerate() {
            let cut = index > 0 && at.contains(&places.len());
            match out.last_mut() {
                Some(Block::List { items, .. }) if index > 0 && !cut => items.push(item),
                _ => out.push(Block::List {
                    items: vec![item],
                    joined: cut,
                }),
            }
            places.push(out.len() - 1);
        }
    }
    places.push(out.len());
    for shown in [&mut cuts.start, &mut cuts.end] {
        (shown.start, shown.end) = (places[shown.start], places[shown.end]);
    }
    Rendered { cuts, blocks: out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Every case in `fixtures/kit/excerpt.json`: block lengths, the view's
    /// settings, and the blocks shown.
    #[test]
    fn every_case_shows_as_listed() {
        let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/kit/excerpt.json");
        let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let lengths: Vec<usize> = serde_json::from_value(case["lengths"].clone()).unwrap();
            let got = shown(
                &lengths,
                case["limit"].as_u64().map(|l| l as usize),
                case["tail"].as_bool().unwrap_or(false),
                case["collapsed"].as_bool().unwrap_or(true),
                case["toggle"].as_bool().unwrap_or(true),
            );
            assert_eq!(
                serde_json::to_value(got).unwrap(),
                case["shown"],
                "{}",
                case["name"]
            );
        }
    }

    /// Every case in `fixtures/kit/excerpt.json`'s `short`: plain text cut
    /// collapsed, never through a letter or emoji.
    #[test]
    fn plain_text_cuts_where_listed() {
        let path = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/kit/excerpt.json");
        let fixture: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for case in fixture["short"].as_array().unwrap() {
            let got = short(
                case["text"].as_str().unwrap(),
                case["limit"].as_u64().unwrap() as usize,
                case["slack"].as_u64().unwrap() as usize,
            );
            assert_eq!(got.as_deref(), case["short"].as_str(), "{}", case["name"]);
        }
    }

    /// A long list is cut between its items, which stay one list to the eye.
    #[test]
    fn a_reply_of_steps_collapses() {
        let step = |n: usize| format!("{n}. Step\n   ```sh\n   {}\n   ```\n", "a".repeat(500));
        let text: String = (1..=11).map(step).collect();
        let found = rendered(&text);
        let items = |shown: Shown| -> Vec<String> {
            let blocks = &found.blocks[shown.start..shown.end];
            let items = blocks.iter().flat_map(|block| match block {
                Block::List { items, .. } => items.clone(),
                _ => Vec::new(),
            });
            items.map(|item| item.marker).collect()
        };
        assert!(found.cuts.start.collapsible && found.cuts.end.collapsible);
        assert_eq!(items(found.cuts.start), ["1.", "2."]);
        assert_eq!(items(found.cuts.end), ["11."]);
        let all = Shown {
            start: 0,
            end: found.blocks.len(),
            collapsible: true,
        };
        assert_eq!(items(all).len(), 11);
        let joined = |block: &Block| matches!(block, Block::List { joined: true, .. });
        let joined: Vec<bool> = found.blocks.iter().map(joined).collect();
        assert_eq!(joined, [false, true, true]);
        // Nothing to hide: nothing to show more of.
        let one = rendered(&"a ".repeat(2_000));
        assert!(!one.cuts.start.collapsible && !one.cuts.end.collapsible);
    }

    #[test]
    fn blocks_count_their_text_in_characters() {
        let blocks = crate::markdown::blocks(
            "# Héllo\n\n- a\n- bc\n\n---\n\n| x | y |\n|---|---|\n| 1 | 22 |",
        );
        assert_eq!(
            blocks.iter().map(length).collect::<Vec<_>>(),
            vec![5, 3, 1, 5]
        );
    }
}
