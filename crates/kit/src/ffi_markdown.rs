//! Markdown packed for the app to read in one pass, as messages are (`ffi_chat::Pack`): a reply is
//! hundreds of runs, and a UniFFI record of seven fields for each cost Swift ten times the parsing.
//! `ffi_c.rs` hands it out; VendettaKit's `Pack` (`PackMarkdown.swift`) reads it: change both together.
//! A block is a byte for its kind and its fields in order.
use crate::excerpt::{Rendered, Shown};
use crate::ffi_chat::Pack;
use crate::markdown::{Block, BlockItem, Callout, TextRun};

impl Pack {
    /// Its styles in one byte, its text, and its link where the byte says it has one.
    fn run(&mut self, run: &TextRun) {
        let styles = [
            run.bold,
            run.italic,
            run.strike,
            run.code,
            run.image,
            run.link.is_some(),
        ];
        let bits = styles.iter().enumerate();
        self.u8(bits.fold(0, |all, (bit, on)| all | u8::from(*on) << bit));
        self.str(&run.text);
        if let Some(link) = &run.link {
            self.str(link);
        }
    }

    fn runs(&mut self, runs: &[TextRun]) {
        self.list(runs, Self::run);
    }

    fn cells(&mut self, row: &[Vec<TextRun>]) {
        self.list(row, |p, cell| p.runs(cell));
    }

    fn block(&mut self, block: &Block) {
        match block {
            Block::Heading { level, runs } => {
                self.u8(0);
                self.u32(*level);
                self.runs(runs);
            }
            Block::Paragraph { runs } => {
                self.u8(1);
                self.runs(runs);
            }
            Block::Code { language, text } => {
                self.u8(2);
                self.ostr(language.as_deref());
                self.str(text);
            }
            Block::Quote { callout, blocks } => {
                self.u8(3);
                self.u8(match callout {
                    None => 0,
                    Some(Callout::Note) => 1,
                    Some(Callout::Tip) => 2,
                    Some(Callout::Important) => 3,
                    Some(Callout::Warning) => 4,
                    Some(Callout::Caution) => 5,
                });
                self.blocks(blocks);
            }
            Block::List { items, joined } => {
                self.u8(4);
                self.list(items, Self::item);
                self.bool(*joined);
            }
            Block::Table { header, rows } => {
                self.u8(5);
                self.cells(header);
                self.list(rows, |p, row| p.cells(row));
            }
            Block::Rule => self.u8(6),
            Block::Tool {
                name,
                detail,
                described,
            } => {
                self.u8(7);
                self.str(name);
                self.ostr(detail.as_deref());
                self.bool(*described);
            }
        }
    }

    /// Its checkbox: 0 for none, 1 open, 2 checked.
    fn item(&mut self, item: &BlockItem) {
        self.str(&item.marker);
        self.u8(item.checked.map_or(0, |checked| 1 + u8::from(checked)));
        self.blocks(&item.blocks);
    }

    fn blocks(&mut self, blocks: &[Block]) {
        self.list(blocks, Self::block);
    }

    fn shown(&mut self, shown: Shown) {
        self.u32(shown.start as u32);
        self.u32(shown.end as u32);
        self.bool(shown.collapsible);
    }
}

fn packed(fill: impl FnOnce(&mut Pack)) -> Vec<u8> {
    let mut pack = Pack(Vec::new());
    fill(&mut pack);
    pack.0
}

pub(crate) fn runs(runs: &[TextRun]) -> Vec<u8> {
    packed(|p| p.runs(runs))
}

pub(crate) fn blocks(blocks: &[Block]) -> Vec<u8> {
    packed(|p| p.blocks(blocks))
}

/// The blocks, then where they cut collapsed: from the start, and for a running turn from the end.
pub(crate) fn rendered(rendered: &Rendered) -> Vec<u8> {
    packed(|p| {
        p.blocks(&rendered.blocks);
        p.shown(rendered.cuts.start);
        p.shown(rendered.cuts.end);
    })
}
