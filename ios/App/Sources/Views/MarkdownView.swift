import MuxscopeKit
import SwiftUI
import UIKit

/// Native rendering of agent Markdown: headings, lists, quotes, tables, and
/// scrollable code blocks with copy. Long text shows a part (the start, or for
/// live progress the end) with a control that opens the whole message.
struct MarkdownView: View {
    let text: String
    var dimQuotes = false
    /// The excerpt length when collapsed; text this short never collapses.
    var limit: Int? = nil
    /// Live progress keeps its newest part when collapsed.
    var tail = false
    var collapsed = false
    /// Without a toggle the whole text shows and cannot collapse.
    var toggle: (() -> Void)? = nil

    var body: some View {
        let rendered = RenderedMarkdown.of(text)
        let collapsible = toggle != nil && limit.map { rendered.length > $0 + 200 } == true
        let shown = rendered.excerpt(limit: collapsible && collapsed ? limit : nil, tail: tail)
        VStack(alignment: .leading, spacing: 8) {
            if collapsible && collapsed && tail { MoreButton(title: "Earlier updates", expand: true, action: toggle) }
            ForEach(shown.blocks) { block in
                view(block)
            }
            if collapsible && !(collapsed && tail) {
                MoreButton(title: collapsed ? "Show more" : "Show less", expand: collapsed, action: toggle)
            }
        }
    }

    @ViewBuilder
    func view(_ block: RenderedMarkdown.Block) -> some View {
        switch block.kind {
        case .heading(let level, let text):
            RichText(
                text,
                font: level == 1
                    ? TextFont(style: .title3, bold: true)
                    : level == 2 ? TextFont(style: .headline) : TextFont(style: .subheadline, bold: true)
            )
            .padding(.top, 2)
        case .paragraph(let text):
            RichText(text)
        case .code(let language, let code, let highlighted):
            CodeBlock(language: language, code: code, highlighted: highlighted)
        case .quote(let text):
            HStack(alignment: .top, spacing: 8) {
                RoundedRectangle(cornerRadius: 1.5).fill(Color.secondary.opacity(0.5)).frame(width: 3)
                RichText(text, font: dimQuotes ? TextFont(style: .callout, italic: true) : .body, secondary: true)
            }
        case .list(let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        if let checked = item.checked {
                            Image(systemName: checked ? "checkmark.square.fill" : "square")
                                .foregroundStyle(checked ? Color.green : Color.secondary)
                        } else {
                            Text(item.marker).monospacedDigit().foregroundStyle(.secondary)
                        }
                        RichText(item.text)
                    }
                    .padding(.leading, CGFloat(item.depth) * 16)
                }
            }
        case .table(let header, let rows):
            TableBlock(header: header, rows: rows)
        case .rule:
            Divider()
        case .tool(let name, let detail):
            ToolCallLine(name: name, detail: detail)
        }
    }
}

struct MoreButton: View {
    var title: String
    var expand = true
    var action: (() -> Void)?

    var body: some View {
        if let action {
            Button {
                Haptics.select()
                withAnimation(.snappy) { action() }
            } label: {
                HStack(spacing: 4) {
                    Text(title)
                    Image(systemName: expand ? "chevron.down" : "chevron.up").font(.caption.weight(.semibold))
                }
                .font(.subheadline.weight(.semibold))
            }
            .buttonStyle(.borderless)
            .accessibilityIdentifier("show-more")
        }
    }
}

/// Parsed and styled Markdown, cached by text: rows re-render often, and
/// parsing, inline styling, and highlighting cost more than drawing.
final class RenderedMarkdown {
    struct Block: Identifiable {
        let id: Int
        let kind: Kind
        let length: Int
    }

    enum Kind {
        case heading(Int, AttributedString)
        case paragraph(AttributedString)
        case code(language: String?, code: String, highlighted: AttributedString)
        case quote(AttributedString)
        case list([Item])
        case table(header: [AttributedString], rows: [[AttributedString]])
        case rule
        case tool(name: String, detail: String?)
    }

    struct Item {
        var marker: String
        var depth: Int
        var checked: Bool?
        var text: AttributedString
    }

