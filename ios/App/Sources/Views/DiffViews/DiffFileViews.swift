import SwiftUI
import VendettaKit

// MARK: The file list

/// A `file_tree`: how many files changed and by how much, then each file in one bordered group;
/// a tap scrolls to it.
struct UiFileTree: View {
    var key: String
    var node: JSON
    var doc: DiffDocument
    /// Its diffs stand side by side, where lines always wrap.
    var split: Bool
    var go: (String) -> Void

    /// A list this long scrolls in a box of its own, so the diffs stay near.
    static let long = 40

    var body: some View {
        let files = doc.treeFiles(key)
        let digits = LinesChanged.Digits(files.map { ($0.add, $0.del) })
        let list = LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(Array(files.enumerated()), id: \.offset) { index, file in
                if index > 0 { Hairline() }
                row(file, digits: digits)
            }
        }
        VStack(alignment: .leading, spacing: 8) {
            FilesHeading(
                files: files.count, added: files.reduce(0) { $0 + $1.add }, removed: files.reduce(0) { $0 + $1.del }, wraps: !split, flat: true)
            Group {
                if files.count > Self.long {
                    ScrollView { list }.frame(height: 340)
                } else {
                    list
                }
            }
            .chatCard(Quiet.paper)
        }
        .padding(.horizontal, Quiet.Metrics.chatEdge)
        .padding(.bottom, 16)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("diff-tree")
    }

    private func row(_ file: TreeFile, digits: LinesChanged.Digits) -> some View {
        Button {
            Haptics.select()
            if let key = file.node { go(key) }
        } label: {
            FileChange(path: file.path, added: file.add, removed: file.del, note: FileChange.word(file.status), digits: digits)
                .padding(.horizontal, 12)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(file.node == nil)
        .accessibilityIdentifier("diff-tree-file-\(file.path)")
    }
}

/// How many files a change has and by how much, with "Wrap lines" at the end, or beneath where one line has no room for both.
struct FilesHeading: View {
    let files: Int
    let added: Int
    let removed: Int
    var wraps = true
    /// Beside the count the switch takes no height of its own.
    var flat = false

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 0) {
                count.layoutPriority(1)
                Spacer(minLength: 8)
                if wraps { WrapSwitch().frame(height: flat ? 0 : nil) }
            }
            VStack(alignment: .leading, spacing: 0) {
                count
                if wraps { WrapSwitch() }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var count: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { counts() }
            VStack(alignment: .leading, spacing: 0) { counts() }
            VStack(alignment: .leading, spacing: 0) { counts(stacked: true) }
        }
        .font(Quiet.Fonts.time)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    @ViewBuilder private func counts(stacked: Bool = false) -> some View {
        Text("\(files) file\(files == 1 ? "" : "s")").foregroundStyle(Quiet.ink2)
        LinesChanged(added: UInt32(max(0, added)), removed: UInt32(max(0, removed)), stacked: stacked)
    }
}

// MARK: Files

/// A row under a file's header.
private enum FileRow: Identifiable, Hashable {
    case thread(String)
    case fileNote
    case hunkHead(String)
    case line(String, Int)
    /// A hunk whose lines each stand on one line, scrolling sideways together.
    case hunk(String)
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
        case .hunk(let key): return "s|\(key)"
        case .pair(let key, let index): return "p|\(key)|\(index)"
        case .loading: return "loading"
        case .failed: return "failed"
        case .empty: return "empty"
        case .node(let key): return "n|\(key)"
        case .actions: return "actions"
        }
    }
}

private let reasons = ["lockfile": "Lockfile", "generated": "Generated", "large": "Large", "binary": "Binary"]

