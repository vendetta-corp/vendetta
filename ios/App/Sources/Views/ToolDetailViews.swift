import SwiftUI
import VendettaKit

/// A shown response drawn in the order the agent made it: its text, its tool lines (the keyed
/// ones open to the call's input and output) and its edit cards, each where its line was.
struct MessageParts: View {
    let message: Message
    let parts: [WirePart]
    /// The message's text collapsed as plain text is (`MessageLook`): each long text part cuts the same
    /// way, and any Show more opens them all.
    var cut: Collapse? = nil
    var collapsed = false
    var toggle: (() -> Void)? = nil

    private enum Group: Identifiable {
        case text(Int, String)
        case tools(Int, [WirePart])
        case edits(Int, [WireLiveEdit])
        case run(Int, WireToolRun)

        var id: Int {
            switch self {
            case .text(let id, _), .tools(let id, _), .edits(let id, _), .run(let id, _): id
            }
        }
    }

    private var groups: [Group] {
        var groups: [Group] = []
        for (index, part) in parts.enumerated() {
            switch part.kind {
            case .text: groups.append(.text(index, part.text))
            case .tool, .thinking:
                if case .tools(let id, let run)? = groups.last {
                    groups[groups.count - 1] = .tools(id, run + [part])
                } else {
                    groups.append(.tools(index, [part]))
                }
            case .edit:
                guard let edit = part.edit else { continue }
                if case .edits(let id, let edits)? = groups.last {
                    groups[groups.count - 1] = .edits(id, edits + [edit])
                } else {
                    groups.append(.edits(index, [edit]))
                }
            case .run: if let run = part.run { groups.append(.run(index, run)) }
            }
        }
        return groups
    }

    var body: some View {
        VStack(alignment: .leading, spacing: ChatBubble.gap) {
            ForEach(groups) { drawn($0).fixedSize(horizontal: false, vertical: true) }
            if message.editsLink != nil, parts.contains(where: { $0.kind == .edit }) {
                LiveEditCards(edits: [], link: message.editsLink)
            }
        }
    }

    @ViewBuilder private func drawn(_ group: Group) -> some View {
        switch group {
        case .text(_, let text): MarkdownView(text: text, cut: cut, collapsed: collapsed, toggle: toggle)
        case .tools(_, let run): ToolPartRun(topic: message.topic, parts: run)
        case .edits(_, let edits): LiveEditCards(edits: edits, link: nil)
        case .run(let index, let run): ToolRunLine(topic: message.topic, run: run, slot: "run:\(message.id):\(index)")
        }
    }
}

/// Consecutive tool lines and thoughts, as `ToolCallRun` draws a run.
struct ToolPartRun: View {
    let topic: String?
    let parts: [WirePart]

    var body: some View {
        VStack(alignment: .leading, spacing: ToolCallLine.gap) {
            ForEach(Array(parts.enumerated()), id: \.offset) { at, part in
                if part.kind == .thinking {
                    ThoughtLine(text: part.text)
                } else if let key = part.key, case .tool(let name, let detail, let described)? = RenderedMarkdown.of(part.text).blocks.first?.kind {
                    ToolPartLine(topic: topic, key: key, name: name, detail: detail, described: described, first: at == 0, last: at == parts.count - 1)
                } else {
                    MarkdownView(text: part.text)
                }
            }
        }
    }
}

/// A thought among tool lines: thinking's mark, then its words.
struct ThoughtLine: View {
    let text: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            KindIcon(symbol: ToolIcon.thinking, color: Quiet.thinking)
            RichText(RenderedMarkdown.inline(text), font: TextFont(style: .subheadline), secondary: true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Thought: \(text)")
    }
}

/// One keyed tool line: tapping it opens the call's input and output under it.
struct ToolPartLine: View {
    @AppStorage(ChatViewMode.key) private var modeSetting = ChatViewMode.normal.rawValue
    @Environment(AppModel.self) private var model
    @Environment(\.chatScroll) private var scroll
    @Environment(\.chatRowID) private var rowID
    @State private var autoOpened = false
    let topic: String?
    let key: String
    let name: String
    let detail: String?
    let described: Bool
    /// No other line takes taps above or below it.
    var first = false
    var last = false
    /// Where the line stands in its row, and what followed it there as it was tapped.
    @State private var stands = Stands()
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    /// Read as something opens, never as the line draws.
    @MainActor private final class Stands {
        var place = CGRect.zero
        var rest: CGFloat = 0

