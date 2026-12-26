import SwiftUI
import VendettaKit

// A chat's Changes screen: the diff plugin's pages for the chat's change, read
// one hunk at a time. The source switch picks the page (uncommitted work or the
// branch against its base); a long press on a line starts a comment; the
// comments of the page in view go to the agent as one message.

/// Where a chat's changes are read from.
enum ChangesSource: String, CaseIterable, Identifiable {
    case turn, uncommitted, branch

    var id: String { rawValue }
    var label: String {
        switch self {
        case .turn: "This turn"
        case .uncommitted: "Uncommitted"
        case .branch: "Branch"
        }
    }
}

/// The file Changes is asked to open at, with the chat's own edit of it where one was tapped.
struct ChangesTarget {
    var path: String
    var edit: EditedFile?
}

struct ChangesScreen: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String
    /// The edited file it opens at, by its path.
    var file: String? = nil
    /// Shown where no change holds `file`.
    var edit: EditedFile? = nil
    @State private var source = ChangesSource.branch
    /// The change's pages by source, once its first page is read.
    @State private var pages: [ChangesSource: String] = [:]
    @State private var title = ""
    @State private var problem: String?
    @State private var resolving = true
    /// The view that holds `file` is not known yet: one opens, and it never changes under the reader.
    @State private var deciding = false
    /// The change's pages kept open, so every one's comments can go in one message.
    @State private var held: [String] = []
    /// The chat's changes when it has several, to pick from before one opens.
    @State private var choices: [ChangeChoice] = []
    @State private var chosen = false
    /// `file` where it still decides what opens: a change picked by hand opens at its start.
    @State private var landing: String?
    /// The change being opened, cancelled by Back and by leaving.
    @State private var opening: Task<Void, Never>?

    private static let plugin = "diff"

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if choices.count > 1, !chosen {
                    ChangeChoices(choices: choices, missing: landing, edit: edit) { choice in
                        landing = nil
                        open(choice.page)
                    }
                } else if !deciding, let page = pages[source] ?? pages[.branch] {
                    if pages.count > 1 {
                        UnderlinedTabs(
                            tabs: ChangesSource.allCases.filter { pages[$0] != nil }.map {
                                .init(id: "changes-source-\($0.rawValue)", label: $0.label, selected: $0 == source)
                            }
                        ) { id in
                            source = ChangesSource.allCases.first { id == "changes-source-\($0.rawValue)" } ?? source
                        }
                        .accessibilityIdentifier("changes-source")
                    }
                    ChangesPager(topic: topic, pageID: page, change: Array(pages.values), root: root, file: landing, edit: edit, dismiss: { dismiss() })
                        .id(page)
                } else if problem != nil, landing != nil, let edit {
                    ScrollView {
                        MissingChange(file: edit.file.path, edit: edit).padding(.horizontal, Quiet.Metrics.chatEdge)
                    }
                } else if let problem {
                    EmptyState("No changes", problem).frame(maxHeight: .infinity)
                } else {
                    ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .background { Quiet.paper.ignoresSafeArea() }
            .navigationTitle("Changes")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button { back() } label: { Image(systemName: "chevron.left") }
                        .accessibilityLabel("Back")
                        .accessibilityIdentifier("changes-back")
                }
                ToolbarItem(placement: .principal) {
                    VStack(spacing: 0) {
                        Text("Changes").font(.callout.weight(.semibold))
                        if !title.isEmpty {
                            Text(title).font(.caption).foregroundStyle(Quiet.ink2).lineLimit(1)
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        }
        .task {
            landing = file
            await resolve()
        }
        .onDisappear {
            opening?.cancel()
            opening = nil
            for page in held { model.closeUiPage(Self.plugin, page) }
            held = []
        }
    }

    /// The chat's change: its first page from the plugin's chat menu action, then the change's own
    /// page and the one view of it that holds uncommitted work.
    private func resolve() async {
        defer {
            // Left while it worked: nothing stays open.
            if Task.isCancelled {
                for page in held { model.closeUiPage(Self.plugin, page) }
                held = []
            }
        }
        guard let item = model.uiSlot("chat_menu").first(where: { $0.plugin == Self.plugin }) else {
            problem = "The diff plugin is not running."
            return
        }
        let outcome = await model.uiCall(Self.plugin, node: item.name, context: ["topic": .string(topic)])
        guard case .done(let reply) = outcome, case .page(let list)? = UiOn(reply["on"]) else {
            problem = "This chat has no changes to show."
            return
        }
        let first = await read(list)
        model.closeUiPage(Self.plugin, list)
        guard let first, !Self.changes(in: first).isEmpty else {
            problem = "This chat has no changes to show."
            return
        }
        let found = Self.changes(in: first)
        // One change opens at once; several are listed first.
        if found.count == 1 {
            open(found[0].page)
        } else if let holding = await change(among: found) {
            choices = found
            open(holding)
        } else {
            choices = found
            #if DEBUG
            // `MUX_OPEN_CHANGES` with `MUX_FIRST_CHANGE=1` opens the first of several.
            if ProcessInfo.processInfo.environment["MUX_FIRST_CHANGE"] != nil {
                open(found[0].page)
            }
            #endif
        }
    }

    /// The checkout the chat's agent works in, which a file's path starts with.
    private var root: String? { model.feed(topic).topic?.checkout?.path }

    /// The change that holds the file the screen opens at: the one with the closest path.
    private func change(among choices: [ChangeChoice]) async -> String? {
        guard let landing else { return nil }
        var closest: (page: String, near: Int)?
        for choice in choices {
            let page = await read(choice.page)
            model.closeUiPage(Self.plugin, choice.page)
            if Task.isCancelled { return nil }
            let near = page.map { ChangedFile.closeness(landing, $0, root: root) } ?? 0
            if near == ChangedFile.exact { return choice.page }
            if near > closest?.near ?? 0 { closest = (choice.page, near) }
        }
        return closest?.page
    }

    /// Back from a change to the list of changes, else out of the screen.
    private func back() {
        if choices.count > 1, chosen {
            opening?.cancel()
            opening = nil
            for page in held { model.closeUiPage(Self.plugin, page) }
            held = []
            pages = [:]
            title = ""
            source = .branch
            deciding = false
            problem = nil
            landing = nil
            chosen = false
        } else {
            dismiss()
        }
    }

    /// Opens a change, until Back or leaving cancels it.
    private func open(_ change: String) {
        chosen = true
        opening = Task { await show(change) }
    }

    /// A change's own page, shown as soon as it is read, and the views of it that hold uncommitted
    /// work and this turn, read beside each other and added as they arrive.
    private func show(_ change: String) async {
        guard let page = await read(change) else {
            if !Task.isCancelled { problem = "This change could not be read." }
            return
        }
        if Task.isCancelled {
            model.closeUiPage(Self.plugin, change)
            return
        }
        held.append(change)
        title = page.title
        deciding = landing != nil
        defer { deciding = false }
        pages[.branch] = change
        func view(_ prefix: String) -> String? {
            page.nodes.values.lazy
                .flatMap { ($0["options"].array ?? []).compactMap { $0["on"]["page"].string } }
                .first { $0.hasPrefix(prefix) }
        }
        let others: [(ChangesSource, String)] = [(.uncommitted, view("work-")), (.turn, view("turn-"))].compactMap { source, id in
            id.map { (source, $0) }
        }
        let asked = Set(others.map(\.0))
        // A view holds the file where it has a path as close as the whole change's.
        let near = landing.map { ChangedFile.closeness($0, page, root: root) } ?? 0
        var holding: [ChangesSource: Bool] = [:]
        await withTaskGroup(of: (ChangesSource, String, Bool).self) { group in
            for (source, id) in others {
                group.addTask { (source, id, await self.read(id) != nil) }
            }
            for await (source, id, loaded) in group {
                if Task.isCancelled {
                    if loaded { model.closeUiPage(Self.plugin, id) }
                    continue
                }
                if loaded {
                    held.append(id)
                    pages[source] = id
                }
                guard let landing, deciding else { continue }
                let page = model.uiPages[AppModel.uiKey(Self.plugin, id)]?.data
                holding[source] = loaded && page.map { ChangedFile.closeness(landing, $0, root: root) >= max(near, 1) } == true
                if let first = Self.first(holding: holding, of: asked) {
                    self.source = first
                    deciding = false
                }
            }
        }
    }

    /// The view an edited file opens in: work not committed first, then this turn, else the branch.
    /// Nil while a view that goes before the rest has not said whether it holds the file.
    static func first(holding: [ChangesSource: Bool], of asked: Set<ChangesSource>) -> ChangesSource? {
        for source in [ChangesSource.uncommitted, .turn] where asked.contains(source) {
            guard let holds = holding[source] else { return nil }
            if holds { return source }
        }
        return .branch
    }

    /// A page's first reading, waiting while the plugin builds it; the page stays open for the screen.
    private func read(_ id: String) async -> UiPage? {
        model.openUiPage(Self.plugin, id)
        let key = AppModel.uiKey(Self.plugin, id)
        for _ in 0..<80 {
            if let data = model.uiPages[key]?.data { return data }
            if model.uiPages[key]?.status == .gone { return nil }
            do { try await Task.sleep(nanoseconds: 100_000_000) } catch { break }
        }
        model.closeUiPage(Self.plugin, id)
        return nil
    }

    /// The changes a list page holds, in order: each row that opens a change page, with its title and +/−.
    private static func changes(in page: UiPage) -> [ChangeChoice] {
        var seen: Set<String> = []
        var found: [ChangeChoice] = []
        func walk(_ key: String) {
            guard seen.insert(key).inserted, let node = page.nodes[key] else { return }
            if let target = node["on"]["page"].string, target.hasPrefix("change-"), !found.contains(where: { $0.page == target }) {
                found.append(ChangeChoice(page: target, row: node))
            }
            for child in page.keys(node) { walk(child) }
        }
        walk(page.root)
        return found
    }
}

