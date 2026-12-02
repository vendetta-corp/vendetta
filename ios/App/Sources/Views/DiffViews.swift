import VendettaKit
import SwiftUI
import UIKit

// Plugin page elements for code changes (docs/dev/plugin-ui-diffs.md), drawn
// as a document that scrolls: the views' segmented control, a file tree, files
// under headers that stay at the top while their lines pass, hunks unified on
// a phone and side by side where there is room, and threads under their lines.
// The document is one lazy stack down to each line, so a long diff draws only
// what nears the screen, and a lazy file asks for its hunks when it opens
// there. Nodes with `mark` take the owner's marks: drafts stay on this device
// per page until sent to the page's chat as `page_marks`.

/// A place being marked: a node, and a line or range of its lines; `id` is the draft's when one is edited.
struct MarkPlace: Equatable {
    var node: String
    var line: Int?
    var endLine: Int?
    var id: String?

    func covers(_ index: Int) -> Bool {
        guard let line else { return false }
        return index >= line && index <= (endLine ?? line)
    }

    var lastLine: Int? { line.map { endLine ?? $0 } }
}

/// What the document keeps while it shows: files opened or closed here, the
/// place being marked and its note, lazy files' loads, and each hunk's lines
/// read once per revision of the page.
@MainActor
@Observable
final class DiffDocument {
    enum Load: Equatable { case loading, failed }

    let plugin: String
    let pageID: String
    var page: UiPage
    var toggled: [String: Bool] = [:]
    var editing: MarkPlace?
    var note = ""
    var loads: [String: Load] = [:]

    @ObservationIgnored private var cacheRev: UInt64?
    @ObservationIgnored private var lineCache: [String: [HunkLine]] = [:]
    @ObservationIgnored private var threadCache: [String: [Int: [String]]] = [:]

    init(plugin: String, pageID: String, page: UiPage) {
        self.plugin = plugin
        self.pageID = pageID
        self.page = page
    }

    func node(_ key: String) -> JSON { page.nodes[key] ?? .null }

    private func fresh() {
        guard cacheRev != page.rev else { return }
        cacheRev = page.rev
        lineCache = [:]
        threadCache = [:]
    }

    // MARK: Files

    func isOpen(_ key: String) -> Bool { toggled[key] ?? (node(key)["collapsed"] != true) }

    func toggle(_ key: String) {
        Haptics.select()
        toggled[key] = !isOpen(key)
    }

    /// A file's hunks and threads, as they draw: hunks in order, a part without
    /// starts numbered on from the one before.
    func hunks(of file: String) -> [String] {
        page.keys(node(file)).filter { node($0)["kind"] == "diff_hunk" }
    }

    func lines(_ hunk: String) -> [HunkLine] {
        fresh()
        if let held = lineCache[hunk] { return held }
        // Numbered in the file's order, so a part that continues a hunk goes on from it.
        if let file = page.file(of: hunk) {
            var from: HunkStart?
            for key in hunks(of: file) {
                let read = DiffHunk.lines(node(key), from: from)
                lineCache[key] = read.lines
                from = read.next
            }
        }
        if lineCache[hunk] == nil { lineCache[hunk] = DiffHunk.lines(node(hunk)).lines }
        return lineCache[hunk] ?? []
    }

    /// A hunk's threads by the line they sit under.
    func threads(_ hunk: String) -> [Int: [String]] {
        fresh()
        if let held = threadCache[hunk] { return held }
        var at: [Int: [String]] = [:]
        if let file = page.file(of: hunk) {
            for key in page.keys(node(file)) where node(key)["kind"] == "thread" {
                let anchor = node(key)["anchor"]
                if anchor["node"].string == hunk, let line = anchor["line"].int { at[line, default: []].append(key) }
            }
        }
        threadCache[hunk] = at
        return at
    }

    /// A file's threads drawn under its header: on the file, or on a line not shown.
    func looseThreads(_ file: String) -> [String] {
        let hunks = Set(hunks(of: file))
        return page.keys(node(file)).filter { key in
            let thread = node(key)
            guard thread["kind"] == "thread" else { return false }
            guard let anchor = thread["anchor"]["node"].string, hunks.contains(anchor), thread["anchor"]["line"].int != nil
            else { return true }
            return false
        }
    }

    /// A lazy file without its hunks yet.
    func waiting(_ file: String) -> Bool { node(file)["lazy"] == true && hunks(of: file).isEmpty }

    /// Asks the plugin for a lazy file's hunks, through its first action; they come by patch.
    func load(_ file: String, model: AppModel) {
        guard waiting(file), loads[file] == nil, UiNodeAction.of(node(file)).contains(where: { $0.item == 0 }) else { return }
        loads[file] = .loading
        Task {
            let ok = await model.uiAction(plugin, node: file, page: pageID, item: 0)
            if !ok { loads[file] = .failed }
        }
    }

    // MARK: Marks

    func drafts(_ model: AppModel) -> [PageMarkDraft] { model.pageMarks(plugin, pageID).marks }

    private func setDrafts(_ model: AppModel, _ marks: [PageMarkDraft]) {
        var held = model.pageMarks(plugin, pageID)
        held.marks = marks
        model.setPageMarks(plugin, pageID, held)
    }