    struct Excerpt {
        var blocks: ArraySlice<Block>
        var clipped: Bool
    }

    let blocks: [Block]
    var length: Int { blocks.reduce(0) { $0 + $1.length } }
    private static let cache: NSCache<NSString, RenderedMarkdown> = {
        let cache = NSCache<NSString, RenderedMarkdown>()
        cache.countLimit = 400
        return cache
    }()

    static func of(_ text: String) -> RenderedMarkdown {
        if let hit = cache.object(forKey: text as NSString) { return hit }
        let value = RenderedMarkdown(text)
        cache.setObject(value, forKey: text as NSString)
        return value
    }

    private init(_ text: String) {
        blocks = Markdown.blocks(text).enumerated().map { index, block in
            switch block {
            case .heading(let level, let text):
                return Block(id: index, kind: .heading(level, Self.inline(text)), length: text.count)
            case .paragraph(let text):
                return Block(id: index, kind: .paragraph(Self.inline(text)), length: text.count)
            case .code(let language, let code):
                return Block(
                    id: index, kind: .code(language: language, code: code, highlighted: Highlighter.highlight(code, language: language)),
                    length: code.count)
            case .quote(let text):
                return Block(id: index, kind: .quote(Self.inline(text)), length: text.count)
            case .list(let items):
                return Block(
                    id: index,
                    kind: .list(items.map { Item(marker: $0.marker, depth: $0.depth, checked: $0.checked, text: Self.inline($0.text)) }),
                    length: items.reduce(0) { $0 + $1.text.count })
            case .table(let header, let rows):
                return Block(
                    id: index,
                    kind: .table(header: header.map(Self.inline), rows: rows.map { $0.map(Self.inline) }),
                    length: rows.reduce(header.joined().count) { $0 + $1.joined().count })
            case .rule:
                return Block(id: index, kind: .rule, length: 1)
            case .tool(let name, let detail):
                return Block(id: index, kind: .tool(name: name, detail: detail), length: name.count + (detail?.count ?? 0))
            }
        }
    }

    /// Whole blocks from the start (or end) totalling about `limit` characters, at least one.
    func excerpt(limit: Int?, tail: Bool) -> Excerpt {
        guard let limit, blocks.reduce(0, { $0 + $1.length }) > limit else {
            return Excerpt(blocks: blocks[...], clipped: false)
        }
        var total = 0
        var count = 0
        for block in tail ? blocks.reversed() : blocks {
            if count > 0 && total + block.length > limit { break }
            total += block.length
            count += 1
        }
        let slice = tail ? blocks.suffix(count) : blocks.prefix(count)
        return Excerpt(blocks: slice, clipped: count < blocks.count)
    }

    static func inline(_ text: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(
            interpretedSyntax: .inlineOnlyPreservingWhitespace, failurePolicy: .returnPartiallyParsedIfPossible)
        guard var value = try? AttributedString(markdown: text, options: options) else {
            return AttributedString(text)
        }
        for run in value.runs where run.inlinePresentationIntent?.contains(.code) == true {
            value[run.range].font = .system(.callout, design: .monospaced)
            value[run.range].backgroundColor = Color(uiColor: .tertiarySystemFill)
        }
        Linkify.apply(&value)
        return value
    }
}

struct CodeBlock: View {
    let language: String?
    let code: String
    let highlighted: AttributedString
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(language ?? "code").font(.caption.monospaced()).foregroundStyle(.secondary)
                Spacer()
                SwiftUI.Button {
                    UIPasteboard.general.string = code
                    copied = true
                    Haptics.success()
                } label: {
                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                        .contentTransition(.symbolEffect(.replace))
                }
                .buttonStyle(.borderless)
                .accessibilityLabel("Copy code")
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Color(uiColor: .tertiarySystemFill))
            ScrollView(.horizontal, showsIndicators: false) {
                Text(highlighted)
                    .font(.system(.footnote, design: .monospaced))
                    .padding(10)
                    .fixedSize(horizontal: true, vertical: false)
            }
        }
        .background(Color(uiColor: .systemBackground).opacity(0.6))
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(Color.secondary.opacity(0.2)))
        .task(id: copied) {
            if copied {
                try? await Task.sleep(nanoseconds: 1_500_000_000)
                copied = false
            }
        }
    }
}

