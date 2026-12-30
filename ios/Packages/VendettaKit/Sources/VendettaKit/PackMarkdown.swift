/// Reads the Markdown the kit packs (`crates/kit/src/ffi_markdown.rs`): change both together.
extension Pack {
    /// Its styles in one byte, its text, and its link where the byte says it has one.
    private mutating func run() -> TextRun {
        let styles = u8()
        return TextRun(
            text: str(), bold: styles & 1 != 0, italic: styles & 2 != 0, strike: styles & 4 != 0,
            code: styles & 8 != 0, image: styles & 16 != 0, link: styles & 32 != 0 ? str() : nil)
    }

    mutating func runs() -> [TextRun] { list { $0.run() } }

    private mutating func cells() -> [[TextRun]] { list { $0.runs() } }

    mutating func blocks() -> [Block] { list { $0.block() } }

    private mutating func block() -> Block {
        switch u8() {
        case 0: .heading(level: u32(), runs: runs())
        case 1: .paragraph(runs: runs())
        case 2: .code(language: ostr(), text: str())
        case 3: .quote(callout: callout(), blocks: blocks())
        case 4: .list(items: list { $0.item() }, joined: bool())
        case 5: .table(header: cells(), rows: list { $0.cells() })
        case 6: .rule
        case 7: .tool(name: str(), detail: ostr(), described: bool())
        case let kind: fatalError("the kit packs no block \(kind)")
        }
    }

    private mutating func callout() -> Callout? {
        switch u8() {
        case 1: .note
        case 2: .tip
        case 3: .important
        case 4: .warning
        case 5: .caution
        default: nil
        }
    }

    /// Its checkbox: 0 for none, 1 open, 2 checked.
    private mutating func item() -> BlockItem {
        let marker = str(), box = u8()
        return BlockItem(marker: marker, checked: box == 0 ? nil : box == 2, blocks: blocks())
    }

    /// The blocks shown collapsed, or nil where the message is too short to collapse.
    mutating func shown() -> Range<Int>? {
        let start = Int(u32()), end = Int(u32())
        return bool() ? start..<end : nil
    }
}