    /// A tap on a line's number: a new place, the range from the line picked
    /// before in the same node, or the draft that starts there.
    func pick(_ hunk: String, _ line: Int, model: AppModel) {
        Haptics.select()
        if let editing, editing.id == nil, editing.node == hunk, let first = editing.line {
            if editing.lastLine == line && editing.endLine == nil {
                // The same line again: back to nothing picked.
                self.editing = nil
                return
            }
            let range = PageMarks.range(from: first, to: line)
            self.editing = MarkPlace(node: hunk, line: range.line, endLine: range.endLine)
            return
        }
        if let draft = drafts(model).first(where: { $0.node == hunk && $0.line == line }) {
            edit(draft.id, model: model)
            return
        }
        note = ""
        editing = MarkPlace(node: hunk, line: line)
    }

    func markNode(_ key: String) {
        Haptics.select()
        note = ""
        editing = MarkPlace(node: key)
    }

    func edit(_ id: String, model: AppModel) {
        guard let draft = drafts(model).first(where: { $0.id == id }) else { return }
        note = draft.note
        editing = MarkPlace(node: draft.node, line: draft.line, endLine: draft.endLine, id: id)
    }

    func save(model: AppModel) {
        guard let editing else { return }
        let text = String(note.trimmingCharacters(in: .whitespacesAndNewlines).prefix(PageMarks.noteMost))
        guard !text.isEmpty else { return }
        var marks = drafts(model)
        if let id = editing.id, let at = marks.firstIndex(where: { $0.id == id }) {
            marks[at].note = text
        } else {
            marks.append(PageMarkDraft(node: editing.node, line: editing.line, endLine: editing.endLine, note: text))
        }
        setDrafts(model, marks)
        Haptics.select()
        self.editing = nil
        note = ""
    }

    func cancel() {
        editing = nil
        note = ""
    }

    func remove(_ id: String, model: AppModel) {
        setDrafts(model, drafts(model).filter { $0.id != id })
        if editing?.id == id { cancel() }
    }

    /// Drafts whose node left the page can't be sent: they go, with a word.
    func dropGone(model: AppModel) {
        let marks = drafts(model)
        let kept = marks.filter { UiMark(page.nodes[$0.node]) != nil }
        guard kept.count != marks.count else { return }
        setDrafts(model, kept)
        model.toast = AppModel.Toast(text: marks.count - kept.count == 1 ? "A mark's place left the page." : "Some marks' places left the page.")
    }

    /// A draft's place in words: its file and lines.
    func place(_ draft: PageMarkDraft) -> String {
        let mark = UiMark(page.nodes[draft.node])
        let path = page.file(of: draft.node).flatMap { node($0)["path"].string }
        return [path ?? mark?.item ?? draft.node, mark?.place(line: draft.line, endLine: draft.endLine) ?? "Whole file"]
            .joined(separator: " · ")
    }
}

/// One thing the document draws in its lazy stack.
private enum DocBlock: Identifiable, Hashable {
    case node(String)
    case title(String, String)
    /// A section's title line with its subtitle, dot, and gauges.
    case head(String)
    case file(String)
    case lead(String)

    var id: String {
        switch self {
        case .node(let key), .file(let key): return key
        case .title(let key, _): return "title:\(key)"
        case .head(let key): return "head:\(key)"
        case .lead(let key): return "lead:\(key)"
        }
    }
}

/// A row under a file's header.
private enum FileRow: Identifiable, Hashable {
    case thread(String)
    case fileNote
    case hunkHead(String)
    case line(String, Int)
    case pair(String, Int)
    case loading
    case failed
    case empty
    case node(String)
    case actions

    var id: String {
        switch self {
        case .thread(let key): return "t|\(key)"
        case .fileNote: return "note"
        case .hunkHead(let key): return "h|\(key)"
        case .line(let key, let index): return "l|\(key)|\(index)"
        case .pair(let key, let index): return "p|\(key)|\(index)"
        case .loading: return "loading"
        case .failed: return "failed"
        case .empty: return "empty"
        case .node(let key): return "n|\(key)"
        case .actions: return "actions"
        }
    }
}

/// A page of code changes, as a document that scrolls.
struct UiDocumentView: View {
    @Environment(AppModel.self) private var model
    var scope: UiScope
    /// Side by side: the screen is wide enough.
    var split: Bool
    @State private var doc: DiffDocument

    static let noteBox = "page-note-box"

    init(scope: UiScope, split: Bool) {
        self.scope = scope
        self.split = split
        _doc = State(initialValue: DiffDocument(plugin: scope.plugin, pageID: scope.pageID, page: scope.page))
    }

    /// The side margin: a settings page's (one a `settings` contribution
    /// opens) the app's own, as Settings and the page's header use; any other
    /// page's, such as a diff's or a forge's, narrower.
    private var gutter: CGFloat {
        let settings = model.uiContributions.contains { entry in
            guard entry.slot == "settings", entry.plugin == scope.plugin, case .page(let page) = entry.on else { return false }
            return page == scope.pageID
        }
        return settings ? Quiet.Metrics.gutter : 16
    }