/// Light keyword, string, number, and comment coloring.
enum Highlighter {
    static let keywords: Set<String> = [
        "fn", "let", "mut", "pub", "impl", "struct", "enum", "match", "if", "else", "for", "while", "loop",
        "return", "use", "mod", "trait", "const", "static", "async", "await", "func", "var", "class", "import",
        "def", "self", "Self", "true", "false", "nil", "None", "Some", "Ok", "Err", "in", "where", "type",
        "function", "export", "interface", "extends", "new", "try", "catch", "throw", "guard", "case", "switch",
        "break", "continue", "package", "from", "as", "do", "then", "fi", "echo",
    ]

    static func highlight(_ code: String, language: String?) -> AttributedString {
        guard code.count < 20_000 else { return AttributedString(code) }
        var result = AttributedString()
        let comment = language.map { ["python", "py", "sh", "bash", "fish", "toml", "yaml", "ruby"].contains($0) } == true ? "#" : "//"
        for (index, line) in code.components(separatedBy: "\n").enumerated() {
            if index > 0 { result.append(AttributedString("\n")) }
            var rest = Substring(line)
            if let range = line.range(of: comment), !line[..<range.lowerBound].contains("\"") {
                rest = line[..<range.lowerBound]
                result.append(tokens(rest))
                var value = AttributedString(String(line[range.lowerBound...]))
                value.foregroundColor = .gray
                result.append(value)
                continue
            }
            result.append(tokens(rest))
        }
        return result
    }

    static func tokens(_ line: Substring) -> AttributedString {
        var result = AttributedString()
        var word = ""
        var inString: Character?
        func flush() {
            guard !word.isEmpty else { return }
            var value = AttributedString(word)
            if keywords.contains(word) {
                value.foregroundColor = .pink
            } else if word.first?.isNumber == true {
                value.foregroundColor = .orange
            } else if word.first?.isUppercase == true {
                value.foregroundColor = .teal
            }
            result.append(value)
            word = ""
        }
        var string = ""
        for character in line {
            if let quote = inString {
                string.append(character)
                if character == quote {
                    var value = AttributedString(string)
                    value.foregroundColor = .green
                    result.append(value)
                    string = ""
                    inString = nil
                }
            } else if character == "\"" || character == "'" && word.isEmpty {
                flush()
                inString = character
                string = String(character)
            } else if character.isLetter || character.isNumber || character == "_" {
                word.append(character)
            } else {
                flush()
                result.append(AttributedString(String(character)))
            }
        }
        flush()
        if !string.isEmpty {
            var value = AttributedString(string)
            value.foregroundColor = .green
            result.append(value)
        }
        return result
    }
}

struct TableBlock: View {
    let header: [AttributedString]
    let rows: [[AttributedString]]

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 6) {
                GridRow {
                    ForEach(Array(header.enumerated()), id: \.offset) { _, cell in
                        Text(cell).font(.footnote.bold())
                    }
                }
                Divider()
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    GridRow {
                        ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                            Text(cell).font(.footnote)
                        }
                    }
                }
            }
            .padding(10)
        }
        // As tall as the table, not as tall as the space offered.
        .fixedSize(horizontal: false, vertical: true)
        .background(Color(uiColor: .tertiarySystemFill), in: RoundedRectangle(cornerRadius: 10))
    }
}

/// A tool call line in Claude Code's style: a dot, the tool, and what it was given.
struct ToolCallLine: View {
    let name: String
    let detail: String?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text("⏺").font(.caption).foregroundStyle(.green)
            (Text(name).font(.callout.weight(.semibold))
                // Paths have no spaces; let them wrap after each slash.
                + Text(detail.map { "(\($0.replacingOccurrences(of: "/", with: "/\u{200B}")))" } ?? "")
                .font(.callout.monospaced()).foregroundColor(.secondary))
                .lineLimit(2)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(detail.map { "\(name): \($0)" } ?? name)
    }
}