        func line(in row: String?) -> RowLine? { row.map { RowLine(row: $0, place: place, rest: rest) } }
    }

    var body: some View {
        let id = ToolDetails.id(topic, key)
        let open = model.toolDetails.isOpen(id)
        VStack(alignment: .leading, spacing: 6) {
            Button { toggle(open: open) } label: {
                HStack(spacing: 6) {
                    ToolCallLine(name: name, detail: detail, described: described)
                    Image(systemName: "chevron.down")
                        .symbolSize(10, .semibold)
                        .foregroundStyle(Quiet.faint)
                        .rotationEffect(.degrees(open ? 180 : 0))
                }
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(CardSpace.name)) } action: { stands.place = $0 }
                // Up to halfway to the lines beside it.
                .tapArea(above: first ? 12 : ToolCallLine.gap / 2, below: open ? 6 : last ? 12 : ToolCallLine.gap / 2)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(detail.map { "\(name): \($0)" } ?? name)
            .accessibilityHint(open ? "Hides the details" : "Shows the details")
            .accessibilityIdentifier("tool-line-\(key)")
            .onChange(of: modeSetting, initial: true) { _, setting in
                // All shows every call opened; leaving it closes the ones it opened.
                if setting == ChatViewMode.all.rawValue {
                    if !model.toolDetails.isOpen(id) {
                        autoOpened = true
                        model.toggleToolDetail(topic: topic, key: key)
                    }
                } else if autoOpened {
                    autoOpened = false
                    if model.toolDetails.isOpen(id) { model.toggleToolDetail(topic: topic, key: key) }
                }
            }
            // The card grows as its answer comes: the row stays in view.
            .onChange(of: model.toolDetails.entry(id)) { _, _ in
                guard open, let rowID else { return }
                // One All opened moves no further than its row's top.
                scroll?.reveal(under: (autoOpened ? nil : stands.line(in: rowID)) ?? RowLine(row: rowID))
            }
            if open {
                ToolDetailCard(entry: model.toolDetails.entry(id) ?? .loading)
                    .padding(.leading, ToolIcon.side * min(scale, 2) + 8)
            }
        }
    }

    private func toggle(open: Bool) {
        Haptics.select()
        if !open { stands.rest = scroll?.rest(below: stands.place, in: rowID) ?? 0 }
        scroll?.holdPlace(under: stands.line(in: rowID))
        // The answer may come long after the tap held the chat's place.
        let arriving: @MainActor () -> Void = { [weak scroll, stands, rowID] in
            if let line = stands.line(in: rowID) { scroll?.arriving(under: line) }
        }
        withAnimation(.quietMotion) { model.toggleToolDetail(topic: topic, key: key, arriving: arriving) }
    }
}

/// A call's status, input and output, bounded as the worker sent them.
struct ToolDetailCard: View {
    let entry: ToolDetails.Entry

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            switch entry {
            case .loading:
                HStack(spacing: 6) {
                    ProgressView().controlSize(.mini)
                    Text("Loading").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                }
                .padding(8)
                .accessibilityIdentifier("tool-detail-loading")
            case .unavailable:
                Text("Details unavailable")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.faint)
                    .padding(8)
                    .accessibilityIdentifier("tool-detail-unavailable")
            case .loaded(let detail):
                loaded(detail)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .chatCard(Quiet.paper2)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("tool-detail")
    }

    @ViewBuilder private func loaded(_ detail: WireToolDetail) -> some View {
        HStack(spacing: 6) {
            switch detail.status {
            case .running:
                Spinner(color: Quiet.live, lineWidth: 1.5).frame(width: 11, height: 11)
                Text("Running").foregroundStyle(Quiet.ink2)
            case .ok:
                Image(systemName: "checkmark").symbolSize(10, .semibold).foregroundStyle(Quiet.live)
                Text("Done").foregroundStyle(Quiet.ink2)
            case .failed:
                Image(systemName: "xmark").symbolSize(10, .semibold).foregroundStyle(Quiet.alarm)
                Text("Failed").foregroundStyle(Quiet.alarmInk)
            }
            Spacer(minLength: 0)
        }
        .font(Quiet.Fonts.meta)
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .accessibilityIdentifier("tool-detail-status-\(detail.status.rawValue)")
        Rectangle().fill(Quiet.rule).frame(height: Quiet.Metrics.hairline)
        let given = !detail.input.isEmpty || detail.input_truncated == true
        if given { ToolInputBlock(fields: detail.input, cut: detail.input_truncated == true) }
        if let output = detail.output, !output.isEmpty {
            if given { Rectangle().fill(Quiet.rule).frame(height: Quiet.Metrics.hairline) }
            ToolOutputBlock(text: output, cut: detail.output_truncated == true)
        } else if detail.status == .running {
            if given { Rectangle().fill(Quiet.rule).frame(height: Quiet.Metrics.hairline) }
            Text("No output yet").font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint).padding(8)
        }
    }

}