    var body: some View {
        let blocks = Self.blocks(scope, wide: scope.wide)
        let gutter = self.gutter
        let marks = PageMarks.takes(scope.page)
        let drafts = model.pageMarks(scope.plugin, scope.pageID)
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0, pinnedViews: [.sectionHeaders]) {
                    ForEach(blocks) { block in
                        switch block {
                        case .file(let key):
                            DiffFileSection(key: key, doc: doc, split: split, marks: marks)
                        case .title(_, let text):
                            Text(text).font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                                .padding(.horizontal, gutter).padding(.top, 20).padding(.bottom, 8)
                        case .head(let key):
                            VStack(spacing: 0) {
                                UiSectionHead(
                                    node: scope.node(key), scope: scope, dotColumn: scope.dotColumn(key), chevronColumn: scope.chevronColumn(key))
                                    .accessibilityElement(children: .combine)
                                    .accessibilityAddTraits(.isHeader)
                                    .accessibilityIdentifier("ui-section-\(scope.node(key)["title"].string ?? "")")
                                Hairline()
                            }
                            .padding(.horizontal, gutter).padding(.top, 8).padding(.bottom, 4)
                        case .lead(let key):
                            PhoneHeader(
                                data: scope.page, header: scope.node(key), plugin: scope.plugin, page: scope.pageID,
                                query: Binding(
                                    get: { scope.filter.query },
                                    set: { query in
                                        var filter = scope.filter
                                        filter.query = query
                                        scope.setFilter(filter)
                                    })
                            )
                            .padding(.bottom, 12)
                        case .node(let key):
                            DocNode(key: key, scope: scope, doc: doc, gutter: gutter) { file in
                                doc.toggled[file] = true
                                withAnimation(.snappy) { proxy.scrollTo(file, anchor: .top) }
                            }
                        }
                    }
                }
                .padding(.bottom, 24)
            }
            .scrollDismissesKeyboard(.interactively)
            // The note box, with its buttons, above the keyboard once it shows.
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { _ in
                guard doc.editing != nil else { return }
                withAnimation(.snappy) { proxy.scrollTo(Self.noteBox, anchor: .bottom) }
            }
        }
        .safeAreaInset(edge: .bottom) {
            if marks, !drafts.marks.isEmpty {
                MarksTray(doc: doc, scope: scope)
            }
        }
        // A new revision, or the page sent again whole.
        .onChange(of: "\(scope.page.rev)/\(scope.page.nodes.count)") {
            doc.page = scope.page
            // A lazy file whose hunks came, or that failed and was asked again, loads no more.
            for key in doc.loads.keys where !doc.waiting(key) { doc.loads[key] = nil }
            doc.dropGone(model: model)
        }
        .onAppear {
            model.loadPageMarks(scope.plugin, scope.pageID)
            doc.dropGone(model: model)
        }
    }

    /// What the document draws, in order: the root's children, with column
    /// stacks and sections opened out, so each file is a section of its own.
    fileprivate static func blocks(_ scope: UiScope, wide: Bool) -> [DocBlock] {
        var out: [DocBlock] = []
        var seen: Set<String> = []
        func walk(_ key: String) {
            guard seen.insert(key).inserted else { return }
            let node = scope.node(key)
            switch node["kind"].string {
            case "header", "usage":
                // The header sits in the navigation bar; a phone's has no room for its subtitle and buttons: they lead the page.
                if node["kind"] == "header", !wide { out.append(.lead(key)) }
            case "diff_file":
                out.append(.file(key))
            case "stack" where node["axis"] != "row" && node["style"] != "strip":
                for child in scope.shown(node) { walk(child) }
            case "stack" where node["style"] == "media":
                // A page's preview beside its words (above them on a phone): one block.
                out.append(.node(key))
            case "section" where !scope.draws(key):
                // Nothing left to draw once filtered: not even its title.
                break
            case "section" where node["collapsed"] == true && node["title"].string != nil:
                // Closed until opened: one block, which keeps its own open state.
                out.append(.node(key))
            case "section":
                if let title = node["title"].string { out.append(UiSectionHead.rich(node) ? .head(key) : .title(key, title)) }
                for child in scope.shown(node) { walk(child) }
            default:
                out.append(.node(key))
            }
        }
        walk(scope.page.root)
        return out
    }
}

/// A node of the document that is not a file: the views' control, a tree, a
/// notice, or any other the page draws as it would elsewhere.
private struct DocNode: View {
    var key: String
    var scope: UiScope
    var doc: DiffDocument
    var gutter: CGFloat = 16
    var go: (String) -> Void

