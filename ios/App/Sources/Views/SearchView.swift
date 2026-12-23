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
    /// What it offers but the messages.
    @State private var offered = WorkedOut<Asked, Offered>()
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
    private var titles: Bool { !searching || scope.findsTitles }

    private struct Asked: Equatable {
        var chats: Listing.Shown, resuming: Set<String>, history: [HistoryEntry]
        var visits: [String: Int64], current: String?
        var query: String, titles: Bool, searching: Bool
    }

    private struct Offered {
        /// The chats and projects by name, ranked as the web ranks them.
        var named: [Option] = []
        /// Ended conversations without a chat, ready to resume; one whose chat is listed is found as its chat.
        var ended: [Option] = []

        init(_ asked: Asked) {
            guard asked.titles else { return }
            let listing = asked.chats.listing
            let choices = Switcher.choices(listing.tree(starting: asked.resuming), listing: listing)
            named = Switcher.ranked(choices, query: asked.query, visits: asked.visits, current: asked.current).map(Option.choice)
            guard asked.searching else { return }
            ended = Switcher.resumable(asked.history, query: asked.query) { listing.topics[$0] != nil }.map(Option.resume)
        }
    }

    private var hits: [SearchHit] {
        searching && scope.findsMessages ? found.hits : []
    }

    var body: some View {
        let asked = Asked(
            chats: model.listing.shown, resuming: model.resumingTopics, history: model.history, visits: model.visits,
            current: model.currentVisit, query: query, titles: titles, searching: searching)
        let offered = offered(asked, Offered.init)
        let (named, hits, exited) = (offered.named, hits.map(Option.hit), offered.ended)
        let options = named + hits + exited
        NavigationStack {
            ScrollViewReader { scroller in
                List {
                    Group {
                        if !query.isEmpty {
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
                                label("Ended")
                            }
                        }
                        if options.isEmpty {
                            Group {
                                if busy {
                                    Text("Searching…").secondFont().foregroundStyle(Quiet.muted)
                                } else {
                                    EmptyState(
                                        query.isEmpty && model.listing.topics.isEmpty ? "No chats yet" : "No matches",
                                        query.isEmpty ? nil : "Nothing matches “\(query)”.", among: true)
                                }
                            }
                            .listRowSeparator(.hidden)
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
        .task(id: MessageSearch(query: query, scope: scope)) {
            // Messages wait for a pause in typing, away from the main actor; a newer query cancels them.
            // Taken apart from the state, so the search never holds its engine box.
            let search = model.state.messageSearch
            if let results = await search.results(query, scope: scope) { found = results }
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
            Text(model.resumeWording(resuming?.projectTitle))
        }
    }

    /// Messages are being searched, or the history read, for what is typed.
    private var busy: Bool {
        (searching && scope.findsMessages && found.query != query)
            || (searching && titles && model.history.isEmpty && model.isOnline)
    }

    /// The field, focused as the sheet opens; the arrows choose and Return opens.
    private func field(_ options: [Option]) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(Quiet.muted)
            TextField(scope == .messages ? "Messages" : "Chats, projects, messages", text: $query)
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
                    Image(systemName: "xmark.circle.fill").foregroundStyle(Quiet.faint).tapArea(above: 12, below: 12, sides: 12)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            }
        }
        .font(.body)
        .padding(.horizontal, 10)
        .frame(minHeight: 38)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
        .padding(.horizontal, Quiet.Metrics.side)
        .padding(.vertical, 8)
        // The room around the text writes too.
        .contentShape(Rectangle())
        .onTapGesture { focused = true }
        .background(Quiet.paper)
    }

    private func label(_ title: String) -> some View {
        ListLabel(title).padding(.top, Quiet.Metrics.labelAbove).quietHeaderSurface()
    }

    @ViewBuilder
    private func row(_ option: Option, at index: Int) -> some View {
        Button { open(option) } label: {
            Group {
                switch option {
                case .choice(let choice): SearchChoiceRow(choice: choice, provider: provider(choice))
                case .hit(let hit): SearchHitRow(hit: hit, query: found.query).padding(.vertical, Quiet.Metrics.rowPad).rowRule(leading: 0)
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

    /// The harness a chat runs, as the history names it.
    private func provider(_ choice: SearchChoice) -> String {
        guard case .chat(let topic) = choice.kind else { return "" }
        return model.historyProvider(for: topic.id) ?? ""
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

/// A chat or project as the search lists it: a chat with its state, where it runs and its manager, a project with
/// how many agents it has.
struct SearchChoiceRow: View {
    @Environment(AppModel.self) private var model
    var choice: SearchChoice
    var provider: String

    var body: some View {
        Group {
            switch choice.kind {
            case .chat(let topic):
                let state = model.headState(topic)
                AgentRow(topic: topic, title: choice.title, state: state, provider: provider.isEmpty ? nil : provider) {
                    if topic.muted { MutedMark(topic: topic.id) }
                    // Out of reach, its place says why.
                    if state != .unknown { Text(state.label).font(Quiet.Fonts.meta).foregroundStyle(Quiet.toneInk(state)).lineLimit(1).fixedSize() }
                } detail: {}
            case .project(let agents):
                HStack(spacing: Quiet.Metrics.iconGap) {
                    ColumnIcon("folder")
                    Text(choice.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                    Spacer(minLength: 4)
                    Text(agents == 1 ? "1 agent" : "\(agents) agents").font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).fixedSize()
                }
            }
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .rowRule()
        .accessibilityElement(children: .combine)
    }
}