/// A call's or a job's output, plain: its last lines where it is long.
struct ToolOutputBlock: View {
    let text: String
    let cut: Bool
    /// How tall it stands where it is long.
    var tall: CGFloat = 200
    /// It opens at its end, and stays there as it grows.
    var follows = false
    private let scale = CodeScale()

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Output").font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint)
            if cut {
                Text("Earlier output is not shown")
                    .font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint).accessibilityIdentifier("tool-detail-truncated-output")
            }
            let body = Text(text)
                .font(scale.font)
                .foregroundStyle(Quiet.ink)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            if text.split(separator: "\n", omittingEmptySubsequences: false).count > 14 {
                ScrollView { body }.frame(height: tall).defaultScrollAnchor(follows ? .bottom : .top)
            } else {
                body
            }
        }
        .padding(8)
        .accessibilityIdentifier("tool-detail-output")
    }
}

/// A call's input as labelled fields, in the order the server gives them: short values beside their
/// labels, long prose as Markdown, code and paths monospaced, objects and arrays indented.
struct ToolInputBlock: View {
    let fields: [WireToolField]
    let cut: Bool
    private let scale = CodeScale()

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Input").font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint)
            ForEach(Array(fields.enumerated()), id: \.offset) { _, field in
                row(field).padding(.leading, CGFloat(field.depth ?? 0) * 12)
            }
            if cut {
                Text("The rest of the input is not shown")
                    .font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint).accessibilityIdentifier("tool-detail-truncated-input")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(8)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("tool-detail-input")
    }

    @ViewBuilder private func row(_ field: WireToolField) -> some View {
        if field.short == true {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                if !field.label.isEmpty { label(field.label) }
                Text(field.text)
                    .font(field.style == .code ? scale.font : .footnote)
                    .foregroundStyle(Quiet.ink)
                    .textSelection(.enabled)
            }
        } else {
            VStack(alignment: .leading, spacing: 2) {
                if !field.label.isEmpty { label(field.label) }
                // An object or array: its parts follow.
                if !field.text.isEmpty { long(field) }
            }
        }
    }

    private func label(_ text: String) -> some View {
        Text(text).font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint)
    }

    /// A long value scrolls in a box of its own.
    @ViewBuilder private func long(_ field: WireToolField) -> some View {
        let tall = field.text.count > 900 || field.text.split(separator: "\n", omittingEmptySubsequences: false).count > 14
        let value = Group {
            if field.style == .prose {
                MarkdownView(text: field.text)
                    .textSelection(.enabled)
                    .environment(\.selectableText, true)
            } else {
                Text(field.text)
                    .font(scale.font)
                    .foregroundStyle(Quiet.ink)
                    .textSelection(.enabled)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        if tall {
            ScrollView { value }.frame(height: field.style == .prose ? 320 : 200)
        } else {
            value
        }
    }
}

/// The work between two replies as one line: "Worked 9m", each kind's icon with its count, then the
/// lines added and removed. A tap opens the calls and thoughts under it.
struct ToolRunLine: View {
    @Environment(AppModel.self) private var model
    @Environment(\.chatScroll) private var scroll
    @Environment(\.chatRowID) private var rowID
    let topic: String?
    let run: WireToolRun
    /// Where the run sits: its message and part, which hold while it grows.
    let slot: String

    private var id: String { ToolDetails.id(topic, slot) }

    var body: some View {
        let open = model.toolDetails.isOpen(id)
        VStack(alignment: .leading, spacing: 6) {
            Button {
                Haptics.select()
                scroll?.holdPlace(in: rowID)
                withAnimation(.quietMotion) { _ = model.toolDetails.toggle(id) }
            } label: {
                HStack(spacing: 6) {
                    LineChevron(open: open)
                    // One line where it fits; a run of every kind puts its counts under its words.
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 12) { words; counts; lines }
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: 12) { words; lines }
                            HStack(spacing: 12) { counts }
                        }
                    }
                }
                .font(.footnote)
                .monospacedDigit()
                .frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
                .tapArea(above: 6, below: 6)
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(run.spoken)
            .accessibilityAddTraits(.isButton)
            .accessibilityHint(open ? "Folds the calls" : "Shows the calls")
            .accessibilityIdentifier("tool-run-\(run.parts.first?.key ?? "0")")
            if open { ToolPartRun(topic: topic, parts: run.parts).padding(.bottom, 4) }
        }
    }

    private var words: some View {
        Text(run.label).foregroundStyle(Quiet.ink2).fixedSize()
    }

    private var counts: some View {
        ForEach(run.work, id: \.kind) { work in
            HStack(spacing: 4) {
                Image(systemName: ToolIcon.symbol(work.kind)).symbolSize(13)
                    .foregroundStyle(Color(uiColor: Quiet.kindUI(work.kind)))
                Text("\(work.count)").foregroundStyle(Quiet.ink2)
            }
            .fixedSize()
        }
    }

    @ViewBuilder private var lines: some View {
        if run.added > 0 || run.removed > 0 { LinesChanged(added: run.added, removed: run.removed) }
    }
}