    var body: some View {
        let node = scope.node(key)
        Group {
            switch node["kind"].string {
            case "segmented": UiSegmented(node: node, scope: scope).padding(.top, 12)
            case "picker": UiPicker(node: node, scope: scope).padding(.horizontal, gutter).padding(.top, 12)
            case "file_tree": UiFileTree(node: node, scope: scope, go: go).padding(.top, 12)
            case "notice": DocNotice(node: node, scope: scope, gutter: gutter).padding(.top, 12)
            case "thread": UiThread(key: key, node: node).padding(.top, 8)
            case "list" where node["style"] == "notices": DocNotices(node: node, scope: scope, gutter: gutter)
            // A grid of figures keeps the page's margin; one of rows draws its own.
            case "list", "sections", "grid":
                UiNodeView(key: key, scope: scope).padding(.horizontal, node["kind"] == "list" || figures(node, scope) ? gutter : 0)
            case "section": UiNodeView(key: key, scope: scope).padding(.horizontal, gutter)
            case "stack" where node["style"] == "media": UiNodeView(key: key, scope: scope).padding(.horizontal, gutter).padding(.top, 12)
            case "row": UiNodeView(key: key, scope: scope).padding(.horizontal, gutter).padding(.top, 8)
            case "button": UiNodeView(key: key, scope: scope).padding(.horizontal, gutter).padding(.top, 12)
            default: UiNodeView(key: key, scope: scope).padding(.horizontal, gutter).padding(.top, 8)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A grid whose cells are all figures: meters and sparklines.
private func figures(_ node: JSON, _ scope: UiScope) -> Bool {
    let cells = scope.page.keys(node)
    return node["kind"] == "grid" && !cells.isEmpty && cells.allSatisfy { ["meter", "sparkline"].contains(scope.node($0)["kind"].string ?? "") }
}

/// A document's notices, such as a host's warnings: one line each, its kicker
/// in its tone, beside a rule of the first's tone; nothing when there are none.
private struct DocNotices: View {
    @Environment(AppModel.self) private var model
    var node: JSON
    var scope: UiScope
    var gutter: CGFloat

    var body: some View {
        let keys = scope.shown(node).filter { scope.node($0)["kind"] == "notice" }
        if !keys.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                ForEach(keys, id: \.self) { key in
                    let notice = scope.node(key)
                    let line = HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(notice["kicker"].string ?? "").font(Quiet.Fonts.meta.weight(.semibold))
                            .foregroundStyle(UiTone.color(notice["tone"].string) ?? Quiet.ask)
                        Text(notice["text"].string ?? "").font(Quiet.Fonts.meta).monospacedDigit().foregroundStyle(Quiet.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }
                    if let on = UiOn(notice["on"]) {
                        Button {
                            Haptics.select()
                            model.follow(on, plugin: scope.plugin)
                        } label: {
                            line.contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    } else {
                        line.accessibilityElement(children: .combine)
                    }
                }
            }
            .padding(.vertical, 2)
            .padding(.leading, 10)
            .overlay(alignment: .leading) {
                Rectangle().fill(UiTone.color(scope.node(keys[0])["tone"].string) ?? Quiet.ask).frame(width: 2)
            }
            .padding(.horizontal, gutter)
            .padding(.top, 4)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("ui-notices")
        }
    }
}

/// A notice as a document draws it: its kicker in its tone, its words wrapped under it.
private struct DocNotice: View {
    @Environment(AppModel.self) private var model
    var node: JSON
    var scope: UiScope
    var gutter: CGFloat = 16

    var body: some View {
        let tone = UiTone.color(node["tone"].string) ?? Quiet.ask
        let content = VStack(alignment: .leading, spacing: 3) {
            Text(node["kicker"].string ?? "").font(Quiet.Fonts.meta.weight(.semibold)).foregroundStyle(tone)
            Text(node["text"].string ?? "").font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.leading, 10)
        .overlay(alignment: .leading) { Rectangle().fill(tone).frame(width: 2) }
        .padding(.horizontal, gutter)
        if let on = UiOn(node["on"]) {
            Button {
                Haptics.select()
                model.follow(on, plugin: scope.plugin)
            } label: {
                content.contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        } else {
            content
        }
    }
}

// MARK: The picker

/// A `picker` node: the selected option as a full-width button showing what
/// is read; tapped, a sheet of every option as a whole row. Picking another
/// opens its page in this one's place, as the views' control does.
struct UiPicker: View {
    @Environment(AppModel.self) private var model
    var node: JSON
    var scope: UiScope
    @State private var open = false

    var body: some View {
        let options = UiPickOption.options(node)
        let label = node["label"].string ?? "Choose"
        if let selected = options.first(where: \.selected) ?? options.first {
            Button {
                Haptics.select()
                open = true
            } label: {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(selected.label).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                            .fixedSize(horizontal: false, vertical: true)
                        if !selected.spans.isEmpty { UiSpanLine(spans: selected.spans, now: scope.now) }
                    }
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.up.chevron.down").font(.footnote.weight(.semibold)).foregroundStyle(Quiet.muted)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .frame(minHeight: 52)
                .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(label), \(selected.label)")
            .accessibilityHint("Shows every \(label.lowercased())")
            .accessibilityIdentifier("ui-picker")
            .sheet(isPresented: $open) {
                PickerSheet(label: label, options: options, now: scope.now) { option in
                    open = false
                    guard let on = option.on else { return }
                    Haptics.select()
                    model.replace(on, plugin: scope.plugin)
                }
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
            }
        }
    }
}

/// Every option of a picker as a row of the system's list, the one shown checked.
private struct PickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    var label: String
    var options: [UiPickOption]
    var now: Date
    var pick: (UiPickOption) -> Void

    var body: some View {
        NavigationStack {
            List(options) { option in
                Button {
                    option.selected ? dismiss() : pick(option)
                } label: {
                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(option.label).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                            if !option.spans.isEmpty { UiSpanLine(spans: option.spans, now: now) }
                        }
                        Spacer(minLength: 0)
                        if option.selected {
                            Image(systemName: "checkmark").font(.body.weight(.semibold)).foregroundStyle(Color.app)
                                .accessibilityLabel("Showing")
                        }
                    }
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("ui-pick-\(option.item)")
            }
            .listStyle(.plain)
            .navigationTitle(label)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
        .accessibilityIdentifier("ui-picker-sheet")
    }
}

// MARK: The views' control

/// A `segmented` node: the system's segmented control; picking another view opens its page in this one's place.
struct UiSegmented: View {
    @Environment(AppModel.self) private var model
    var node: JSON
    var scope: UiScope

    var body: some View {
        let options = UiSegment.options(node)
        let selected = options.first(where: \.selected)?.item ?? -1
        Picker(
            node["label"].string ?? "Views",
            selection: Binding(
                get: { selected },
                set: { item in
                    guard let option = options.first(where: { $0.item == item }), let on = option.on else { return }
                    Haptics.select()
                    model.replace(on, plugin: scope.plugin)
                })
        ) {
            ForEach(options) { option in
                Text(option.title(narrow: !scope.wide)).tag(option.item)
            }
        }
        .pickerStyle(.segmented)
        // Each segment's place, named for tests to touch: the system's segments carry no identifiers.
        .overlay {
            HStack(spacing: 0) {
                ForEach(options) { option in
                    Color.white.opacity(0.001).accessibilityIdentifier("ui-segment-\(option.item)")
                }
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
        .padding(.horizontal, 16)
        .accessibilityIdentifier("diff-views")
    }
}

// MARK: The file tree

private enum FileStatus {
    static func letter(_ status: String?) -> (String, Color, String) {
        switch status {
        case "added": return ("A", Quiet.live, "added")
        case "deleted": return ("D", Quiet.alarm, "deleted")
        case "renamed": return ("R", Quiet.ready, "renamed")
        case "binary": return ("B", Quiet.muted, "binary")
        case "staged": return ("S", Quiet.live, "staged")
        case "unstaged": return ("U", Quiet.ask, "unstaged")
        case "untracked": return ("?", Quiet.ready, "untracked")
        default: return ("M", Quiet.ask, "modified")
        }
    }
}

private struct Stats: View {
    var add: Int
    var del: Int

    var body: some View {
        HStack(spacing: 4) {
            Text("+\(add)").foregroundStyle(Quiet.live)
            Text("−\(del)").foregroundStyle(Quiet.alarm)
        }
        .font(Quiet.Fonts.time)
        .monospacedDigit()
        .lineLimit(1)
        .fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(add) added, \(del) removed")
    }
}

/// A `file_tree`: folders folded to their common path, then their files; a tap scrolls to a file.
struct UiFileTree: View {
    var node: JSON
    var scope: UiScope
    var go: (String) -> Void
    @State private var folded: Set<String> = []

    /// A tree this long scrolls in a box of its own, so the diffs stay near.
    static let long = 40

    var body: some View {
        let rows = FileTree.rows(FileTree.files(scope.page, node))
        let shown = rows.filter { row in !folded.contains { row.key != $0 && row.key.hasPrefix($0) } }
        let list = LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(shown) { row in treeRow(row) }
        }
        VStack(alignment: .leading, spacing: 0) {
            Text(node["label"].string ?? "Files").font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                .padding(.bottom, 4)
            if rows.count > Self.long {
                ScrollView { list }.frame(height: 320)
            } else {
                list
            }
        }
        .padding(.horizontal, 16)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("diff-tree")
    }

    @ViewBuilder
    private func treeRow(_ row: FileTreeRow) -> some View {
        if let file = row.file {
            let (letter, tone, word) = FileStatus.letter(file.status)
            Button {
                Haptics.select()
                if let key = file.node { go(key) }
            } label: {
                HStack(spacing: 8) {
                    Text(letter).font(Quiet.Fonts.count).foregroundStyle(tone).frame(width: 14)
                        .accessibilityLabel(word)
                    Text(row.name).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 8)
                    Stats(add: file.add, del: file.del)
                }
                .padding(.leading, CGFloat(row.depth) * 14)
                .frame(minHeight: 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(file.node == nil)
            .accessibilityIdentifier("diff-tree-file-\(file.path)")
        } else {
            let closed = folded.contains(row.key)
            Button {
                Haptics.select()
                if closed { folded.remove(row.key) } else { folded.insert(row.key) }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: closed ? "chevron.right" : "chevron.down").font(.caption2.weight(.semibold))
                        .foregroundStyle(Quiet.faint).frame(width: 14)
                    Image(systemName: "folder").font(.caption).foregroundStyle(Quiet.muted)
                    Text(row.name).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink2).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 0)
                }
                .padding(.leading, CGFloat(row.depth) * 14)
                .frame(minHeight: 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(closed ? "Unfold" : "Fold") \(row.name)")
            .accessibilityIdentifier("diff-tree-folder-\(row.key)")
        }
    }
}

// MARK: Files

private let reasons = ["lockfile": "Lockfile", "generated": "Generated", "large": "Large", "binary": "Binary"]

/// One file: its header, which stays at the top while its lines pass, and its rows.
private struct DiffFileSection: View {
    @Environment(AppModel.self) private var model
    var key: String
    var doc: DiffDocument
    var split: Bool
    var marks: Bool

    var body: some View {
        Section {
            ForEach(rows) { row in
                rowView(row)
            }
        } header: {
            DiffFileHeader(key: key, doc: doc, marks: marks)
        }
    }

    private var rows: [FileRow] {
        let node = doc.node(key)
        var rows: [FileRow] = doc.looseThreads(key).map(FileRow.thread)
        if marks, let editing = doc.editing, editing.node == key, editing.line == nil { rows.append(.fileNote) }
        guard doc.isOpen(key) else { return rows }
        let hunks = doc.hunks(of: key)
        for hunk in hunks {
            if doc.node(hunk)["header"].string.map({ !$0.isEmpty }) == true { rows.append(.hunkHead(hunk)) }
            if split {
                let count = DiffHunk.split(doc.lines(hunk)).count
                rows += (0..<count).map { FileRow.pair(hunk, $0) }
            } else {
                rows += doc.lines(hunk).indices.map { FileRow.line(hunk, $0) }
            }
        }
        if hunks.isEmpty {
            if doc.waiting(key), UiNodeAction.of(node).contains(where: { $0.item == 0 }) {
                rows.append(doc.loads[key] == .failed ? .failed : .loading)
            } else {
                rows.append(.empty)
            }
        }
        for child in doc.page.keys(node) where !["diff_hunk", "thread"].contains(doc.node(child)["kind"].string ?? "") {
            if UiPage.drawable(doc.node(child)) { rows.append(.node(child)) }
        }
        let extra = UiNodeAction.of(node).filter { !(node["lazy"] == true && $0.item == 0) }
        if UiOn(node["on"]) != nil || !extra.isEmpty { rows.append(.actions) }
        return rows
    }

    @ViewBuilder
    private func rowView(_ row: FileRow) -> some View {
        switch row {
        case .thread(let thread):
            UiThread(key: thread, node: doc.node(thread)).padding(.horizontal, 12).padding(.vertical, 6)
        case .fileNote:
            if let mark = UiMark(doc.page.nodes[key]) { NoteComposer(doc: doc, mark: mark).padding(12) }
        case .hunkHead(let hunk):
            Text(doc.node(hunk)["header"].string ?? "")
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(Quiet.muted)
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.vertical, 5)
                .background(Quiet.paper2)
        case .line(let hunk, let index):
            UnifiedLine(doc: doc, hunk: hunk, index: index, marks: marks)
        case .pair(let hunk, let index):
            SplitLine(doc: doc, hunk: hunk, index: index, marks: marks)
        case .loading:
            HStack(spacing: 8) {
                ProgressView()
                Text("Loading the diff…").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
            }
            .padding(12)
            .onAppear { doc.load(key, model: model) }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("diff-loading-\(key)")
        case .failed:
            Button(UiNodeAction.of(doc.node(key)).first?.label ?? "Load diff") {
                doc.loads[key] = nil
                doc.load(key, model: model)
            }
            .font(Quiet.Fonts.rowSecondary)
            .padding(12)
        case .empty:
            Text(doc.node(key)["status"] == "binary" ? "Binary file: no lines to show." : "No lines to show here.")
                .font(Quiet.Fonts.meta).foregroundStyle(Quiet.faint).padding(12)
        case .node(let child):
            UiText(node: doc.node(child)).padding(.horizontal, 12).padding(.vertical, 6)
        case .actions:
            FileActions(key: key, doc: doc).padding(12)
        }
    }
}

/// A file's own buttons: what opens what is not inline, and the plugin's other actions.
private struct FileActions: View {
    @Environment(AppModel.self) private var model
    var key: String
    var doc: DiffDocument

    var body: some View {
        let node = doc.node(key)
        HStack(spacing: 8) {
            if let on = UiOn(node["on"]) {
                Button("Open the whole file") { model.follow(on, plugin: doc.plugin) }
                    .buttonStyle(.bordered)
            }
            ForEach(UiNodeAction.of(node).filter { !(node["lazy"] == true && $0.item == 0) }) { action in
                Button(action.label) { Task { await model.uiAction(doc.plugin, node: key, page: doc.pageID, item: action.item) } }
                    .buttonStyle(.bordered)
            }
        }
        .font(Quiet.Fonts.rowSecondary)
    }
}

/// A file's header: open or closed, its status and path (the old one first
/// when renamed), its marks' numbers, why it starts closed, its counts, and
/// a button to comment on the whole file.
private struct DiffFileHeader: View {
    @Environment(AppModel.self) private var model
    var key: String
    var doc: DiffDocument
    var marks: Bool

    var body: some View {
        let node = doc.node(key)
        let open = doc.isOpen(key)
        let path = node["path"].string ?? ""
        let (letter, tone, word) = FileStatus.letter(node["status"].string)
        let pins = marks ? doc.drafts(model).enumerated().filter { $0.element.node == key } : []
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button {
                    doc.toggle(key)
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: open ? "chevron.down" : "chevron.right")
                            .font(.caption.weight(.semibold)).foregroundStyle(Quiet.faint).frame(width: 12)
                        Text(letter).font(Quiet.Fonts.count).foregroundStyle(tone).accessibilityLabel(word)
                        pathText(node, path)
                        Spacer(minLength: 4)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(open ? "Collapse" : "Expand") \(path)")
                .accessibilityIdentifier("diff-file-\(key)")
                ForEach(pins, id: \.element.id) { number, draft in
                    Button {
                        doc.edit(draft.id, model: model)
                    } label: {
                        NumberBadge(number: number + 1)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Mark \(number + 1)")
                }
                if let reason = node["reason"].string.flatMap({ reasons[$0] }) {
                    Text(reason).font(Quiet.Fonts.chip).foregroundStyle(Quiet.muted)
                        .padding(.horizontal, 6).padding(.vertical, 1)
                        .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(Quiet.rule2))
                        .accessibilityIdentifier("diff-reason-\(key)")
                }
                Stats(add: node["add"].int ?? 0, del: node["del"].int ?? 0)
                if marks, UiMark(node) != nil {
                    Button {
                        doc.markNode(key)
                    } label: {
                        Image(systemName: "text.bubble").font(.subheadline).foregroundStyle(Quiet.ink2)
                            .frame(width: 32, height: 32).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Comment on \(path)")
                    .accessibilityIdentifier("diff-comment-\(key)")
                }
            }
            .padding(.leading, 12)
            .padding(.trailing, 6)
            .frame(minHeight: 42)
            Hairline()
        }
        .background(Quiet.paper)
        .overlay(alignment: .top) { Hairline() }
    }

    /// Cut from its start, so a long path keeps its file's name.
    private func pathText(_ node: JSON, _ path: String) -> some View {
        var text = AttributedString()
        if let old = node["old_path"].string, !old.isEmpty {
            var before = AttributedString(old)
            before.foregroundColor = Quiet.muted
            text += before
            var arrow = AttributedString(" → ")
            arrow.foregroundColor = Quiet.faint
            text += arrow
        }
        var name = AttributedString(path)
        name.foregroundColor = Quiet.ink
        text += name
        return Text(text).font(.system(.footnote, design: .monospaced).weight(.medium)).lineLimit(1).truncationMode(.head)
    }
}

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

private let codeFont = Font.system(size: 12, design: .monospaced)
private let numberFont = Font.system(size: 11, design: .monospaced)

private func lineTint(_ op: HunkLine.Op?) -> Color {
    switch op {
    case .added: return Quiet.live.opacity(0.11)
    case .removed: return Quiet.alarm.opacity(0.10)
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

/// A line's code: its sign and text, wrapped.
private struct Code: View {
    var line: HunkLine?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(line.map { sign($0.op) } ?? " ").foregroundStyle(line?.op == .added ? Quiet.live : line?.op == .removed ? Quiet.alarm : Quiet.faint)
            Text(line?.text ?? "").foregroundStyle(Quiet.ink).fixedSize(horizontal: false, vertical: true)
        }
        .font(codeFont)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 1.5)
        .padding(.trailing, 8)
    }
}

