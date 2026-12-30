import VendettaKit
import SwiftUI
import UIKit

/// Native rendering of agent Markdown: headings, lists, quotes, tables, and
/// scrollable code blocks with copy. Long text shows a part (the start, or for
/// live progress the end) with a control that opens the whole message.
struct MarkdownView: View {
    let text: String
    /// Where it cuts collapsed (`MessageLook`): from the start, or for live
    /// progress from the end; nil, or text too short, never collapses.
    var cut: Collapse? = nil
    var collapsed = false
    /// Without a toggle the whole text shows and cannot collapse.
    var toggle: (() -> Void)? = nil

    var body: some View {
        let rendered = RenderedMarkdown.of(text)
        let range = toggle == nil ? nil : rendered.cut(cut)
        let collapsible = range != nil
        let tail = cut == .end
        let shown = collapsed ? range.map { rendered.blocks[$0] } ?? rendered.blocks[...] : rendered.blocks[...]
        VStack(alignment: .leading, spacing: ChatBubble.gap) {
            if collapsible && collapsed && tail { MoreButton(title: "Earlier updates", expand: true, action: toggle) }
            MarkdownBlocks(blocks: shown)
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
}

/// Blocks one under another: a message's, a quote's, or a list item's.
struct MarkdownBlocks: View {
    let blocks: ArraySlice<RenderedMarkdown.Block>
    /// In a quote, or a done item.
    var secondary = false
    /// A device that hides tool calls shows no tool-call lines.
    @Environment(\.hidesToolCalls) private var hidesToolCalls

    var body: some View {
        ForEach(MarkdownView.runs(blocks, hidingTools: hidesToolCalls), id: \.first!.id) { run in
            if run.count == 1, !run[0].isTool {
                MarkdownBlock(block: run[0], secondary: secondary)
                    .padding(.top, run[0].isJoined && run[0].id != blocks.first?.id ? ChatBubble.itemGap - ChatBubble.gap : 0)
            } else {
                ToolCallRun(calls: run)
            }
        }
    }
}

private struct MarkdownBlock: View {
    let block: RenderedMarkdown.Block
    var secondary: Bool

    var body: some View {
        switch block.kind {
        case .heading(let level, let text):
            RichText(
                text,
                font: level <= 2 ? TextFont(style: .headline) : TextFont(bold: true), secondary: secondary
            )
            .padding(.top, 2)
        case .paragraph(let text):
            RichText(text, secondary: secondary)
        case .code(let language, let code, let highlighted):
            CodeBlock(language: language, code: code, highlighted: highlighted)
        case .quote(let callout, let blocks):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 1).fill(Color(uiColor: callout?.bar ?? Quiet.rule2UI)).frame(width: 2)
                VStack(alignment: .leading, spacing: ChatBubble.innerGap) {
                    if let callout {
                        Text(callout.name).secondFont(.semibold).foregroundStyle(Color(uiColor: callout.ink))
                    }
                    MarkdownBlocks(blocks: blocks[...], secondary: secondary || callout == nil)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
        case .list(let items, _):
            VStack(alignment: .leading, spacing: ChatBubble.itemGap) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        if let checked = item.checked {
                            Image(systemName: checked ? "checkmark.square.fill" : "square")
                                .foregroundStyle(checked ? Quiet.live : Quiet.muted)
                        } else {
                            Text(item.marker).font(.callout).monospacedDigit().foregroundStyle(Quiet.ink2)
                        }
                        VStack(alignment: .leading, spacing: ChatBubble.innerGap) {
                            MarkdownBlocks(blocks: item.blocks[...], secondary: secondary || item.checked == true)
                        }
                    }
                }
            }
        case .table(let header, let rows):
            TableBlock(header: header, rows: rows)
        case .rule:
            Hairline(color: Quiet.rule2)
        case .tool:
            ToolCallRun(calls: [block])
        }
    }
}

extension Callout {
    var name: String {
        switch self {
        case .note: "Note"
        case .tip: "Tip"
        case .important: "Important"
        case .warning: "Warning"
        case .caution: "Caution"
        }
    }

    /// The bar beside it.
    var bar: UIColor {
        switch self {
        case .note: Quiet.readyUI
        case .tip: Quiet.liveUI
        case .important: Quiet.mutedUI
        case .warning: Quiet.askUI
        case .caution: Quiet.alarmUI
        }
    }

    /// Its name.
    var ink: UIColor {
        switch self {
        case .note: Quiet.readyInkUI
        case .tip: Quiet.liveInkUI
        case .important: Quiet.inkUI
        case .warning: Quiet.askInkUI
        case .caution: Quiet.alarmInkUI
        }
    }
}