/// One file: its header, which stays at the top while its lines pass, and its rows.
struct DiffFileSection: View {
    @Environment(AppModel.self) private var model
    var key: String
    var doc: DiffDocument
    var split: Bool
    var marks: Bool
    @AppStorage(WrapSwitch.key) private var wraps = true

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
                let count = doc.read(hunk).split.count
                rows += (0..<count).map { FileRow.pair(hunk, $0) }
            } else if !wraps {
                rows.append(.hunk(hunk))
            } else {
                rows += doc.lines(hunk).indices.map { FileRow.line(hunk, $0) }
            }
        }
        if hunks.isEmpty {
            if doc.waiting(key), doc.page.read(key).actions.contains(where: { $0.item == 0 }) {
                rows.append(doc.loads[key] == .failed ? .failed : .loading)
            } else {
                rows.append(.empty)
            }
        }
        for child in doc.page.keys(node) where !["diff_hunk", "thread"].contains(doc.node(child)["kind"].string ?? "") {
            if doc.page.read(child).drawable { rows.append(.node(child)) }
        }
        let extra = doc.page.read(key).actions.filter { !(node["lazy"] == true && $0.item == 0) }
        if doc.page.read(key).on != nil || !extra.isEmpty { rows.append(.actions) }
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
            HunkHead(header: doc.node(hunk)["header"].string ?? "", first: hunk == doc.hunks(of: key).first)
        case .line(let hunk, let index):
            UnifiedLine(doc: doc, hunk: hunk, index: index, marks: marks)
        case .hunk(let hunk):
            HunkLines(doc: doc, hunk: hunk) { UnifiedLine(doc: doc, hunk: hunk, index: $0, marks: marks) }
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
            Button(doc.page.read(key).actions.first?.label ?? "Load diff") {
                doc.loads[key] = nil
                doc.load(key, model: model)
            }
            .secondFont()
            .padding(12)
        case .empty:
            Text(doc.node(key)["status"] == "binary" ? "Binary file: no lines to show." : "No lines to show here.")
                .font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2).padding(12)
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
            if let on = doc.page.read(key).on {
                Button("Open the whole file") { model.follow(on, plugin: doc.plugin) }
                    .buttonStyle(ChatButtonStyle(fills: false))
            }
            ForEach(doc.page.read(key).actions.filter { !(node["lazy"] == true && $0.item == 0) }) { action in
                Button(action.label) { Task { await model.uiAction(doc.plugin, node: key, page: doc.pageID, item: action.item) } }
                    .buttonStyle(ChatButtonStyle(fills: false))
            }
        }
        .secondFont()
    }
}

