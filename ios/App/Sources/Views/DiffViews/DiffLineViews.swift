import SwiftUI
import UIKit
import VendettaKit

// MARK: Lines

/// What a line shows of the marks: inside the place picked, inside a draft, and the draft that starts there.
private struct LineMarks {
    var selected = false
    var marked = false
    var pin: Int?
    var pinID: String?

    @MainActor
    init(doc: DiffDocument, model: AppModel, hunk: String, index: Int?) {
        guard let index else { return }
        if let editing = doc.editing, editing.node == hunk { selected = editing.covers(index) }
        for (number, draft) in doc.drafts(model).enumerated() where draft.node == hunk {
            if draft.covers(index) { marked = true }
            if draft.line == index, pin == nil {
                pin = number + 1
                pinID = draft.id
            }
        }
    }
}

/// Whether a diff's long lines wrap; off, a hunk scrolls sideways.
private struct CodeWrapsKey: EnvironmentKey { static let defaultValue = true }
/// How wide a hunk that scrolls sideways shows; nil where its lines wrap.
private struct CodeRoomKey: EnvironmentKey { static let defaultValue: CGFloat? = nil }

extension EnvironmentValues {
    var codeWraps: Bool {
        get { self[CodeWrapsKey.self] }
        set { self[CodeWrapsKey.self] = newValue }
    }
    var codeRoom: CGFloat? {
        get { self[CodeRoomKey.self] }
        set { self[CodeRoomKey.self] = newValue }
    }
}

/// The switch over a diff: "Wrap lines", ticked while they do. Every diff on this device keeps it; one side by side always wraps.
struct WrapSwitch: View {
    static let key = "diffWraps"
    @AppStorage(WrapSwitch.key) private var wraps = true

    var body: some View {
        Button {
            Haptics.select()
            wraps.toggle()
        } label: {
            HStack(spacing: 6) {
                Image(systemName: wraps ? "checkmark.square.fill" : "square").symbolSize(14)
                Text("Wrap lines")
            }
            .font(.footnote)
            .foregroundStyle(Quiet.ink2)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // Drawn 36 tall, tapped 44.
        .padding(.vertical, -4)
        .accessibilityAddTraits(wraps ? .isSelected : [])
        .accessibilityIdentifier("diff-wrap")
    }
}

/// A hunk's lines, wrapped, or on one line each in a box that scrolls sideways. Only those near the
/// screen are built, however long the hunk.
struct HunkLines<Row: View>: View {
    @Environment(AppModel.self) private var model
    @AppStorage(WrapSwitch.key) private var wraps = true
    let doc: DiffDocument
    let hunk: String
    @ViewBuilder var row: (Int) -> Row
    @State private var room: CGFloat = 0
    private let scale = CodeScale()

    var body: some View {
        let count = doc.lines(hunk).count
        if wraps {
            LazyVStack(spacing: 0) { ForEach(0..<count, id: \.self, content: row) }
        } else {
            ScrollView(.horizontal) {
                // A lazy stack in a box that scrolls sideways builds every line: its parts watch the screen themselves.
                VStack(alignment: .leading, spacing: 0) {
                    let look = LineLook(scale: scale.value, rev: doc.page.rev, comments: doc.drafts(model).filter { $0.node == hunk })
                    ForEach(LinePart<EmptyView>.parts(count), id: \.self) { LinePart(lines: $0, look: look, row: row) }
                }
                // Every line's ground as wide as the longest: number, sign, then its words.
                .frame(width: max(room, (doc.width(hunk) + 72) * scale.value))
            }
            .environment(\.codeWraps, false)
            .environment(\.codeRoom, room > 0 ? room : nil)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { room = $0 }
        }
    }
}

/// What a hunk's lines are as tall as: the text's size, the page's revision and the comments under them.
struct LineLook: Equatable {
    var scale: CGFloat
    var rev: UInt64
    var comments: [PageMarkDraft] = []
}

/// Some lines of a hunk that scrolls sideways: built while near the screen, else the room they take.
struct LinePart<Row: View>: View {
    let lines: Range<Int>
    let look: LineLook
    @ViewBuilder var row: (Int) -> Row
    @State private var near = false
    /// Their height as built, with what stands under them.
    @State private var height: CGFloat?

    var body: some View {
        Group {
            if near || lines.lowerBound == 0 {
                VStack(alignment: .leading, spacing: 0) { ForEach(lines, id: \.self, content: row) }
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
            } else {
                Color.clear.frame(height: height ?? CGFloat(lines.count) * CodeLine.height * look.scale)
            }
        }
        // Built before what they show changed: measured again as they are built again.
        .onChange(of: look) { if !near { height = nil } }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: Bool.self) { proxy in
            let frame = proxy.frame(in: .global)
            // A screen's height more than what any phone shows, either way.
            return frame.maxY > -1000 && frame.minY < 2000
        } action: { near = $0 }
    }
}

