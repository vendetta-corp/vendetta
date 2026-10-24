import MuxscopeKit
import SwiftUI
import UIKit

/// Native rendering of agent Markdown: headings, lists, quotes, tables, and
/// scrollable code blocks with copy.
struct MarkdownView: View {
    let text: String
    var dimQuotes = false

    var body: some View {
        let blocks = Markdown.blocks(text)
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                view(block)
            }
        }
        .textSelection(.enabled)
    }

    @ViewBuilder
    func view(_ block: MarkdownBlock) -> some View {
        switch block {
        case .heading(let level, let text):
            Text(inline(text))
                .font(level == 1 ? .title3.bold() : level == 2 ? .headline : .subheadline.bold())
                .padding(.top, 2)
        case .paragraph(let text):
            Text(inline(text)).fixedSize(horizontal: false, vertical: true)
        case .code(let language, let code):
            CodeBlock(language: language, code: code)
        case .quote(let text):
            HStack(alignment: .top, spacing: 8) {
                RoundedRectangle(cornerRadius: 1.5).fill(Color.secondary.opacity(0.5)).frame(width: 3)
                Text(inline(text))
                    .font(dimQuotes ? .callout.italic() : .body)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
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
                        Text(inline(item.text)).fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.leading, CGFloat(item.depth) * 16)
                }
            }
        case .table(let header, let rows):
            TableBlock(header: header, rows: rows)
        case .rule:
            Divider()
        }
    }

    func inline(_ text: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(
            interpretedSyntax: .inlineOnlyPreservingWhitespace, failurePolicy: .returnPartiallyParsedIfPossible)
        guard var value = try? AttributedString(markdown: text, options: options) else {
            return AttributedString(text)
        }
        for run in value.runs where run.inlinePresentationIntent?.contains(.code) == true {
            value[run.range].font = .system(.callout, design: .monospaced)
            value[run.range].backgroundColor = Color(uiColor: .tertiarySystemFill)
        }
        return value
    }
}

struct CodeBlock: View {
    let language: String?
    let code: String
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
                Text(Highlighter.highlight(code, language: language))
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
    let header: [String]
    let rows: [[String]]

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
        .background(Color(uiColor: .tertiarySystemFill), in: RoundedRectangle(cornerRadius: 10))
    }
}