/// A line's numbers, a button that marks it when its hunk takes marks.
private struct Gutter: View {
    @Environment(AppModel.self) private var model
    var doc: DiffDocument
    var hunk: String
    var line: HunkLine
    /// The numbers shown: both sides, or one.
    var numbers: [Int?]
    var marks: Bool

    var body: some View {
        let state = LineMarks(doc: doc, model: model, hunk: hunk, index: line.index)
        let mark = marks ? UiMark(doc.page.nodes[hunk]) : nil
        let digits = HStack(spacing: 0) {
            ForEach(Array(numbers.enumerated()), id: \.offset) { _, number in
                Text(number.map(String.init) ?? "").frame(width: 34, alignment: .trailing)
            }
        }
        .font(numberFont)
        .foregroundStyle(state.selected ? Quiet.ink : Quiet.faint)
        .padding(.top, 2)
        .padding(.trailing, 6)
        .overlay(alignment: .leading) {
            if let pin = state.pin { NumberBadge(number: pin).scaleEffect(0.8).offset(x: -2) }
        }
        if let mark {
            Button {
                doc.pick(hunk, line.index, model: model)
            } label: {
                digits.frame(maxHeight: .infinity, alignment: .top).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Mark \(mark.label(line.index))\(state.pin.map { ", mark \($0)" } ?? "")")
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
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Quiet.paper)
        }
    }
}