extension LinePart where Row == EmptyView {
    /// A hunk's lines in parts of 40.
    static func parts(_ count: Int) -> [Range<Int>] {
        stride(from: 0, to: count, by: 40).map { $0..<min(count, $0 + 40) }
    }
}

/// How much larger code stands as the owner's text does: twice at most, where a line still holds some words.
struct CodeScale: DynamicProperty {
    @ScaledMetric(relativeTo: .footnote) private var scaled: CGFloat = 100

    var value: CGFloat { min(scaled / 100, 2) }
    var font: Font { .system(size: 12 * value, design: .monospaced) }
    /// The blanks a wrapped line starts with, at the standard size at most.
    var blanks: Font { .system(size: 12 * min(value, 1), design: .monospaced) }
    var numbers: Font { .system(size: 11 * value, design: .monospaced) }
    /// What stands between two lines.
    var between: CGFloat { CodeLine.between * value }
    /// The room a line's number takes.
    var gutter: CGFloat { 34 * value }
}

/// A comment's number in a diff: small, faint text, not a disc.
struct MarkNumber: View {
    let number: Int

    var body: some View {
        Text("\(number)").font(.caption.monospacedDigit()).foregroundStyle(Quiet.muted)
    }
}

/// A line's ground. Fill a `Rectangle` with it: a bare background takes the round corners of the card around it.
func lineTint(_ op: HunkLine.Op?) -> Color {
    switch op {
    case .added: return Quiet.diffAdd
    case .removed: return Quiet.diffRemove
    case .context: return .clear
    case nil: return Quiet.paper2.opacity(0.6)
    }
}

private func sign(_ op: HunkLine.Op) -> String {
    switch op {
    case .added: return "+"
    case .removed: return "−"
    case .context: return " "
    }
}

/// What a hunk's `@@` line says beyond its numbers: the function its lines are in. Its numbers are for VoiceOver.
struct HunkHead: View {
    let header: String
    /// Right under its file's head, whose rule is the only one.
    var first = false
    @Environment(\.dynamicTypeSize) private var typeSize
    private let scale = CodeScale()

    /// `@@ -10,5 +12,8 @@ fn send(` as its numbers and what follows them.
    static func parts(_ header: String) -> (numbers: String, place: String) {
        let parts = header.components(separatedBy: "@@")
        guard parts.count >= 3 else { return ("", header.trimmingCharacters(in: .whitespaces)) }
        return (
            parts[1].trimmingCharacters(in: .whitespaces),
            parts[2...].joined(separator: "@@").trimmingCharacters(in: .whitespaces)
        )
    }

    var body: some View {
        let (numbers, place) = Self.parts(header)
        Group {
            if place.isEmpty, first {
                Color.clear.frame(height: 1)
            } else if place.isEmpty {
                Hairline().padding(.vertical, 6)
            } else {
                Text(place)
                    .font(scale.font)
                    .foregroundStyle(Quiet.muted)
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.top, 8)
                    .padding(.bottom, 4)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(["Hunk", numbers, place].filter { !$0.isEmpty }.joined(separator: ", "))
    }
}

/// A line of code beside its indentation, which takes at most half of the row where the line wraps: what wraps goes on
/// under the first word, and a line that starts with a long one leaves no empty row above it, as it would in one text
/// with the blanks.
struct IndentedCode: View {
    /// The blanks it starts with, drawn as room alone.
    var indent: String
    var rest: String
    var wraps = true
    /// The blanks' font: the words' own, unless in large letters that would grow with them.
    var blanks: Font

    var body: some View {
        let words = Text(rest).lineLimit(wraps ? nil : 1).fixedSize(horizontal: !wraps, vertical: true)
        if indent.isEmpty {
            words
        } else {
            AfterIndent(share: wraps ? 0.5 : 1) {
                // Wrapped, they grow no further than the standard size: in large letters the words need the room.
                Text(indent).font(blanks).dynamicTypeSize(...(wraps ? DynamicTypeSize.large : .accessibility5)).hidden()
                words
            }
        }
    }

    /// Two views on one baseline: the first up to `share` of the width, the second in what that leaves.
    private struct AfterIndent: Layout {
        var share: CGFloat

