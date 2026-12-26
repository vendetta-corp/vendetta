import Foundation

/// Agent Markdown as the shared Rust kit reads it: blocks whose text is styled runs, their links
/// already checked (`link_target`). Clients only draw them; fixtures/kit/markdown.json holds cases.
public enum Markdown {
    public static func blocks(_ text: String) -> [Block] {
        markdownBlocks(text: text)
    }

    /// Text that is inline Markdown whatever its lines start with, as a thought is.
    public static func inline(_ text: String) -> [TextRun] {
        markdownInline(text: text)
    }

    /// Plain text with its web and email addresses, written bare, as links.
    public static func linked(_ text: String) -> [TextRun] {
        // Every address has one of these: most text crosses to the kit for nothing.
        guard text.contains("@") || text.contains("://") || text.contains("www.") else {
            return [TextRun(text: text, bold: false, italic: false, strike: false, code: false, image: false, link: nil)]
        }
        return markdownLinked(text: text)
    }

    /// Whether a message's link may open: a chat, a page or an address, and nothing the app does.
    public static func opens(_ link: URL) -> Bool {
        messageLinkOpens(link: link.absoluteString)
    }

    /// A message's blocks, and the blocks that show collapsed: from the start,
    /// and for a running turn from the end; nil where it is too short to collapse.
    public static func rendered(_ text: String) -> (blocks: [Block], start: Range<Int>?, end: Range<Int>?) {
        let kit = markdownRendered(text: text)
        func range(_ shown: KitShown) -> Range<Int>? { shown.collapsible ? Int(shown.start)..<Int(shown.end) : nil }
        return (kit.blocks, range(kit.start), range(kit.end))
    }
}

/// Tool-call lines (`⏺ Bash(cargo test)`) in an agent's responses, which each
/// device shows or hides. The shared Rust kit removes them;
/// fixtures/kit/tool_calls.json holds cases.
public enum ToolCalls {
    /// Results by text, as rows ask again on every render; any thread may ask.
    private static let cache: NSCache<NSString, NSString> = {
        let cache = NSCache<NSString, NSString>()
        cache.countLimit = 2000
        return cache
    }()

    /// One tool-call line as its tool and what it was given; nil for any other line.
    public static func parse(_ line: String) -> (name: String, detail: String?)? {
        guard line.contains("\u{23FA}"), let parts = toolCallLine(line: line) else { return nil }
        return (parts.name, parts.detail)
    }

    /// What a tool does, by its name, for its icon.
    public static func kind(_ name: String) -> ToolKind {
        toolKind(name: name)
    }


    /// The text without its tool-call lines; empty when it held only those.
    public static func without(_ text: String) -> String {
        guard text.contains("\u{23FA}") else { return text }
        let key = text as NSString
        if let value = cache.object(forKey: key) { return value as String }
        let value = withoutToolCalls(text: text)
        cache.setObject(value as NSString, forKey: key)
        return value
    }
}