/// Lines added in green and removed in red.
struct LinesChanged: View {
    let added: UInt32
    let removed: UInt32
    /// The digits each count is as wide as, so a list's counts stand in columns.
    var digits = Digits()
    /// One above the other, for a place narrower than both in the largest letters.
    var stacked = false

    /// The most digits a list's counts have.
    struct Digits {
        var added = 0
        var removed = 0

        init() {}

        init(_ counts: [(added: Int, removed: Int)]) {
            added = counts.map { String(max(0, $0.added)).count }.max() ?? 0
            removed = counts.map { String(max(0, $0.removed)).count }.max() ?? 0
        }
    }

    /// Filled in front with spaces as wide as a digit.
    private static func count(_ sign: String, _ value: UInt32, _ digits: Int) -> String {
        let number = String(value)
        return String(repeating: "\u{2007}", count: max(0, digits - number.count)) + sign + number
    }

    var body: some View {
        let layout = stacked ? AnyLayout(VStackLayout(alignment: .trailing, spacing: 0)) : AnyLayout(HStackLayout(spacing: 5))
        layout {
            Text(Self.count("+", added, digits.added)).foregroundStyle(Quiet.add)
            Text(Self.count("−", removed, digits.removed)).foregroundStyle(Quiet.remove)
        }
        .monospacedDigit()
        .fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Self.spoken(added: Int(added), removed: Int(removed)))
    }

    static func spoken(added: Int, removed: Int) -> String { "\(added) added, \(removed) removed" }
}

/// A manager's routine team updates folded into one line, "3 routine team updates", styled
/// as a tool run's; a tap shows the messages as the chat draws them, and again folds them.
struct RoutineRunRow: View {
    @Environment(AppModel.self) private var model
    let run: RoutineRun
    let open: Bool
    let readOnly: Bool
    let toggle: () -> Void
    let reading: (Message) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button {
                toggle()
            } label: {
                HStack(spacing: 6) {
                    LineChevron(open: open)
                    Text(run.title).font(.footnote).foregroundStyle(Quiet.ink2)
                }
                .frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
                .tapArea(above: 6, below: 6)
            }
            .buttonStyle(.plain)
            .accessibilityHint(open ? "Folds the updates" : "Shows the updates")
            .accessibilityIdentifier("routine-run-\(run.id)")
            if open { messages }
        }
        .padding(.top, 8)
    }

    @ViewBuilder private var messages: some View {
        VStack(spacing: 2) {
            ForEach(run.messages, id: \.id) { message in
                if let look = run.looks[message.id] {
                    MessageRow(
                        message: message, look: look, latest: false, running: false,
                        reply: { _ in }, open: reading, toggle: {}, thread: nil,
                        collapsed: false, shared: nil, readOnly: readOnly, speaking: false)
                }
            }
        }
    }
}