/// Which of a change's files an agent means by the path it wrote.
enum ChangedFile {
    static let exact = Int.max

    /// The place among `paths` of the file: its exact path from the repository's root, else the longest that
    /// matches from the end. Under `root`, the chat's checkout, only the exact path is that file, or the one
    /// in a work tree nested there.
    static func index(of file: String, in paths: [String], root: String?) -> Int? {
        let near = paths.map { closeness(file, $0, root: root) }
        guard let closest = near.max(), closest > 0 else { return nil }
        return near.firstIndex(of: closest)
    }

    /// How closely a page's files come to it, 0 where none does.
    static func closeness(_ file: String, _ page: UiPage, root: String?) -> Int {
        page.nodes.values.reduce(0) { closest, node in
            guard node["kind"] == "diff_file", let path = node["path"].string else { return closest }
            return max(closest, closeness(file, path, root: root))
        }
    }

    /// `exact`, else how many names two paths share from the end where one ends with the other; 0 for another file.
    static func closeness(_ file: String, _ path: String, root: String?) -> Int {
        guard !path.isEmpty else { return 0 }
        if let root, !root.isEmpty, file.hasPrefix(root + "/") {
            let own = file.dropFirst(root.count + 1)
            if own == path { return exact }
            guard own.hasSuffix("/" + path), nested(own.dropLast(path.count + 1)) else { return 0 }
            return path.split(separator: "/").count
        }
        if path == file { return exact }
        let ends = file.hasSuffix("/" + path) || path.hasSuffix("/" + file)
        return ends ? min(path.split(separator: "/").count, file.split(separator: "/").count) : 0
    }

