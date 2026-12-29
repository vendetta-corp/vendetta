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

/// A page of code changes, as a document that scrolls.
struct UiDocumentView: View {
    @Environment(AppModel.self) private var model
    var scope: UiScope
    /// Side by side: the screen is wide enough.
    var split: Bool
    /// The bar has the page's title, search and icons.
    var barred: Bool
    @State private var doc: DiffDocument
    @State private var scrolledSection: String?

    static let noteBox = "page-note-box"

    init(scope: UiScope, split: Bool, barred: Bool) {
        self.scope = scope
        self.split = split
        self.barred = barred
        _doc = State(initialValue: DiffDocument(plugin: scope.plugin, pageID: scope.pageID, page: scope.page))
    }

    var body: some View {
        let blocks = Self.blocks(scope, wide: scope.wide)
        let gutter: CGFloat = 16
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
                                Hairline().padding(.trailing, scope.wide ? 0 : -gutter)
                            }
                            .padding(.horizontal, gutter)
                            // One with nothing under it is a row among the sections that open.
                            .padding(.bottom, scope.shown(scope.node(key)).isEmpty ? 0 : 4)
                        case .lead(let key):
                            PhoneHeader(
                                scope: scope, header: scope.node(key),
                                query: barred ? nil : Binding(
                                    get: { scope.filter.query },
                                    set: { query in
                                        var filter = scope.filter
                                        filter.query = query
                                        scope.setFilter(filter)
                                    }),
                                edge: gutter
                            )
                            .padding(.bottom, 12)
                        case .node(let key):
                            // The filter's line scrolls from edge to edge, so it keeps its own margins.
                            DocNode(key: key, scope: scope, doc: doc, gutter: scope.node(key)["kind"] == "filter_bar" ? 0 : gutter, split: split) { file in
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
            .onAppear {
                guard let target = scope.focusSection, scrolledSection != target else { return }
                guard let match = blocks.first(where: { $0.id == target || $0.id == "head:\(target)" || $0.id == "title:\(target)" }) else { return }
                scrolledSection = target
                DispatchQueue.main.async {
                    withAnimation(.quietMotion) { proxy.scrollTo(match.id, anchor: .top) }
                }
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
            if let kept = model.forms.take(noteName, as: NoteDraft.self) { (doc.editing, doc.note) = (kept.place, kept.note) }
            doc.dropGone(model: model)
        }
        .keepsDraft(noteName) { doc.note.isEmpty ? nil : doc.editing.map { NoteDraft(place: $0, note: doc.note) } }
    }

    /// The note being written and where, kept as a link closes the page.
    private struct NoteDraft {
        var place: MarkPlace
        var note: String
    }

    private var noteName: String { "note \(scope.plugin) \(scope.pageID)" }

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
                // The header sits in the navigation bar; what a phone's has no room for leads the page.
                if node["kind"] == "header", !wide { out.append(.lead(key)) }
            case "diff_file":
                out.append(.file(key))
            case "stack" where node["axis"] != "row" && node["style"] != "strip":
                for child in scope.shown(node) { walk(child) }
            case "sections":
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
    var split: Bool
    var go: (String) -> Void

    var body: some View {
        let node = scope.node(key)
        Group {
            switch node["kind"].string {
            case "segmented": UiSegmented(key: key, node: node, scope: scope).padding(.top, 12)
            case "picker": UiPicker(key: key, node: node, scope: scope).padding(.horizontal, gutter).padding(.top, 16)
            case "file_tree": UiFileTree(key: key, node: node, doc: doc, split: split, go: go).padding(.top, 16)
            case "notice": DocNotice(key: key, node: node, scope: scope, gutter: gutter).padding(.top, 12)
            case "thread": UiThread(key: key, node: node).padding(.top, 8)
            case "list" where node["style"] == "notices": DocNotices(node: node, scope: scope, gutter: gutter)
            // Lists, sections, and grids keep the page's margin.
            case "list", "sections", "grid":
                UiNodeView(key: key, scope: scope).padding(.horizontal, gutter)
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

/// A document's notices, such as a host's warnings: one line each, its kicker
/// in its tone; nothing when there are none.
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
                            .foregroundStyle(UiTone.color(notice["tone"].string) ?? Quiet.askInk)
                        Text(notice["text"].string ?? "").font(Quiet.Fonts.meta).monospacedDigit().foregroundStyle(Quiet.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }
                    if let on = scope.read(key).on {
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
            .padding(.horizontal, gutter)
            .padding(.top, 4)
            .padding(.bottom, 16)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("ui-notices")
        }
    }
}

/// A notice as a document draws it: its kicker in its tone, its words wrapped under it.
private struct DocNotice: View {
    @Environment(AppModel.self) private var model
    var key: String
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
        if let on = scope.read(key).on {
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
    var key: String
    var node: JSON
    var scope: UiScope
    @State private var open = false

    var body: some View {
        let options = scope.read(key).options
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
                .chatCard()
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

/// A `segmented` node: its views in one row; picking another opens its page in this one's place.
struct UiSegmented: View {
    @Environment(AppModel.self) private var model
    var key: String
    var node: JSON
    var scope: UiScope

    var body: some View {
        let options = scope.read(key).segments
        UnderlinedTabs(
            tabs: options.map { .init(id: "ui-segment-\($0.item)", label: $0.title(narrow: !scope.wide), selected: $0.selected) }
        ) { id in
            guard let on = options.first(where: { id == "ui-segment-\($0.item)" })?.on else { return }
            model.replace(on, plugin: scope.plugin)
        }
        .accessibilityLabel(node["label"].string ?? "Views")
        .accessibilityIdentifier("diff-views")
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