private struct UnifiedLine: View {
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
                    Gutter(doc: doc, hunk: hunk, line: line, numbers: [line.old, line.new], marks: marks)
                    Code(line: line)
                }
                .background(state.selected ? Color.app.opacity(0.22) : state.marked ? Quiet.ask.opacity(0.16) : lineTint(line.op))
                UnderLine(doc: doc, hunk: hunk, indices: [line.index], marks: marks)
            }
        }
    }
}

/// A row of a hunk side by side: the old line, then the new.
private struct SplitLine: View {
    @Environment(AppModel.self) private var model
    var doc: DiffDocument
    var hunk: String
    var index: Int
    var marks: Bool

    var body: some View {
        let rows = DiffHunk.split(doc.lines(hunk))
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
                Gutter(doc: doc, hunk: hunk, line: line, numbers: [number], marks: marks)
            } else {
                Text(number.map(String.init) ?? "").font(numberFont).foregroundStyle(Quiet.faint)
                    .frame(width: 34, alignment: .trailing).padding(.trailing, 6)
            }
            Code(line: line)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(state.selected ? Color.app.opacity(0.22) : state.marked ? Quiet.ask.opacity(0.16) : lineTint(line?.op))
    }
}

// MARK: Threads

/// A `thread`: the owner's note and the agent's replies on a line or file; dimmed when outdated.
struct UiThread: View {
    var key: String
    var node: JSON