    /// A work tree kept inside the checkout: `.claude/worktrees/x`, `.worktrees/x`. Any other folder is the checkout's own.
    private static func nested(_ folder: Substring) -> Bool {
        let names = folder.split(separator: "/")
        return names.count > 1 && ["worktrees", ".worktrees"].contains(names[names.count - 2])
    }

    /// Said where a file has no change to open.
    static func missing(_ file: String) -> String { "\(FileChange.name(file)) has no change here." }
}

/// Where a change's pager stands: the step it shows, and the file asked for while the page has no change of it.
struct ChangeLanding: Equatable {
    var at = 0
    private(set) var missing: String?

    /// Looks for the file among the steps' paths: as the page opens, and with each revision while it is missing.
    mutating func look(for file: String, in paths: [String], root: String?) {
        let found = ChangedFile.index(of: file, in: paths, root: root)
        at = found ?? 0
        missing = found == nil ? file : nil
    }

    /// A step picked by hand.
    mutating func pick(_ step: Int) { self = ChangeLanding(at: step) }
}

/// Views of the same thing in one row, the one shown underlined; more than fit scroll sideways.
struct UnderlinedTabs: View {
    struct Tab: Identifiable, Equatable {
        var id: String
        var label: String
        var selected: Bool
    }

    let tabs: [Tab]
    let pick: (String) -> Void

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 20) {
                    ForEach(tabs) { tab in
                        Button {
                            guard !tab.selected else { return }
                            Haptics.select()
                            pick(tab.id)
                        } label: {
                            Text(tab.label)
                                .secondFont(tab.selected ? .semibold : .regular)
                                .foregroundStyle(tab.selected ? Quiet.ink : Quiet.ink2)
                                .frame(minHeight: 44)
                                .overlay(alignment: .bottom) {
                                    if tab.selected { Rectangle().fill(Quiet.ink).frame(height: 2) }
                                }
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(tab.selected ? .isSelected : [])
                        .accessibilityIdentifier(tab.id)
                    }
                }
                .padding(.horizontal, Quiet.Metrics.chatEdge)
            }
            .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
            .onAppear { show(proxy) }
            // One more tab before the selected one may push it out of sight.
            .onChange(of: tabs) { show(proxy) }
        }
        .overlay(alignment: .bottom) { Hairline() }
        // One group: what its caller names it stays off the tabs.
        .accessibilityElement(children: .contain)
    }

    private func show(_ proxy: ScrollViewProxy) {
        if let shown = tabs.first(where: \.selected) { proxy.scrollTo(shown.id, anchor: .center) }
    }
}