private struct HidesToolCallsKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// Tool-call lines (`⏺ Bash(…)`) are left out of replies, as a device that hides tool calls does.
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
                    Image(systemName: expand ? "chevron.down" : "chevron.up").font(.caption2.weight(.semibold))
                }
                .secondFont(.medium)
                .foregroundStyle(Quiet.ink2)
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

        var isJoined: Bool {
            if case .list(_, joined: true) = kind { true } else { false }
        }

        var isTool: Bool {
            if case .tool = kind { return true }
            return false
        }
    }

    enum Kind {
        case heading(Int, AttributedString)
        case paragraph(AttributedString)
        case code(language: String?, code: String, highlighted: AttributedString)
        case quote(Callout?, [Block])
        /// `joined` goes on from the list before it, parted only where a collapsed message is cut.
        case list([Item], joined: Bool)
        case table(header: [AttributedString], rows: [[AttributedString]])
        case rule
        /// `described`: `detail` is the call's own description, in words.
        case tool(name: String, detail: String?, described: Bool)
    }

    struct Item {
        var marker: String
        var checked: Bool?
        var blocks: [Block]
    }

    let blocks: [Block]
    /// The blocks that show collapsed, from the start and from the end
    /// (`excerpt::cuts`); nil where it is too short to collapse.
    let start: Range<Int>?
    let end: Range<Int>?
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
        let rendered = Markdown.rendered(text)
        start = rendered.start
        end = rendered.end
        blocks = Self.styled(rendered.blocks)
    }

    private static func styled(_ blocks: [VendettaKit.Block]) -> [Block] {
        blocks.enumerated().map { index, block in
            let kind: Kind =
                switch block {
                case .heading(let level, let runs): .heading(Int(level), styled(runs))
                case .paragraph(let runs): .paragraph(styled(runs))
                case .code(let language, let code):
                    .code(language: language, code: code, highlighted: Highlighter.highlight(code, language: language))
                case .quote(let callout, let blocks): .quote(callout, styled(blocks))
                case .list(let items, let joined):
                    .list(items.map { Item(marker: $0.marker, checked: $0.checked, blocks: styled($0.blocks)) }, joined: joined)
                case .table(let header, let rows): .table(header: header.map { styled($0) }, rows: rows.map { $0.map { styled($0) } })
                case .rule: .rule
                case .tool(let name, let detail, let described): .tool(name: name, detail: detail, described: described)
                }
            return Block(id: index, kind: kind)
        }
    }

    /// The blocks that show collapsed where it cuts there.
    func cut(_ cut: Collapse?) -> Range<Int>? {
        switch cut {
        case .start: start
        case .end: end
        case nil: nil
        }
    }

    /// Text that is inline Markdown whatever its lines start with.
    static func inline(_ text: String) -> AttributedString { styled(Markdown.inline(text)) }

    /// The kit's runs with this app's code style; their links are the kit's to allow.
    private static func styled(_ runs: [TextRun]) -> AttributedString {
        var value = AttributedString()
        for run in runs {
            var attributes = AttributeContainer()
            var intent: InlinePresentationIntent = []
            if run.bold { intent.insert(.stronglyEmphasized) }
            if run.italic { intent.insert(.emphasized) }
            if run.strike { intent.insert(.strikethrough) }
            if run.code {
                intent.insert(.code)
                attributes.font = .system(.subheadline, design: .monospaced)
                attributes.foregroundColor = Quiet.codeInk
                attributes.backgroundColor = Quiet.paper3
            }
            if !intent.isEmpty { attributes.inlinePresentationIntent = intent }
            if let link = run.link { attributes.link = URL(string: link) }
            value.append(AttributedString(run.text, attributes: attributes))
        }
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
            showLiveDiffs: UserDefaults.standard.object(forKey: ChatView.liveDiffsKey) as? Bool ?? true)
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

    /// Renders in the background, one at a time, and returns at once: never taking every
    /// core from the main thread as the reader scrolls.
    static func soon(_ messages: [Message]) {
        let work = texts(messages)
        guard !work.isEmpty else { return }
        queue.async {
            for item in work where !cached(item) {
                if item.markdown { _ = RenderedMarkdown.of(item.text) } else { _ = Linkify.plain(item.text) }
            }
        }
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
                Text(language ?? "code").font(.caption).foregroundStyle(Quiet.muted)
                Spacer()
                SwiftUI.Button {
                    UIPasteboard.general.string = code
                    copied = true
                    Haptics.success()
                } label: {
                    Image(systemName: copied ? "checkmark" : "doc.on.doc").font(.footnote).foregroundStyle(Quiet.ink2)
                        .contentTransition(.symbolEffect(.replace))
                }
                .buttonStyle(.borderless)
                .accessibilityLabel("Copy code")
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
            Scrolling(horizontal: !staticMessages) {
                Text(highlighted)
                    .font(.system(.footnote, design: .monospaced))
                    .padding(.horizontal, 12)
                    .padding(.top, 6)
                    .padding(.bottom, 12)
                    .fixedSize(horizontal: true, vertical: false)
            }
        }
        .chatCard(Quiet.codeGround)
        .task(id: copied) {
            if copied {
                try? await Task.sleep(nanoseconds: 1_500_000_000)
                copied = false
            }
        }
    }
}

