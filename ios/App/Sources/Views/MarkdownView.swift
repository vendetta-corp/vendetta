import VendettaKit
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
    /// Simple mode's chats show no tool-call lines, nor do a device's that hides them.
    @Environment(\.hidesToolCalls) private var hidesToolCalls

    var body: some View {
        let rendered = RenderedMarkdown.of(text)
        let collapsible = toggle != nil && limit.map { rendered.length > $0 + 200 } == true
        let shown = rendered.excerpt(limit: collapsible && collapsed ? limit : nil, tail: tail)
        VStack(alignment: .leading, spacing: 8) {
            if collapsible && collapsed && tail { MoreButton(title: "Earlier updates", expand: true, action: toggle) }
            ForEach(Self.runs(shown.blocks, hidingTools: hidesToolCalls), id: \.first!.id) { run in
                if run.count == 1, !run[0].isTool {
                    view(run[0])
                } else {
                    ToolCallRun(calls: run)
                }
            }
            if collapsible && !(collapsed && tail) {
                MoreButton(title: collapsed ? "Show more" : "Show less", expand: collapsed, action: toggle)
            }
        }
    }

    /// Each block on its own, but a run of tool calls together, as one group under a rule.
    static func runs(_ blocks: some Sequence<RenderedMarkdown.Block>, hidingTools: Bool) -> [[RenderedMarkdown.Block]] {
        var runs: [[RenderedMarkdown.Block]] = []
        for block in blocks {
            if block.isTool {
                if hidingTools { continue }
                if let last = runs.last?.last, last.isTool {
                    runs[runs.count - 1].append(block)
                    continue
                }
            }
            runs.append([block])
        }
        return runs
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
        case .tool:
            ToolCallRun(calls: [block])
        }
    }
}

private struct HidesToolCallsKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// Tool-call lines (`⏺ Bash(…)`) are left out of replies, as Simple mode's chats
    /// and a device that hides tool calls do.
    var hidesToolCalls: Bool {
        get { self[HidesToolCallsKey.self] }
        set { self[HidesToolCallsKey.self] = newValue }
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
/// Immutable once made, so any thread may make or read one.
final class RenderedMarkdown: @unchecked Sendable {
    struct Block: Identifiable {
        let id: Int
        let kind: Kind
        let length: Int

        var isTool: Bool {
            if case .tool = kind { return true }
            return false
        }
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
        cache.countLimit = 1500
        return cache
    }()

    static func isCached(_ text: String) -> Bool { cache.object(forKey: text as NSString) != nil }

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

/// Renders messages before they are shown, so a chat opens on text already
/// parsed: in the background as messages arrive, and on every core at once
/// for whatever a chat about to draw still lacks.
enum Prerender {
    private static let queue = DispatchQueue(label: "dev.gngeorgiev.vendetta.prerender", qos: .utility)

    /// What a chat about to open shows of its newest messages, with thinking
    /// and as this device shows tool calls.
    static var options: RowsOptions {
        RowsOptions(
            rows: ChatView.page, showThinking: true,
            showToolCalls: UserDefaults.standard.object(forKey: ChatView.toolCallsKey) as? Bool ?? true,
            foldResponses: false)
    }

    /// What the chat's rows render for these shown messages: Markdown, or linked plain text.
    static func texts(_ messages: some Sequence<Message>) -> [(text: String, markdown: Bool)] {
        messages.compactMap { message in
            guard !message.text.isEmpty else { return nil }
            switch message.format {
            case .markdown, .progress: return (message.text, true)
            case .plain, .question: return (message.text, false)
            case .styled, .progressCard, .progressUpdate: return nil
            }
        }
    }

    /// Renders in the background and returns at once.
    static func soon(_ messages: [Message]) {
        let work = texts(messages)
        guard !work.isEmpty else { return }
        queue.async { render(work.filter { !cached($0) }) }
    }

    /// Renders what is missing across every core, returning when done.
    static func now(_ messages: some Sequence<Message>) {
        let work = texts(messages).filter { !cached($0) }
        // One is as quick on this thread.
        guard work.count > 1 else { return }
        render(work)
    }

    private static func cached(_ item: (text: String, markdown: Bool)) -> Bool {
        item.markdown ? RenderedMarkdown.isCached(item.text) : Linkify.isCached(item.text)
    }

    private static func render(_ work: [(text: String, markdown: Bool)]) {
        DispatchQueue.concurrentPerform(iterations: work.count) { index in
            let item = work[index]
            if item.markdown { _ = RenderedMarkdown.of(item.text) } else { _ = Linkify.plain(item.text) }
        }
    }
}

struct CodeBlock: View {
    let language: String?
    let code: String
    let highlighted: AttributedString
    @State private var copied = false
    @Environment(\.staticMessages) private var staticMessages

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
            Scrolling(horizontal: !staticMessages) {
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

/// Content that scrolls sideways, or, for messages only shown, sits clipped where it is.
struct Scrolling<Content: View>: View {
    var horizontal: Bool
    @ViewBuilder var content: Content

    var body: some View {
        if horizontal {
            ScrollView(.horizontal, showsIndicators: false) { content }
        } else {
            content.frame(maxWidth: .infinity, alignment: .leading).clipped()
        }
    }
}

struct TableBlock: View {
    let header: [AttributedString]
    let rows: [[AttributedString]]
    @Environment(\.staticMessages) private var staticMessages

    var body: some View {
        Scrolling(horizontal: !staticMessages) {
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

/// A tool call line: the tool, and what it was given.
/// A tool call's icon, by what its tool does as the shared kit tells: a
/// terminal for commands, a page for reading, a pencil for edits, a
/// magnifier for searches, a globe for the web. A past call's is muted; the
/// one in flight takes the running tone.
struct ToolIcon: View {
    let name: String
    var done = true
    var live = false
    static let side: CGFloat = 14

    static func symbol(_ kind: ToolKind) -> String {
        switch kind {
        case .terminal: "terminal"
        case .read: "doc.text"
        case .edit: "square.and.pencil"
        case .search: "magnifyingglass"
        case .web: "globe"
        case .agent: "person.2"
        case .todo: "checklist"
        case .other: "wrench.and.screwdriver"
        }
    }

    var body: some View {
        Image(systemName: Self.symbol(ToolCalls.kind(name)))
            .font(.system(size: 11, weight: .medium))
            .foregroundStyle(live && !done ? Quiet.live : Quiet.muted)
            .frame(width: Self.side, height: Self.side)
            .accessibilityHidden(true)
    }
}

/// A run of tool calls in a reply, one compact line each under a hairline
/// rule, as the web shows them.
struct ToolCallRun: View {
    let calls: [RenderedMarkdown.Block]

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(calls) { block in
                if case .tool(let name, let detail) = block.kind {
                    ToolCallLine(name: name, detail: detail)
                }
            }
        }
        .padding(.vertical, 3)
        .padding(.leading, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .leading) {
            Rectangle().fill(Quiet.rule2).frame(width: Quiet.Metrics.hairline)
        }
    }
}

struct ToolCallLine: View {
    let name: String
    let detail: String?

    var body: some View {
        // What the tool does as its icon, the verb in ink, what it was given in mono.
        HStack(alignment: .center, spacing: 6) {
            ToolIcon(name: name)
            (Text(name).font(.callout.weight(.medium)).foregroundColor(Quiet.ink)
                + Text(detail.map { "(\($0))" } ?? "").font(.system(.footnote, design: .monospaced))
                .foregroundColor(Quiet.muted))
                .lineLimit(1)
                .truncationMode(.tail)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(detail.map { "\(name): \($0)" } ?? name)
    }
}
