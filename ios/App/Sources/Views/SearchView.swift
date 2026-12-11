import SwiftUI
import VendettaKit

/// The one search of chats, as the web's: any chat or project by its name or
/// its project's, with nothing typed the last visited first; message text
/// with the Titles, Messages, and All scopes; and ended conversations to
/// resume. The list's search field and Cmd+K open it.
struct SearchSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var query: String
    /// Each search starts on titles; clearing it forgets a picked scope.
    @State private var scope = SearchScope.initial
    /// The messages found, once typing paused.
    @State private var found = MessageResults()
    /// The highlighted row, which Return opens.
    @State private var active = 0
    @State private var resuming: HistoryEntry?
    @FocusState private var focused: Bool

    init(query: String = "") {
        _query = State(initialValue: query)
    }

    /// What the sheet offers, in order: chats and projects, messages, ended conversations.
    private enum Option: Identifiable {
        case choice(SearchChoice)
        case hit(SearchHit)
        case resume(HistoryEntry)

        var id: String {
            switch self {
            case .choice(let choice): choice.id
            case .hit(let hit): "hit:\(hit.topic ?? ""):\(hit.id)"
            case .resume(let entry): "resume:\(entry.id)"
            }
        }
    }

    private var searching: Bool { ChatState.searchable(query) }
    private var titles: Bool { !searching || scope.findsTitles || model.simple }

    /// The chats and projects by name, ranked as the web ranks them.
    private var named: [SearchChoice] {
        guard titles else { return [] }
        let listing = model.listing
        let tree = listing.tree(filter: "", exited: true, starting: model.resumingTopics)
            .withProjects(
                model.sandboxProjects[""] ?? [], jobs: model.jobs, groups: listing.groups,
                received: Set((model.shares?.received ?? []).compactMap(\.group)), filter: "", chatGroups: listing.chatGroups)
        return Switcher.ranked(
            Switcher.choices(tree, listing: listing), query: query, visits: model.visits, current: model.currentVisit)
    }

    private var hits: [SearchHit] {
        searching && scope.findsMessages && !model.simple ? found.hits : []
    }

    /// Ended conversations without a chat, ready to resume; one whose chat is listed is found as its chat.
    private var exited: [HistoryEntry] {
        guard searching && titles else { return [] }
        return Switcher.resumable(model.history, query: query) { model.listing.topics[$0] != nil }
    }

    private var options: [Option] {
        named.map(Option.choice) + hits.map(Option.hit) + exited.map(Option.resume)
    }

    var body: some View {
        let options = options
        let named = options.filter { if case .choice = $0 { true } else { false } }
        let hits = options.filter { if case .hit = $0 { true } else { false } }
        let exited = options.filter { if case .resume = $0 { true } else { false } }
        NavigationStack {
            ScrollViewReader { scroller in
                List {
                    Group {
                        if !query.isEmpty && !model.simple {
                            Picker("Search in", selection: $scope) {
                                ForEach(SearchScope.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                            }
                            .pickerStyle(.segmented)
                            .listRowSeparator(.hidden)
                            .accessibilityIdentifier("search-scope")
                        }
                        ForEach(Array(named.enumerated()), id: \.element.id) { index, option in
                            row(option, at: index)
                        }
                        if !hits.isEmpty {
                            Section {
                                ForEach(Array(hits.enumerated()), id: \.element.id) { index, option in
                                    row(option, at: named.count + index)
                                }
                            } header: {
                                label("Messages")
                            }
                        }
                        if !exited.isEmpty {
                            Section {
                                ForEach(Array(exited.enumerated()), id: \.element.id) { index, option in
                                    row(option, at: named.count + hits.count + index)
                                }
                            } header: {
                                label("Exited")
                            }
                        }
                        if options.isEmpty {
                            Text(busy ? "Searching…" : model.listing.topics.isEmpty && query.isEmpty ? "No chats yet." : "Nothing matches.")
                                .font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.muted)
                                .listRowSeparator(.hidden)
                                .accessibilityIdentifier("search-none")
                        }
                    }
                    .quietListRows()
                }
                .listStyle(.plain)
                .quietListSurface()
                .listSectionSpacing(0)
                .environment(\.defaultMinListHeaderHeight, 0)
                .environment(\.defaultMinListRowHeight, 0)
                .onChange(of: active) { _, index in
                    if options.indices.contains(index) { withAnimation { scroller.scrollTo(options[index].id) } }
                }
            }
            .safeAreaInset(edge: .top, spacing: 0) { field(options) }
            .navigationTitle("Search")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }.accessibilityIdentifier("search-close")
                }
            }
        }
        .accessibilityIdentifier("search-sheet")
        .presentationDetents([.large])
        .onAppear { focused = true }
        .onChange(of: query) { _, text in
            active = 0
            if text.isEmpty { scope = .initial }
        }
        .onChange(of: scope) { _, _ in
            active = 0
            focused = true
        }
        .task(id: MessageSearch(query: query, scope: model.simple ? .titles : scope)) {
            // Messages wait for a pause in typing, away from the main actor; a newer query cancels them.
            if let results = await model.state.messageResults(query, scope: model.simple ? .titles : scope) { found = results }
        }
        .task {
            // Which harness each chat runs comes from the history, as do ended conversations.
            if model.history.isEmpty { await model.refreshHistory() }
        }
        .confirmationDialog(
            "Resume \(resuming?.title ?? "")?", isPresented: Binding(get: { resuming != nil }, set: { if !$0 { resuming = nil } }),
            titleVisibility: .visible
        ) {
            if let entry = resuming {
                Button("Resume") {
                    dismiss()
                    Task { _ = await model.resume(entry) }
                }
            }
        } message: {
            Text(model.resumeWording(resuming?.project))
        }
    }

    /// Messages are being searched, or the history read, for what is typed.
    private var busy: Bool {
        (searching && scope.findsMessages && !model.simple && found.query != query)
            || (searching && titles && model.history.isEmpty && model.isOnline)
    }

    /// The field, focused as the sheet opens; the arrows choose and Return opens.
    private func field(_ options: [Option]) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(Quiet.muted)
            TextField(model.simple ? "Chats and projects" : scope == .messages ? "Messages" : "Chats, projects, messages", text: $query)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.go)
                .focused($focused)
                .onSubmit { if options.indices.contains(active) { open(options[active]) } }
                .onKeyPress(.downArrow) {
                    if !options.isEmpty { active = (active + 1) % options.count }
                    return .handled
                }
                .onKeyPress(.upArrow) {
                    if !options.isEmpty { active = (active + options.count - 1) % options.count }
                    return .handled
                }
                .onKeyPress(.escape) {
                    dismiss()
                    return .handled
                }
                .accessibilityIdentifier("search-field")
            if !query.isEmpty {
                Button { query = "" } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(Quiet.faint)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            }
        }
        .font(.body)
        .padding(.horizontal, 10)
        .frame(minHeight: 38)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .padding(.horizontal, Quiet.Metrics.gutter)
        .padding(.vertical, 8)
        .background(Quiet.paper)
    }

    private func label(_ title: String) -> some View {
        SectionLabel(title: title) { EmptyView() }
            .padding(.bottom, 4)
            .quietHeaderSurface()
    }

    @ViewBuilder
    private func row(_ option: Option, at index: Int) -> some View {
        Button { open(option) } label: {
            Group {
                switch option {
                case .choice(let choice): SearchChoiceRow(choice: choice, provider: provider(choice))
                case .hit(let hit): SearchHitRow(hit: hit, query: found.query).padding(.vertical, Quiet.Metrics.rowPad)
                case .resume(let entry): HistoryRow(entry: entry)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .listRowInsets(TopicRow.insets)
        .listRowBackground(index == active ? Quiet.paper2 : Color.clear)
        .id(option.id)
        .accessibilityIdentifier("search-option-\(option.id)")
        .accessibilityAddTraits(index == active ? .isSelected : [])
    }

    /// The harness a chat runs, as the history names it; none in Simple.
    private func provider(_ choice: SearchChoice) -> String {
        guard !model.simple, case .chat(let topic) = choice.kind else { return "" }
        return model.history.first { $0.topic == topic.id }?.provider ?? ""
    }

    private func open(_ option: Option) {
        switch option {
        case .resume(let entry):
            // An ended conversation asks before it resumes.
            resuming = entry
        case .hit(let hit):
            dismiss()
            model.show(.topic(hit.topic))
        case .choice(let choice):
            dismiss()
            switch choice.kind {
            case .chat(let topic): model.show(.topic(topic.id))
            case .project: model.show(.project(choice.title))
            }
        }
    }
}

/// A chat or project as the search lists it: its mark, its name, where it
/// runs, its team, and its state.
struct SearchChoiceRow: View {
    @Environment(AppModel.self) private var model
    var choice: SearchChoice
    var provider: String

    var body: some View {
        HStack(alignment: .center, spacing: Quiet.Metrics.markGap) {
            switch choice.kind {
            case .chat(let topic):
                let state = model.simple ? SimpleState.shown(model.shownState(topic)) : model.shownState(topic)
                RowMark(
                    state: state, symbol: topic.master ? "crown.fill" : nil, picture: topic.rowPicture, dimmed: choice.exited, bare: true)
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    HStack(spacing: 6) {
                        Text(choice.title).font(Quiet.Fonts.rowTitle).lineLimit(1)
                            .foregroundStyle(choice.exited ? Quiet.muted : Quiet.ink)
                        MutedMark(topic: topic)
                        Spacer(minLength: 4)
                        Text(state.label).font(Quiet.Fonts.meta).foregroundStyle(state.tone).lineLimit(1).fixedSize()
                    }
                    HStack(spacing: 6) {
                        TeamTagMark(topic: topic, part: .manager, followed: true)
                        ProjectMeta(
                            project: topic.master ? "Master" : choice.project ?? "Other",
                            color: choice.project.flatMap { model.projectColor($0) }, provider: provider)
                        TeamTagMark(topic: topic, part: .member, separated: true)
                    }
                    .font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                }
            case .project(let agents):
                let color = model.projectColor(choice.title)
                RowMark(
                    state: nil, symbol: "folder.fill", tint: color.map(Quiet.project), tile: color.map(Quiet.tile))
                VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                    HStack(spacing: 6) {
                        Text(choice.title).font(Quiet.Fonts.rowTitle).lineLimit(1).foregroundStyle(Quiet.ink)
                        Spacer(minLength: 4)
                        Text(agents == 1 ? "1 agent" : "\(agents) agents").font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.muted).fixedSize()
                    }
                    Text("Project").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                }
            }
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .accessibilityElement(children: .combine)
    }
}