/// One change of a chat, as the list before it opens shows it.
private struct ChangeChoice: Identifiable, Equatable {
    var page: String
    /// Its row in the plugin's list: its title, then its state, open comments, branch, age and lines changed.
    var node: JSON
    var id: String { page }

    /// Without its project and whose it is, which the chat says: its branch, the last of its quiet words, has their room.
    init(page: String, row: JSON) {
        let spans = row["spans"].array ?? []
        let branch = spans.lastIndex { $0["faint"] == true }
        self.page = page
        node = ["title": row["title"], "spans": .array(spans.enumerated().filter { $0.element["faint"] != true || $0.offset == branch }.map(\.element))]
    }
}

/// The chat's changes, one row each, as web's panel lists them: a tap opens the change.
private struct ChangeChoices: View {
    let choices: [ChangeChoice]
    /// The file asked for, which none of them changes.
    var missing: String?
    var edit: EditedFile?
    let pick: (ChangeChoice) -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        ScrollView {
            VStack(spacing: 0) {
                if let missing { MissingChange(file: missing, edit: edit).padding(.horizontal, Quiet.Metrics.chatEdge) }
                TimelineView(.everyMinute) { context in
                    VStack(spacing: 0) {
                        ForEach(choices) { choice in row(choice, now: context.date) }
                    }
                }
            }
        }
        .accessibilityIdentifier("change-choices")
    }

    private func row(_ choice: ChangeChoice, now: Date) -> some View {
        Button { pick(choice) } label: {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    Text(choice.node["title"].string ?? choice.page)
                        .font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                        .lineLimit(typeSize.isAccessibilitySize ? nil : 2).multilineTextAlignment(.leading)
                    let line = UiSpanLine(node: choice.node, now: now)
                    if line.draws { line }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                RowChevron()
            }
            .padding(.horizontal, Quiet.Metrics.chatEdge).padding(.vertical, 12)
            .overlay(alignment: .bottom) { Hairline().padding(.leading, Quiet.Metrics.chatEdge) }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("change-choice")
    }
}

/// What a list leads with where the file asked for has no change in it: the chat's own
/// lines of it, else a line that says so.
private struct MissingChange: View {
    let file: String
    var edit: EditedFile?

    var body: some View {
        if let edit, edit.file.path == file {
            VStack(alignment: .leading, spacing: 0) {
                // Its status is as of the tap: a write in progress is not said here.
                EditedFile(file: edit.file, status: edit.status == .pending ? .applied : edit.status).line(weight: .semibold).padding(.horizontal, 12).frame(minHeight: 40)
                Hairline()
                LiveEditLines(file: edit.file)
            }
            .chatCard(Quiet.paper)
            .padding(.vertical, 12)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("changes-edit")
        } else {
            Text(ChangedFile.missing(file)).secondFont().foregroundStyle(Quiet.ink2)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 12)
                .accessibilityIdentifier("changes-missing")
        }
    }
}