    var body: some View {
        let state = node["state"].string ?? "open"
        let word = ["addressed": "Addressed", "outdated": "Outdated"][state]
        let number = node["number"].int
        let kicker = node["kicker"].string ?? ""
        VStack(alignment: .leading, spacing: 8) {
            if number != nil || word != nil || !kicker.isEmpty {
                HStack(spacing: 6) {
                    if let number { NumberBadge(number: number) }
                    if let word {
                        Text(word).font(Quiet.Fonts.kicker).foregroundStyle(state == "addressed" ? Quiet.live : Quiet.muted)
                    }
                    if !kicker.isEmpty {
                        Text(kicker).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).lineLimit(2)
                    }
                }
            }
            ForEach(Array((node["items"].array ?? []).enumerated()), id: \.offset) { _, item in
                if let text = item["text"].string {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(item["who"] == "agent" ? "Agent" : "You").font(Quiet.Fonts.meta.weight(.semibold))
                                .foregroundStyle(Quiet.ink2)
                            if let ms = item["time"].number {
                                Text(Quiet.age(Date(timeIntervalSince1970: ms / 1000))).font(Quiet.Fonts.time).foregroundStyle(Quiet.faint)
                            }
                        }
                        Text(text).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .opacity(state == "outdated" ? 0.6 : 1)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(number.map { "Comment \($0)" } ?? "Comment")\(word.map { ", \($0.lowercased())" } ?? "")")
        .accessibilityIdentifier("diff-thread-\(key)")
    }
}

// MARK: Marks

/// Where a note is written: under the lines or the file it marks.
private struct NoteComposer: View {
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
                NumberBadge(number: number)
                VStack(alignment: .leading, spacing: 8) {
                    Text(mark.place(line: place.line, endLine: place.endLine) ?? "The whole file")
                        .font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                    TextField("Note for the agent", text: $doc.note, axis: .vertical)
                        .lineLimit(1...6)
                        .font(Quiet.Fonts.rowSecondary)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 8)
                        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                        .focused($focused)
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
                            .buttonStyle(.borderedProminent)
                            .disabled(!ok)
                            .accessibilityIdentifier("page-note-save")
                    }
                    .font(Quiet.Fonts.rowSecondary)
                }
            }
            .padding(10)
            .background(Quiet.paper, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous).strokeBorder(Color.app.opacity(0.6)))
            .onAppear { focused = true }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("page-note")
            .id(UiDocumentView.noteBox)
        }
    }
}