/// Light keyword, string, number, and comment coloring, as the kit runs it
/// (`crates/kit/src/highlight.rs`); rendered once per text, off the scroll.
enum Highlighter {
    static func highlight(_ code: String, language: String?) -> AttributedString {
        var result = AttributedString()
        for token in codeTokens(code: code, language: language) {
            var value = AttributedString(token.text)
            switch token.kind {
            case .plain: break
            case .keyword: value.foregroundColor = Quiet.codeKeyword
            case .string: value.foregroundColor = Quiet.codeString
            case .number: value.foregroundColor = Quiet.codeNumber
            case .type: value.foregroundColor = Quiet.codeType
            case .comment: value.foregroundColor = Quiet.muted
            }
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
                        Text(cell).font(.footnote.weight(.semibold)).foregroundStyle(Quiet.ink2)
                    }
                }
                Hairline(color: Quiet.rule2)
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    GridRow {
                        ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                            Text(cell).font(.footnote)
                        }
                    }
                }
            }
            .padding(12)
        }
        // As tall as the table, not as tall as the space offered.
        .fixedSize(horizontal: false, vertical: true)
        .chatCard(Quiet.paper)
    }
}

/// A tool call's icon, by what its tool does as the shared kit tells: a
/// terminal for commands, a page for reading, a pencil on a page for edits, a
/// magnifier for searches, a globe for the web. A thin outline in the colour
/// of its kind of work, never the filled disc of a state.
struct ToolIcon: View {
    let name: String
    static let side: CGFloat = 16

    static func symbol(_ kind: WireWorkKind) -> String {
        switch kind {
        case .read: "doc.text"
        case .edit: "square.and.pencil"
        case .run: "terminal"
        case .web: "globe"
        case .agent: "person.2"
        case .other: "wrench.and.screwdriver"
        case .think: thinking
        }
    }

    static let thinking = "brain"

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

    /// How much larger icons beside words stand at the owner's text size, as `StateGlyph` does.
    @MainActor static var scale: CGFloat { min(UIFontMetrics(forTextStyle: .body).scaledValue(for: 100) / 100, 2) }

    var body: some View {
        let kind = ToolCalls.kind(name)
        KindIcon(symbol: Self.symbol(kind), color: Color(uiColor: Quiet.kindUI(kind)))
    }
}

/// An outline icon in the column a tool's icon has, growing with the words after it.
struct KindIcon: View {
    let symbol: String
    let color: Color
    var size: CGFloat = 13
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        let side = ToolIcon.side * min(scale, 2)
        Image(systemName: symbol)
            .symbolSize(size)
            .foregroundStyle(color)
            .frame(width: side, height: side)
            .accessibilityHidden(true)
    }
}

/// A run of tool calls in a reply, one compact line each.
struct ToolCallRun: View {
    let calls: [RenderedMarkdown.Block]

    var body: some View {
        VStack(alignment: .leading, spacing: ToolCallLine.gap) {
            ForEach(calls) { block in
                if case .tool(let name, let detail, let described) = block.kind {
                    ToolCallLine(name: name, detail: detail, described: described)
                }
            }
        }
    }
}

extension View {
    /// A block set apart in a chat: its ground, a hairline edge, and the corners every card has.
    func chatCard(_ ground: Color = Quiet.paper2, edge: Color = Quiet.rule) -> some View {
        let shape = RoundedRectangle(cornerRadius: Quiet.Metrics.cardRadius, style: .continuous)
        return background(ground, in: shape).clipShape(shape).overlay(shape.strokeBorder(edge, lineWidth: 1))
    }
}

struct ToolCallLine: View {
    /// Between one line and the next.
    static let gap: CGFloat = 6
    let name: String
    let detail: String?
    /// `detail` is the call's own description, in words.
    var described = false

    var body: some View {
        // What the tool does as its icon, its name in ink, what it was given in the code font,
        // or its description in the text font.
        HStack(alignment: .center, spacing: 8) {
            ToolIcon(name: name)
            (Text(name).foregroundColor(Quiet.ink)
                + Text(detail.map { "  \($0)" } ?? "")
                .font(described ? nil : .system(.footnote, design: .monospaced))
                .foregroundColor(Quiet.ink2))
                .secondFont()
                .lineLimit(1)
                .truncationMode(.tail)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(detail.map { "\(name): \($0)" } ?? name)
    }
}
