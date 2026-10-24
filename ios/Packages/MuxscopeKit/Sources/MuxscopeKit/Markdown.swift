import Foundation

/// Block structure of agent Markdown. Inline styling is left to the renderer.
public enum MarkdownBlock: Equatable, Sendable {
    case heading(level: Int, text: String)
    case paragraph(String)
    case code(language: String?, text: String)
    case quote(String)
    case list([ListItem])
    case table(header: [String], rows: [[String]])
    case rule
    /// A tool call, as Claude Code shows it: `⏺ Bash(cargo test)`.
    case tool(name: String, detail: String?)

    public struct ListItem: Equatable, Sendable {
        public var marker: String
        public var depth: Int
        public var text: String
        public var checked: Bool?
    }
}

public enum Markdown {
    static func tool(_ line: String) -> MarkdownBlock? {
        guard line.hasPrefix("⏺ ") else { return nil }
        let rest = line.dropFirst(2)
        guard let open = rest.firstIndex(of: "("), rest.hasSuffix(")") else {
            return rest.isEmpty || rest.contains(" ") ? nil : .tool(name: String(rest), detail: nil)
        }
        let name = rest[..<open]
        guard !name.isEmpty, !name.contains(" ") else { return nil }
        return .tool(name: String(name), detail: String(rest[rest.index(after: open)..<rest.index(before: rest.endIndex)]))
    }

    public static func blocks(_ text: String) -> [MarkdownBlock] {
        var blocks: [MarkdownBlock] = []
        var paragraph: [String] = []
        var quote: [String] = []
        var items: [MarkdownBlock.ListItem] = []
        let lines = text.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")

        func flush() {
            if !paragraph.isEmpty {
                blocks.append(.paragraph(paragraph.joined(separator: "\n")))
                paragraph = []
            }
            if !quote.isEmpty {
                blocks.append(.quote(quote.joined(separator: "\n")))
                quote = []
            }
            if !items.isEmpty {
                blocks.append(.list(items))
                items = []
            }
        }

        var index = 0
        while index < lines.count {
            let line = lines[index]
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                flush()
                let fence = String(trimmed.prefix(3))
                let language = trimmed.dropFirst(3).trimmingCharacters(in: .whitespaces)
                var body: [String] = []
                index += 1
                while index < lines.count, !lines[index].trimmingCharacters(in: .whitespaces).hasPrefix(fence) {
                    body.append(lines[index])
                    index += 1
                }
                blocks.append(.code(language: language.isEmpty ? nil : language, text: body.joined(separator: "\n")))
                index += 1
                continue
            }
            if trimmed.isEmpty {
                flush()
                index += 1
                continue
            }
            if let heading = Self.heading(trimmed) {
                flush()
                blocks.append(heading)
                index += 1
                continue
            }
            if let tool = Self.tool(trimmed) {
                flush()
                blocks.append(tool)
                index += 1
                continue
            }
            if trimmed.count >= 3, Set(trimmed.replacingOccurrences(of: " ", with: "")).count == 1,
                let first = trimmed.first, "-*_".contains(first), paragraph.isEmpty
            {
                flush()
                blocks.append(.rule)
                index += 1
                continue
            }
            if trimmed.hasPrefix(">") {
                if !paragraph.isEmpty || !items.isEmpty { flushKeepingQuote(&blocks, &paragraph, &items) }
                var body = trimmed.dropFirst()
                if body.hasPrefix(" ") { body = body.dropFirst() }
                quote.append(String(body))
                index += 1
                continue
            }
            if trimmed.hasPrefix("|"), index + 1 < lines.count, Self.isTableDivider(lines[index + 1]) {
                flush()
                let header = Self.cells(trimmed)
                var rows: [[String]] = []
                index += 2
                while index < lines.count, lines[index].trimmingCharacters(in: .whitespaces).hasPrefix("|") {
                    rows.append(Self.cells(lines[index].trimmingCharacters(in: .whitespaces)))
                    index += 1
                }
                blocks.append(.table(header: header, rows: rows))
                continue
            }
            if let item = Self.listItem(line) {
                if !paragraph.isEmpty || !quote.isEmpty {
                    let pending = items
                    items = []
                    flush()
                    items = pending
                }
                items.append(item)
                index += 1
                continue
            }
            if !items.isEmpty, line.hasPrefix("  ") {
                items[items.count - 1].text += "\n" + trimmed
                index += 1
                continue
            }
            if !quote.isEmpty || !items.isEmpty { flush() }
            paragraph.append(line)
            index += 1
        }
        flush()
        return blocks
    }

    private static func flushKeepingQuote(
        _ blocks: inout [MarkdownBlock], _ paragraph: inout [String], _ items: inout [MarkdownBlock.ListItem]
    ) {
        if !paragraph.isEmpty {
            blocks.append(.paragraph(paragraph.joined(separator: "\n")))
            paragraph = []
        }
        if !items.isEmpty {
            blocks.append(.list(items))
            items = []
        }
    }

    static func heading(_ line: String) -> MarkdownBlock? {
        let hashes = line.prefix { $0 == "#" }.count
        guard (1...6).contains(hashes) else { return nil }
        let rest = line.dropFirst(hashes)
        guard rest.hasPrefix(" ") else { return nil }
        return .heading(level: hashes, text: rest.trimmingCharacters(in: .whitespaces))
    }

    static func listItem(_ line: String) -> MarkdownBlock.ListItem? {
        let indent = line.prefix { $0 == " " || $0 == "\t" }.count
        let body = line.dropFirst(indent)
        var marker: String
        var rest: Substring
        if let first = body.first, "-*+".contains(first), body.dropFirst().hasPrefix(" ") {
            marker = "•"
            rest = body.dropFirst(2)
        } else {
            let digits = body.prefix { $0.isNumber }
            guard !digits.isEmpty, digits.count <= 4 else { return nil }
            let after = body.dropFirst(digits.count)
            guard let punctuation = after.first, punctuation == "." || punctuation == ")",
                after.dropFirst().hasPrefix(" ")
            else { return nil }
            marker = "\(digits)."
            rest = after.dropFirst(2)
        }
        var checked: Bool?
        if rest.hasPrefix("[ ] ") {
            checked = false
            rest = rest.dropFirst(4)
        } else if rest.hasPrefix("[x] ") || rest.hasPrefix("[X] ") {
            checked = true
            rest = rest.dropFirst(4)
        }
        if checked != nil { marker = "" }
        return .init(marker: marker, depth: indent / 2, text: String(rest), checked: checked)
    }

    static func isTableDivider(_ line: String) -> Bool {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.hasPrefix("|"), trimmed.contains("-") else { return false }
        return trimmed.allSatisfy { "|-: ".contains($0) }
    }

    static func cells(_ line: String) -> [String] {
        var trimmed = Substring(line)
        if trimmed.hasPrefix("|") { trimmed = trimmed.dropFirst() }
        if trimmed.hasSuffix("|") { trimmed = trimmed.dropLast() }
        return trimmed.split(separator: "|", omittingEmptySubsequences: false)
            .map { $0.trimmingCharacters(in: .whitespaces) }
    }
}