/// A file's header: open or closed, its name, its folder after it, a word where its status says
/// something, the old name when renamed, its marks' numbers, why it starts closed, its counts,
/// and a button to comment on the whole file.
struct DiffFileHeader: View {
    @Environment(AppModel.self) private var model
    var key: String
    var doc: DiffDocument
    var marks: Bool
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let node = doc.node(key)
        let open = doc.isOpen(key)
        let path = node["path"].string ?? ""
        let old = node["old_path"].string.flatMap { $0.isEmpty ? nil : $0 }
        let pins = marks ? doc.drafts(model).enumerated().filter { $0.element.node == key } : []
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button {
                    doc.toggle(key)
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: open ? "chevron.down" : "chevron.right")
                            .symbolSize(12, .semibold).foregroundStyle(Quiet.faint).symbolFrame(12)
                        VStack(alignment: .leading, spacing: 1) {
                            FileChange(
                                path: path, added: node["add"].int ?? 0, removed: node["del"].int ?? 0,
                                note: note(node, renamed: old != nil), weight: .semibold)
                            if let old {
                                Text("from \(Self.before(old, path))").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                                    .lineLimit(typeSize.isAccessibilitySize ? nil : 1).truncationMode(.head).unhyphenated()
                            }
                        }
                        .padding(.vertical, old == nil ? 0 : 5)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Self.spoken(node, path: path, old: old, note: note(node, renamed: old != nil)?.0, open: open))
                .accessibilityIdentifier("diff-file-\(key)")
                ForEach(pins, id: \.element.id) { number, draft in
                    Button {
                        doc.edit(draft.id, model: model)
                    } label: {
                        MarkNumber(number: number + 1)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Mark \(number + 1)")
                }
                if marks, UiMark(node) != nil {
                    Button {
                        doc.markNode(key)
                    } label: {
                        Image(systemName: "text.bubble").symbolSize(14).foregroundStyle(Quiet.ink2)
                            .frame(width: 32, height: 32).tapArea(above: 6, below: 6, sides: 6)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Comment on \(path)")
                    .accessibilityIdentifier("diff-comment-\(key)")
                }
            }
            .padding(.leading, 12)
            .padding(.trailing, marks ? 6 : 12)
            .frame(minHeight: 44)
            Hairline()
        }
        .background(Quiet.paper)
        .overlay(alignment: .top) { Hairline() }
    }

    /// The header read out: its path, its old name, why it starts closed or what its status says, and its counts.
    static func spoken(_ node: JSON, path: String, old: String?, note: String?, open: Bool) -> String {
        let counts = LinesChanged.spoken(added: node["add"].int ?? 0, removed: node["del"].int ?? 0)
        return ["\(open ? "Collapse" : "Expand") \(path)", old.map { "from \($0)" }, note, counts].compactMap { $0 }.joined(separator: ", ")
    }

    /// Why the file starts closed, else what its status says.
    private func note(_ node: JSON, renamed: Bool) -> (String, Color)? {
        if let reason = node["reason"].string.flatMap({ reasons[$0] }) { return (reason.lowercased(), Quiet.ink2) }
        return renamed ? nil : FileChange.word(node["status"].string)
    }

    /// The old name alone where the folder stayed, else the old path.
    static func before(_ old: String, _ path: String) -> String {
        let folder = { (path: String) in path.split(separator: "/").dropLast() }
        return folder(old) == folder(path) ? FileChange.name(old) : old
    }
}

// MARK: Threads

/// A `thread` on a line or file: the owner's notes in their blue card, the agent's replies plain, a hairline between;
/// dimmed when outdated.
struct UiThread: View {
    var key: String
    var node: JSON
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let state = node["state"].string ?? "open"
        let word = ["addressed": "Addressed", "outdated": "Outdated"][state]
        let number = node["number"].int
        let kicker = node["kicker"].string ?? ""
        VStack(alignment: .leading, spacing: 8) {
            if number != nil || word != nil || !kicker.isEmpty {
                AdaptiveStack(spacing: 6) {
                    if let number, !kicker.hasSuffix(" \(number)") { MarkNumber(number: number) }
                    if let word {
                        Text(word).font(Quiet.Fonts.kicker).foregroundStyle(state == "addressed" ? Quiet.liveInk : Quiet.muted)
                    }
                    if !kicker.isEmpty {
                        Text(kicker).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                            .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                    }
                }
            }
            ForEach(Array((node["items"].array ?? []).enumerated()), id: \.offset) { index, item in
                if let text = item["text"].string {
                    if index > 0 { Hairline() }
                    if item["who"] == "agent" {
                        words("Agent", item, text)
                    } else {
                        words("You", item, text).padding(10).chatCard(Quiet.owner, edge: Quiet.ownerEdge)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .opacity(state == "outdated" ? 0.6 : 1)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(number.map { "Comment \($0)" } ?? "Comment")\(word.map { ", \($0.lowercased())" } ?? "")")
        .accessibilityIdentifier("diff-thread-\(key)")
    }

    private func words(_ who: String, _ item: JSON, _ text: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Text(who).font(Quiet.Fonts.meta.weight(.semibold)).foregroundStyle(Quiet.ink2)
                if let ms = item["time"].number {
                    Text(Spans.ago(Date(timeIntervalSince1970: ms / 1000))).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
                }
            }
            Text(text).secondFont().foregroundStyle(Quiet.ink)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