        /// How far in the words start, and the width they are offered.
        private func room(_ proposal: ProposedViewSize, _ subviews: Subviews) -> (start: CGFloat, words: ProposedViewSize) {
            let own = subviews[0].sizeThatFits(.unspecified).width
            guard let width = proposal.width else { return (own, .unspecified) }
            let start = min(own, width * share)
            return (start, ProposedViewSize(width: width - start, height: nil))
        }

        func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
            let room = self.room(proposal, subviews)
            let words = subviews[1].sizeThatFits(room.words)
            return CGSize(width: room.start + words.width, height: words.height)
        }

        func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
            let room = self.room(proposal, subviews)
            subviews[0].place(at: bounds.origin, proposal: .unspecified)
            subviews[1].place(at: CGPoint(x: bounds.minX + room.start, y: bounds.minY), proposal: room.words)
        }

        func explicitAlignment(of guide: VerticalAlignment, in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGFloat? {
            bounds.minY + subviews[1].dimensions(in: room(proposal, subviews).words)[guide]
        }
    }
}

/// A line's code: its sign, then its words.
struct Code: View {
    var line: HunkLine?
    @Environment(\.codeWraps) private var wraps
    private let scale = CodeScale()

    /// The spaces a line starts with and the rest of it, a tab as the spaces up to the next fourth place.
    static func split(_ text: String) -> (indent: String, rest: String) {
        let blank = text.prefix { $0 == " " || $0 == "\t" }
        let indent = spaced(blank, from: 0)
        return (indent, spaced(text.dropFirst(blank.count), from: indent.count))
    }

    private static func spaced(_ text: Substring, from start: Int) -> String {
        guard text.utf8.contains(UInt8(ascii: "\t")) else { return String(text) }
        var spaced = "", place = start
        for letter in text {
            let wide = letter == "\t" ? 4 - place % 4 : 1
            spaced += letter == "\t" ? String(repeating: " ", count: wide) : String(letter)
            place += wide
        }
        return spaced
    }

    private static let font = UIFont.monospacedSystemFont(ofSize: 12, weight: .regular)
    private static let character = ("0" as NSString).size(withAttributes: [.font: font]).width

    /// How wide a line's words are drawn on one line at the standard text size: plain ones by their count, others measured, as a
    /// wide script takes more than one place.
    static func width(_ text: String) -> CGFloat {
        let (indent, rest) = split(text)
        let words = rest.utf8.allSatisfy { $0 < 0x80 }
            ? CGFloat(rest.utf8.count) * character : ceil((rest as NSString).size(withAttributes: [.font: font]).width)
        return CGFloat(indent.count) * character + words
    }

    var body: some View {
        let (indent, rest) = Self.split(line?.text ?? "")
        HStack(alignment: .firstTextBaseline, spacing: 0) {
            Text(line.map { sign($0.op) } ?? " ").foregroundStyle(line?.op == .added ? Quiet.add : line?.op == .removed ? Quiet.remove : Quiet.faint)
                .padding(.trailing, 5)
            IndentedCode(indent: indent, rest: rest, wraps: wraps, blanks: wraps ? scale.blanks : scale.font).foregroundStyle(Quiet.ink)
        }
        .font(scale.font)
        // Lines stand 21 points apart, wrapped or not.
        .lineSpacing(scale.between)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, scale.between / 2)
        .padding(.trailing, 8)
    }
}

/// How code stands in a diff at the standard text size: 12 points, a line every 21.
private enum CodeLine {
    static let height: CGFloat = 21
    static let between = height - UIFont.monospacedSystemFont(ofSize: 12, weight: .regular).lineHeight
}

/// A line's number, a button that marks it when its hunk takes marks.
private struct Gutter: View {
    @Environment(AppModel.self) private var model
    var doc: DiffDocument
    var hunk: String
    var line: HunkLine
    var number: Int?
    var marks: Bool
    private let scale = CodeScale()

    var body: some View {
        let state = LineMarks(doc: doc, model: model, hunk: hunk, index: line.index)
        let digits = Text(number.map(String.init) ?? "")
        .lineLimit(1)
        .frame(width: scale.gutter, alignment: .trailing)
        .font(scale.numbers)
        .foregroundStyle(state.selected ? Quiet.ink : Quiet.muted)
        .padding(.top, scale.between / 2 + 1)
        .padding(.trailing, 8)
        .overlay(alignment: .leading) {
            if let pin = state.pin { MarkNumber(number: pin).offset(x: -2) }
        }
        // The kit labels a line only when its hunk takes marks.
        if marks, let label = line.label {
            Button {
                doc.pick(hunk, line.index, model: model)
            } label: {
                digits.frame(maxHeight: .infinity, alignment: .top).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Mark \(label)\(state.pin.map { ", mark \($0)" } ?? "")")
            .accessibilityAddTraits(state.selected ? .isSelected : [])
            .accessibilityIdentifier("diff-line-\(hunk)-\(line.index)")
        } else {
            digits
        }
    }
}

/// What goes under a line: its threads, then the note being written when the place picked ends there.
private struct UnderLine: View {
    var doc: DiffDocument
    var hunk: String
    var indices: [Int]
    var marks: Bool
    @Environment(\.codeRoom) private var room