/// One page of a change as a pager: a hunk at a time, the files beneath it.
private struct ChangesPager: View {
    @Environment(AppModel.self) private var model
    let topic: String
    let pageID: String
    /// Every page of the change: their comments go together.
    var change: [String]
    var root: String?
    /// The file it opens at.
    var file: String?
    var edit: EditedFile?
    var dismiss: () -> Void
    @State private var doc: DiffDocument?
    /// While the file asked for has no change on this page, its files are listed with a line that says so, until one is picked.
    @State private var landing = ChangeLanding()
    @AppStorage(WrapSwitch.key) private var wraps = true

    private static let plugin = "diff"

    private var held: UiPage? { model.uiPages[AppModel.uiKey(Self.plugin, pageID)]?.data }

    var body: some View {
        Group {
            if let doc {
                content(doc)
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .onAppear {
            model.openUiPage(Self.plugin, pageID)
            model.loadPageMarks(Self.plugin, pageID)
        }
        .onChange(of: held?.rev, initial: true) { _, _ in
            guard let held else { return }
            guard let doc else {
                let opened = DiffDocument(plugin: Self.plugin, pageID: pageID, page: held)
                doc = opened
                if let file { look(for: file, opened) }
                return
            }
            doc.page = held
            for key in doc.loads.keys where !doc.waiting(key) { doc.loads[key] = nil }
            doc.dropGone(model: model)
            if let missing = landing.missing { look(for: missing, doc) }
        }
        .onDisappear { model.closeUiPage(Self.plugin, pageID) }
    }

    private func look(for file: String, _ doc: DiffDocument) {
        landing.look(for: file, in: steps(doc).map { doc.node($0.file)["path"].string ?? "" }, root: root)
    }

    /// A step of the pager: a hunk, or a file whose hunks have not come.
    private struct Step: Hashable {
        var file: String
        var hunk: String?
    }

    private func steps(_ doc: DiffDocument) -> [Step] {
        files(doc).flatMap { file -> [Step] in
            let hunks = doc.hunks(of: file)
            return hunks.isEmpty ? [Step(file: file, hunk: nil)] : hunks.map { Step(file: file, hunk: $0) }
        }
    }

    private func files(_ doc: DiffDocument) -> [String] {
        var out: [String] = []
        var seen: Set<String> = []
        func walk(_ key: String) {
            guard seen.insert(key).inserted else { return }
            let node = doc.node(key)
            if node["kind"] == "diff_file" {
                out.append(key)
            } else {
                for child in doc.page.keys(node) { walk(child) }
            }
        }
        walk(doc.page.root)
        return out
    }

    private func content(_ doc: DiffDocument) -> some View {
        let all = steps(doc)
        let files = files(doc)
        let step = landing.missing != nil ? nil : all.indices.contains(landing.at) ? all[landing.at] : all.first
        let number = step.flatMap { all.firstIndex(of: $0) } ?? 0
        let drafts = model.markCount(Self.plugin, pages: change)
        return VStack(spacing: 0) {
            ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    summary(doc, files: files)
                    if let step {
                        hunk(doc, step)
                            .simultaneousGesture(
                                // Lines on one row scroll sideways themselves: the buttons below step.
                                wraps ? DragGesture(minimumDistance: 30).onEnded { drag in
                                    guard abs(drag.translation.width) > abs(drag.translation.height) * 1.5 else { return }
                                    move(drag.translation.width < 0 ? 1 : -1, count: all.count)
                                } : nil)
                    } else if let missing = landing.missing, !files.isEmpty || edit != nil {
                        MissingChange(file: missing, edit: edit)
                    } else {
                        Text("Nothing changed here yet.").secondFont().foregroundStyle(Quiet.ink2)
                            .frame(maxWidth: .infinity).padding(.top, 40)
                    }
                    if !files.isEmpty {
                        let digits = LinesChanged.Digits(files.map { (doc.node($0)["add"].int ?? 0, doc.node($0)["del"].int ?? 0) })
                        VStack(spacing: 0) {
                            ForEach(files, id: \.self) { file in
                                if file != files.first { Hairline() }
                                fileRow(doc, file, current: step?.file == file, digits: digits) {
                                    landing.pick(all.firstIndex { $0.file == file } ?? 0)
                                }
                            }
                        }
                        .chatCard(Quiet.paper)
                    }
                }
                .padding(.horizontal, Quiet.Metrics.chatEdge)
                .padding(.bottom, 16)
            }
            .scrollDismissesKeyboard(.interactively)
            // The note box, above the keyboard once it shows.
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { _ in
                guard doc.editing != nil else { return }
                withAnimation(.snappy) { proxy.scrollTo(UiDocumentView.noteBox, anchor: .center) }
            }
            }
            bar(doc, number: number, count: all.count, drafts: drafts)
        }
    }

    private func move(_ by: Int, count: Int) {
        guard count > 0 else { return }
        Haptics.select()
        withAnimation(.quietMotion) {
            // From the list alone, the first step is the first hunk.
            landing.pick(landing.missing == nil ? min(count - 1, max(0, landing.at + by)) : 0)
        }
    }

    private func summary(_ doc: DiffDocument, files: [String]) -> some View {
        var add = 0
        var del = 0
        for file in files {
            add += doc.node(file)["add"].int ?? 0
            del += doc.node(file)["del"].int ?? 0
        }
        return FilesHeading(files: files.count, added: add, removed: del)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("changes-summary")
    }

    @ViewBuilder
    private func hunk(_ doc: DiffDocument, _ step: Step) -> some View {
        let file = doc.node(step.file)
        VStack(alignment: .leading, spacing: 0) {
            FileChange(
                path: file["path"].string ?? "", added: file["add"].int ?? 0, removed: file["del"].int ?? 0,
                note: FileChange.word(file["status"].string), weight: .semibold)
                .padding(.horizontal, 12).frame(minHeight: 40)
            Hairline()
            if let key = step.hunk {
                if let header = doc.node(key)["header"].string { HunkHead(header: header, first: true) }
                HunkLines(doc: doc, hunk: key) { index in
                    UnifiedLine(doc: doc, hunk: key, index: index, marks: true)
                        .contentShape(Rectangle())
                        .onLongPressGesture(minimumDuration: 0.35) {
                            guard let line = doc.lines(key)[safe: index], line.label != nil else { return }
                            doc.pick(key, line.index, model: model)
                        }
                }
                // Another hunk starts at its first line, unscrolled.
                .id(key)
            } else if doc.waiting(step.file) {
                HStack(spacing: 8) {
                    ProgressView()
                    Text("Loading the diff…").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                }
                .padding(12)
                .onAppear { doc.load(step.file, model: model) }
            } else {
                Text(file["status"] == "binary" ? "Binary file: no lines to show." : "No lines to show here.")
                    .font(.footnote).foregroundStyle(Quiet.ink2).padding(12)
            }
        }
        .chatCard(Quiet.paper)
        .accessibilityIdentifier("changes-hunk")
    }

    private func fileRow(_ doc: DiffDocument, _ file: String, current: Bool, digits: LinesChanged.Digits, open: @escaping () -> Void) -> some View {
        let node = doc.node(file)
        return Button {
            Haptics.select()
            open()
        } label: {
            FileChange(
                path: node["path"].string ?? "", added: node["add"].int ?? 0, removed: node["del"].int ?? 0,
                note: FileChange.word(node["status"].string), digits: digits)
                .padding(.horizontal, 12)
                .frame(minHeight: 44)
                .background(current ? Quiet.paper3 : .clear, in: Rectangle())
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(current ? .isSelected : [])
    }

    private func bar(_ doc: DiffDocument, number: Int, count: Int, drafts: Int) -> some View {
        VStack(spacing: 0) {
            // The comments' button beneath the steps where they don't share a line.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { steps(number: number, count: count); send(doc, drafts: drafts) }
                VStack(alignment: .leading, spacing: 8) { steps(number: number, count: count); send(doc, drafts: drafts) }
            }
            .padding(.horizontal, 16).padding(.vertical, 6)
        }
        .background(Quiet.paper)
        .overlay(alignment: .top) { Hairline() }
    }

    private func steps(number: Int, count: Int) -> some View {
        HStack(spacing: 8) {
            stepper("chevron.left", label: "Previous hunk", enabled: landing.missing == nil && number > 0) { move(-1, count: count) }
            Text(count == 0 ? "No hunks" : landing.missing != nil ? "\(count) hunk\(count == 1 ? "" : "s")" : "Hunk \(number + 1) of \(count)")
                .font(Quiet.Fonts.time).foregroundStyle(Quiet.ink2)
                .frame(maxWidth: .infinity)
                .accessibilityIdentifier("changes-position")
            stepper("chevron.right", label: "Next hunk", enabled: landing.missing != nil && count > 0 || number < count - 1) { move(1, count: count) }
        }
    }

    @ViewBuilder private func send(_ doc: DiffDocument, drafts: Int) -> some View {
        if drafts > 0 {
            let ready = doc.problem(change.flatMap { model.pageMarks(Self.plugin, $0).marks }) == nil
            Button {
                Haptics.select()
                // The screen stays until Vendetta has taken them; a refusal leaves them to send again.
                Task { if await model.sendChangeMarks(Self.plugin, pages: change) { dismiss() } }
            } label: {
                Text("Send \(drafts) comment\(drafts == 1 ? "" : "s")").fixedSize()
            }
            .buttonStyle(ChatButtonStyle(primary: true, fills: false))
            .disabled(!ready)
            .accessibilityIdentifier("changes-send")
        }
    }

    private func stepper(_ symbol: String, label: String, enabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol).font(.system(size: 15, weight: .semibold))
                .foregroundStyle(enabled ? Quiet.ink : Quiet.faint)
                .frame(width: 44, height: 44)
                .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: ChatButtonStyle.radius, style: .continuous))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .accessibilityLabel(label)
    }
}