/// The marks drafted on the page, numbered, with the words to send them with, over the page's foot.
private struct MarksTray: View {
    @Environment(AppModel.self) private var model
    var doc: DiffDocument
    var scope: UiScope
    @State private var open = false

    var body: some View {
        let drafts = model.pageMarks(scope.plugin, scope.pageID)
        let problem = PageMarks.problem(drafts.marks)
        let count = drafts.marks.count
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Button {
                    Haptics.select()
                    withAnimation(.snappy) { open.toggle() }
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: open ? "chevron.down" : "chevron.up").font(.caption.weight(.semibold))
                        Text("Marks").font(Quiet.Fonts.section)
                        NumberBadge(number: count)
                    }
                    .foregroundStyle(Quiet.ink)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("page-marks-toggle")
                Spacer(minLength: 0)
                Button {
                    model.sendPageMarks(scope.plugin, scope.pageID, scope.page)
                } label: {
                    Label(count == 1 ? "Send 1 mark" : "Send \(count) marks", systemImage: "arrow.up")
                }
                .buttonStyle(.borderedProminent)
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
                                    NumberBadge(number: number + 1)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(doc.place(draft)).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).lineLimit(1)
                                            .truncationMode(.head)
                                        Text(draft.note.isEmpty ? "No note" : draft.note).font(Quiet.Fonts.rowSecondary)
                                            .foregroundStyle(draft.note.isEmpty ? Quiet.faint : Quiet.ink).lineLimit(2)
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
                Text(problem).font(Quiet.Fonts.meta).foregroundStyle(Quiet.alarm)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.bar)
        .overlay(alignment: .top) { Hairline() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("page-marks-tray")
    }
}

extension AppModel {
    /// Opens another view of a page in this one's place, as a segmented control does: going back skips it.
    func replace(_ on: UiOn, plugin: String) {
        guard case .page(let page) = on else {
            follow(on, plugin: plugin)
            return
        }
        let route = Route.plugin(plugin: plugin, page: page)
        if wide {
            selection = route
        } else if case .plugin = path.last {
            path[path.count - 1] = route
        } else {
            path.append(route)
        }
    }
}