    var body: some View {
        let threads = doc.threads(hunk)
        let keys = indices.flatMap { threads[$0] ?? [] }
        let composing = marks && doc.editing.map { $0.node == hunk && $0.lastLine.map(indices.contains) == true } == true
        if !keys.isEmpty || composing {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(keys, id: \.self) { UiThread(key: $0, node: doc.node($0)) }
                if composing, let mark = UiMark(doc.page.nodes[hunk]) { NoteComposer(doc: doc, mark: mark) }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            // No wider than what shows, where the lines around it scroll sideways.
            .frame(width: room)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Quiet.paper, in: Rectangle())
        }
    }
}

struct UnifiedLine: View {
    @Environment(AppModel.self) private var model
    var doc: DiffDocument
    var hunk: String
    var index: Int
    var marks: Bool

    var body: some View {
        let lines = doc.lines(hunk)
        if lines.indices.contains(index) {
            let line = lines[index]
            let state = LineMarks(doc: doc, model: model, hunk: hunk, index: line.index)
            VStack(spacing: 0) {
                HStack(alignment: .top, spacing: 0) {
                    Gutter(doc: doc, hunk: hunk, line: line, number: line.op == .removed ? line.old : line.new, marks: marks)
                    Code(line: line)
                }
                .background(state.selected ? Quiet.ink.opacity(0.12) : state.marked ? Quiet.ask.opacity(0.16) : lineTint(line.op), in: Rectangle())
                UnderLine(doc: doc, hunk: hunk, indices: [line.index], marks: marks)
            }
        }
    }
}

/// A row of a hunk side by side: the old line, then the new.
struct SplitLine: View {
    @Environment(AppModel.self) private var model
    var doc: DiffDocument
    var hunk: String
    var index: Int
    var marks: Bool
    private let scale = CodeScale()

    var body: some View {
        let rows = doc.read(hunk).split
        if rows.indices.contains(index) {
            let row = rows[index]
            let shown = Array(Set([row.left?.index, row.right?.index].compactMap { $0 })).sorted()
            VStack(spacing: 0) {
                HStack(alignment: .top, spacing: 0) {
                    side(row.left, number: row.left?.old, gutter: true)
                    Rectangle().fill(Quiet.rule).frame(width: 1)
                    // A context line is marked from its left side alone.
                    side(row.right, number: row.right?.new, gutter: row.right != nil && row.right != row.left)
                }
                .fixedSize(horizontal: false, vertical: true)
                UnderLine(doc: doc, hunk: hunk, indices: shown, marks: marks)
            }
        }
    }

    private func side(_ line: HunkLine?, number: Int?, gutter: Bool) -> some View {
        let state = LineMarks(doc: doc, model: model, hunk: hunk, index: line?.index)
        return HStack(alignment: .top, spacing: 0) {
            if let line, gutter {
                Gutter(doc: doc, hunk: hunk, line: line, number: number, marks: marks)
            } else {
                Text(number.map(String.init) ?? "").font(scale.numbers).foregroundStyle(Quiet.muted)
                    .frame(width: scale.gutter, alignment: .trailing).padding(.trailing, 8).padding(.top, scale.between / 2 + 1)
            }
            Code(line: line)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(state.selected ? Quiet.ink.opacity(0.12) : state.marked ? Quiet.ask.opacity(0.16) : lineTint(line?.op), in: Rectangle())
    }
}

// MARK: Marks

/// Where a note is written: under the lines or the file it marks.
struct NoteComposer: View {
    @Environment(AppModel.self) private var model
    @Bindable var doc: DiffDocument
    var mark: UiMark
    @FocusState private var focused: Bool