/// A changed file on one line: its name in ink, its folder fainter after it, its lines added and removed
/// at the right.
struct FileChange: View {
    let path: String
    let added: Int
    let removed: Int
    var dimmed = false
    /// What goes on with it, before the counts.
    var note: (String, Color)? = nil
    /// The list's widest counts.
    var digits = LinesChanged.Digits()
    /// Its name's: heavier where it heads the file's lines.
    var weight = Font.Weight.regular

    /// What a file's status says that its line does not: nothing for a modified one.
    static func word(_ status: String?) -> (String, Color)? {
        switch status {
        case "added": ("new", Quiet.liveInk)
        case "deleted": ("deleted", Quiet.alarmInk)
        case "renamed", "binary", "staged", "unstaged", "untracked": (status ?? "", Quiet.ink2)
        default: nil
        }
    }

    static func name(_ path: String) -> String { path.split(separator: "/").last.map(String.init) ?? path }

    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        Group {
            if typeSize.isAccessibilitySize {
                // Large letters: the name on a line of its own.
                VStack(alignment: .leading, spacing: 2) {
                    name
                    // Its folder beside the counts, else over them, and its note over the counts where they need the line.
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 8) { folder; Spacer(minLength: 0); facts }
                        VStack(alignment: .leading, spacing: 2) {
                            folder
                            ViewThatFits(in: .horizontal) {
                                HStack(spacing: 8) { facts }
                                VStack(alignment: .trailing, spacing: 2) { facts }
                                VStack(alignment: .trailing, spacing: 2) { facts(stacked: true) }
                            }
                            .frame(maxWidth: .infinity, alignment: .trailing)
                        }
                    }
                }
                .padding(.vertical, 6)
            } else {
                // The name whole; its folder gives way.
                HStack(spacing: 8) { name.layoutPriority(1); folder; Spacer(minLength: 0); facts }
            }
        }
        .font(.footnote)
    }

    private var name: some View {
        Text(Self.name(path)).fontWeight(weight).foregroundStyle(dimmed ? Quiet.ink2 : Quiet.ink)
            .lineLimit(typeSize.isAccessibilitySize ? nil : 1).truncationMode(.middle).unhyphenated()
    }

    private var folder: some View {
        Text(path.split(separator: "/").dropLast().joined(separator: "/"))
            .foregroundStyle(Quiet.muted)
            .lineLimit(typeSize.isAccessibilitySize ? nil : 1).truncationMode(.head).unhyphenated()
    }

    private var facts: some View { facts() }

    @ViewBuilder private func facts(stacked: Bool = false) -> some View {
        if let note { Text(note.0).foregroundStyle(note.1).fixedSize() }
        LinesChanged(added: UInt32(max(0, added)), removed: UInt32(max(0, removed)), digits: digits, stacked: stacked)
    }
}

private extension Array {
    subscript(safe index: Int) -> Element? { indices.contains(index) ? self[index] : nil }
}