    var body: some View {
        if let place = doc.editing {
            let drafts = doc.drafts(model)
            let number = place.id.flatMap { id in drafts.firstIndex { $0.id == id } }.map { $0 + 1 } ?? drafts.count + 1
            let ok = !doc.note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            HStack(alignment: .top, spacing: 10) {
                MarkNumber(number: number)
                VStack(alignment: .leading, spacing: 8) {
                    Text(doc.editingWhere ?? "The whole file")
                        .font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                    TextField("Note for the agent", text: $doc.note, axis: .vertical)
                        .lineLimit(1...6)
                        .secondFont()
                        .focused($focused)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 8)
                        // The room around the text writes too.
                        .contentShape(Rectangle())
                        .onTapGesture { focused = true }
                        .background(Quiet.paper3, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                        // Return adds the mark, as the button does; a note is one paragraph.
                        .submitLabel(.done)
                        .onChange(of: doc.note) { _, note in
                            guard note.contains("\n") else { return }
                            doc.note = note.replacingOccurrences(of: "\n", with: " ")
                            if !doc.note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { doc.save(model: model) }
                        }
                        .accessibilityIdentifier("page-note-field")
                    HStack(spacing: 12) {
                        if let id = place.id {
                            Button("Delete", role: .destructive) { doc.remove(id, model: model) }
                                .accessibilityIdentifier("page-note-delete")
                        }
                        Spacer(minLength: 0)
                        Button("Cancel") { doc.cancel() }
                            .accessibilityIdentifier("page-note-cancel")
                        Button(place.id == nil ? "Add mark" : "Save") { doc.save(model: model) }
                            .buttonStyle(ChatButtonStyle(primary: true, fills: false))
                            .disabled(!ok)
                            .accessibilityIdentifier("page-note-save")
                    }
                    .secondFont()
                }
            }
            .padding(10)
            .chatCard()
            .onAppear { focused = true }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("page-note")
            .id(UiDocumentView.noteBox)
        }
    }
}

/// The marks drafted on the page, numbered, with the words to send them with, over the page's foot.
struct MarksTray: View {
    @Environment(AppModel.self) private var model
    var doc: DiffDocument
    var scope: UiScope
    @State private var open = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let drafts = model.pageMarks(scope.plugin, scope.pageID)
        let problem = doc.problem(drafts.marks)
        let count = drafts.marks.count
        VStack(alignment: .leading, spacing: 10) {
            AdaptiveStack(spacing: 10) {
                Button {
                    Haptics.select()
                    withAnimation(.snappy) { open.toggle() }
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: open ? "chevron.down" : "chevron.up").font(.caption.weight(.semibold))
                        Text("Marks").font(Quiet.Fonts.section)
                        MarkNumber(number: count)
                    }
                    .foregroundStyle(Quiet.ink)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("page-marks-toggle")
                if !typeSize.isAccessibilitySize { Spacer(minLength: 0) }
                Button {
                    model.sendPageMarks(scope.plugin, scope.pageID, scope.page)
                } label: {
                    Label(count == 1 ? "Send 1 mark" : "Send \(count) marks", systemImage: "arrow.up")
                }
                .buttonStyle(ChatButtonStyle(primary: true, fills: false))
                .disabled(problem != nil)
                .accessibilityIdentifier("page-marks-send")
            }
            if open {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(drafts.marks.enumerated()), id: \.element.id) { number, draft in
                        HStack(alignment: .top, spacing: 10) {
                            Button {
                                doc.edit(draft.id, model: model)
                            } label: {
                                HStack(alignment: .top, spacing: 10) {
                                    MarkNumber(number: number + 1)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(doc.place(draft)).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                                            .lineLimit(typeSize.isAccessibilitySize ? nil : 1).truncationMode(.head)
                                        Text(draft.note.isEmpty ? "No note" : draft.note).secondFont()
                                            .foregroundStyle(draft.note.isEmpty ? Quiet.faint : Quiet.ink)
                                            .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                                    }
                                    Spacer(minLength: 0)
                                }
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            Button(role: .destructive) {
                                doc.remove(draft.id, model: model)
                            } label: {
                                Image(systemName: "trash").font(.footnote)
                            }
                            .accessibilityLabel("Delete mark \(number + 1)")
                        }
                        .padding(.vertical, 6)
                        .accessibilityIdentifier("page-mark-row-\(number + 1)")
                    }
                }
                TextField(
                    "Message (optional)",
                    text: Binding(
                        get: { model.pageMarks(scope.plugin, scope.pageID).text },
                        set: { text in
                            var held = model.pageMarks(scope.plugin, scope.pageID)
                            held.text = text
                            model.setPageMarks(scope.plugin, scope.pageID, held)
                        }),
                    axis: .vertical
                )
                .lineLimit(1...4)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("page-marks-text")
            }
            if let problem, count > 0 {
                Text(problem).font(Quiet.Fonts.meta).foregroundStyle(Quiet.alarmInk)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(Quiet.paper, in: Rectangle())
        .overlay(alignment: .top) { Hairline() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("page-marks-tray")
    }
}
