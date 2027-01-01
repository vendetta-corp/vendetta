import VendettaKit
import SwiftUI
import UIKit

/// Vendetta's activity history, like the TUI's: live agents first, then exited
/// conversations newest first, and the muted agents below them in the same
/// order. Live ones open their chat; exited ones resume.
struct HistoryList: View {
    @Environment(AppModel.self) private var model
    var query: String
    @State private var resuming: HistoryEntry?
    @State private var deleting: AgentDeletion?
    @State private var worked = WorkedOut<From, (HistorySections, projects: [String])>()

    /// What the sections are worked out from.
    private struct From: Equatable {
        var history: [HistoryEntry], chats: Listing.Shown, resuming: Set<String>, query: String
    }

    var body: some View {
        // The unmuted on top; the muted below, as the owner cares less how they go.
        let (sections, projects) = worked(
            From(history: model.history, chats: model.listing.shown, resuming: model.resumingConversations, query: query)
        ) {
            let sections = model.historySections($0.query)
            return (sections, Set((sections.live + sections.muted.filter { !$0.exited }).map(\.project)).sorted())
        }
        let live = sections.live, exited = sections.ended, muted = sections.muted
        List {
            if !model.historyLoaded && model.history.isEmpty {
                Section { ForEach(0..<5, id: \.self) { _ in SkeletonRow() } }.quietListRows()
            } else if let error = model.historyError, model.history.isEmpty {
                EmptyState("History unavailable", error).aloneInScroll().quietListRows()
            } else if sections.isEmpty, !model.history.isEmpty {
                EmptyState("No matches", "Nothing in history matches “\(query)”.").aloneInScroll().quietListRows()
            } else if model.history.isEmpty {
                EmptyState("No history yet", "Conversations appear here once Vendetta sees them.").aloneInScroll().quietListRows()
            }
            Group {
                if !live.isEmpty {
                    Section { ForEach(live) { row($0) } } header: { header("Live", count: live.count) }
                }
                if !exited.isEmpty {
                    Section { ForEach(exited) { row($0) } } header: { header("Ended", count: exited.count) }
                }
                if !muted.isEmpty {
                    Section { ForEach(muted) { row($0) } } header: { header("Muted", count: muted.count) }
                        .accessibilityIdentifier("history-muted")
                }
            }
            .quietListRows()
        }
        .listStyle(.plain)
        .quietListSurface()
        // As dense as the chat list: headers sit right on their rows.
        .listSectionSpacing(0)
        .environment(\.defaultMinListHeaderHeight, 0)
        .environment(\.defaultMinListRowHeight, 0)
        .refreshable {
            await model.refreshHistory()
        }
        .task(id: model.link == .online) {
            // Opened before the connection, as at launch, it waits for it; once loaded,
            // pull-to-refresh and historySoon keep it current without refetching on every flip.
            guard model.link == .online, !model.historyLoaded || model.historyError != nil else { return }
            await model.refreshHistory()
        }
        // The board gives each project its colour; read it when one shown has none.
        .task(id: "\(model.link == .online)|\(projects)") { await model.readColors(for: projects) }
        .confirmationDialog(
            "Resume \(resuming?.title ?? "")?", isPresented: Binding(get: { resuming != nil }, set: { if !$0 { resuming = nil } }),
            titleVisibility: .visible
        ) {
            if let entry = resuming {
                Button("Resume") { Task { await model.resume(entry) } }
            }
        } message: {
            Text(model.resumeWording(resuming?.projectTitle))
        }
        .confirmationDialog(
            deleting.map { AgentDeletion.question([$0]) } ?? "",
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }), titleVisibility: .visible
        ) {
            if let deletion = deleting {
                Button("Delete", role: .destructive) { Task { await model.delete([deletion]) } }
            }
        } message: {
            Text(AgentDeletion.message(deleting.map { [$0] } ?? []))
        }
    }

    /// A conversation to keep: one with a key, or a chat here; never the Master's.
    private func canKeep(_ entry: HistoryEntry) -> Bool {
        let chat = entry.topic.flatMap { model.listing.topics[$0] }
        if chat?.master == true { return false }
        return chat != nil || !entry.conversationKey.isEmpty
    }

    private func askToDelete(_ entry: HistoryEntry) {
        deleting = AgentDeletion(entry: entry)
    }

    /// A quiet section label, like the chat list's project headers.
    private func header(_ title: String, count: Int) -> some View {
        ListLabel(title, count: count).padding(.top, Quiet.Metrics.labelAbove).quietHeaderSurface()
    }

    private func row(_ entry: HistoryEntry) -> some View {
        // One this device is resuming opens its chat, if any, rather than resuming again.
        let exited = model.shownState(entry) == .exited
        return Button {
            if let topic = entry.topic, model.listing.topics[topic] != nil, !exited {
                model.show(.topic(topic))
            } else if exited {
                resuming = entry
            } else if let topic = entry.topic, model.listing.topics[topic] != nil {
                model.show(.topic(topic))
            }
        } label: {
            HistoryRow(entry: entry)
        }
        .buttonStyle(.plain)
        .listRowInsets(TopicRow.insets)
        .swipeActions(edge: .trailing) {
            if exited {
                Button { resuming = entry } label: { Label("Resume", systemImage: "play.fill") }.tint(Quiet.live)
                Button { askToDelete(entry) } label: { Label("Delete", systemImage: "trash") }.tint(Quiet.alarm)
            }
            if canKeep(entry) {
                let kept = model.shown(entry).kept
                Button { Task { await model.setKept(entry, !kept) } } label: {
                    kept ? Label("Don't keep", systemImage: "bookmark.slash") : Label("Keep", systemImage: "bookmark")
                }
                .tint(Quiet.muted)
            }
        }
        .contextMenu {
            if exited {
                Button { resuming = entry } label: { Label("Resume", systemImage: "play.fill") }
            }
            if let topic = entry.topic, model.listing.topics[topic] != nil {
                Button { model.show(.topic(topic)) } label: { Label("Open chat", systemImage: "bubble.left") }
            }
            ManagerMenuItems(topic: entry.topic.flatMap { model.listing.topics[$0] })
            if canKeep(entry) {
                let kept = model.shown(entry).kept
                Button { Task { await model.setKept(entry, !kept) } } label: {
                    kept ? Label("Don't keep", systemImage: "bookmark.slash") : Label("Keep", systemImage: "bookmark")
                }
                .disabled(model.keeping.contains(model.keepKey(entry)) || model.deletingAgents.contains(entry.id))
                .accessibilityIdentifier("history-keep")
            }
            if exited {
                Button(role: .destructive) { askToDelete(entry) } label: { Label("Delete…", systemImage: "trash") }
            }
        }
    }
}

struct HistoryRow: View {
    @Environment(AppModel.self) private var model
    let entry: HistoryEntry
    /// On its project's own screen, which names it.
    var inProject = false

    var body: some View {
        let state = model.shownState(entry)
        let exited = state == .exited
        let entry = model.shown(entry)
        let topic = entry.topic.flatMap { model.listing.topics[$0] }
        AgentRow(
            topic: topic, title: entry.title, state: state, picture: entry.picture,
            place: entry.place.filter { !inProject || $0.kind != .project }, provider: entry.provider
        ) {
            if entry.muted { MutedMark() }
            KeptMark(kept: entry.kept, ephemeral: entry.ephemeral)
            if model.keeping.contains(model.keepKey(entry)) {
                Spinner(color: Quiet.muted, lineWidth: 1.5).symbolFrame(11)
                    .accessibilityLabel(RowLook.words.keeping(kept: entry.kept))
            }
        } trailing: {
            // One still starting has none yet.
            let active = model.active(entry)
            if active.timeIntervalSince1970 > 0 {
                TimelineView(.periodic(from: .now, by: 60)) { context in
                    Text(Spans.ago(active, now: context.date))
                        .font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).fixedSize()
                }
            }
        } detail: {
            DeletesIn(deletesMs: entry.deletesMs, font: Quiet.Fonts.time)
            if model.deletingAgents.contains(entry.id) {
                Spinner(color: Quiet.alarm, lineWidth: 1.5).symbolFrame(13)
                    .accessibilityLabel(RowLook.words.deleting)
            } else if exited {
                Text("Resume").fontWeight(.medium).foregroundStyle(Quiet.ink2)
            }
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .rowRule()
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityValue(state.label)
        .accessibilityHint(exited ? "Resumes this conversation" : "Opens its chat")
    }
}

/// Starts an agent in any project, including ones without agents right now,
/// or a manager: an agent with a team of others and the owner's request.
/// The projects come first, most recently used first and searched from the bar
/// that always shows, then its host and what it runs on.
struct NewAgentSheet: View {
    enum Kind: String, CaseIterable, Identifiable {
        case agent = "Agent", manager = "Manager"
        /// Several agents in one chat, which New chat alone makes.
        case group = "Group"
        var id: Self { self }
    }

    @Environment(AppModel.self) private var model
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var typeSize
    var project: String?
    /// Called once the agent is on its way.
    var started: () -> Void
    @State private var kind: Kind
    /// A new manager's team, by chat.
    @State private var team: [String]
    /// What the owner asks a new manager to do.
    @State private var request = ""
    /// What it starts with, as picked.
    @State private var form = NewAgentForm(elseChats: false)
    @State private var pickingPlace = false
    @State private var query = ""
    /// The projects the query finds, found as either changes.
    @State private var search = ProjectSearch()
    @State private var typingModel = false
    /// The model being typed is the team's, not the agent's own.
    @State private var typingTeam = false
    @State private var typedModel = TypedModel()
    /// The projects show past the first few once asked.
    @State private var allProjects = false
    /// Opened from a project, the sheet offers it alone until asked for others.
    @State private var otherProjects: Bool
    private let here: Bool
    /// The project and team it opened on.
    private let opened: [String?]
    @State private var starting: String?

    /// What the sheet held as a link closed it.
    private struct Draft {
        static let form = "new manager"
        var request: String
        var kind: Kind
        var team: [String]
        var form: NewAgentForm
        var opened: [String?]
    }

    /// The projects the list shows before "Show all".
    static let firstProjects = 5

    /// `manager` opens on Manager with `members` as its team.
    /// `here` opens it from that project, which it offers alone.
    init(
        project: String? = nil, manager: Bool = false, members: [String] = [], here: Bool = false,
        started: @escaping () -> Void = {}
    ) {
        self.project = project
        self.started = started
        self.here = here && project != nil
        opened = [project] + members
        _otherProjects = State(initialValue: !(here && project != nil))
        _kind = State(initialValue: manager ? .manager : .agent)
        _team = State(initialValue: members)
    }

    var body: some View {
        let managing = kind == .manager
        NavigationStack {
            List {
                Group { advanced(managing: managing) }.quietFormRows()
            }
            .quietForm()
            .listSectionSpacing(.compact)
            .scrollDismissesKeyboard(.interactively)
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search projects")
            .onChange(of: query, initial: true) { search.query = query }
            .onChange(of: form.known.projects, initial: true) { search.projects = form.known.projects }
            .navigationTitle(managing ? "New manager" : "New agent")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                // A manager always waits for Start; an agent does when its project was named,
                // or once a project that asks where is chosen.
                if picking {
                    ToolbarItem(placement: .confirmationAction) {
                        let session = form.project
                        Button {
                            guard let session else { return }
                            start(session)
                        } label: {
                            if starting != nil { ProgressView() } else { Text("Start") }
                        }
                        .fontWeight(.semibold)
                        .disabled(form.shown.refused != nil || starting != nil)
                        .accessibilityLabel(session.map { "Start the \(managing ? "manager" : "agent") in \($0.name)" } ?? "Start")
                        .accessibilityIdentifier(managing ? "start-manager" : "start-agent")
                    }
                }
            }
            .onChange(of: model.newAgentKnown, initial: true) { _, known in form.know(known) }
            .onChange(of: kind, initial: true) { form.manager = kind == .manager }
            .modifier(TypesModel(
                title: typingTeam ? "Other team model" : "Other model", harness: model.harnessName(form.shown.runs),
                typed: $typedModel, isPresented: $typingModel
            ) { typed in
                if typingTeam { form.teamPick.model = typed } else { form.agentPick.model = typed }
            })
            .task {
                // A manager starts where the first of its team runs, unless a project was named.
                if let kept = model.forms.take(Draft.form, as: Draft.self), restore(kept) {
                } else if let from = project ?? team.first.flatMap({ model.listing.topics[$0] }).map(model.listing.projectName) {
                    form.open(from: from)
                }
                await model.refreshProjects()
            }
            .sheet(isPresented: $pickingPlace) {
                PlacePickerSheet(form: form) { form.pick(place: $0) }.presentationDetents([.medium, .large])
            }
            .keepsDraft(Draft.form) {
                request.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    ? nil : Draft(request: request, kind: kind, team: team, form: form, opened: opened)
            }
        }
    }

    /// The words come back whatever it opens on; the rest only where it opened as before.
    private func restore(_ kept: Draft) -> Bool {
        request = kept.request
        guard kept.opened == opened else { return false }
        (kind, team, form) = (kept.kind, kept.team, kept.form)
        form.know(model.newAgentKnown)
        return true
    }

    /// The sheet's sections: type, project, host, what it runs on, and a manager's request and team.
    @ViewBuilder
    private func advanced(managing: Bool) -> some View {
        Section {
            Picker("Type", selection: $kind) {
                ForEach([Kind.agent, .manager]) { Text($0.rawValue).tag($0) }
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("new-agent-type")
            .listRowBackground(Color.clear)
            .listRowInsets(EdgeInsets(top: 0, leading: 0, bottom: 8, trailing: 0))
        }
        projectSection
        placeSection
        Section {
            launchChoices
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets())
        }
        if managing {
            Section {
                TextField("What should the team get done? Optional.", text: $request, axis: .vertical)
                    .lineLimit(3...8)
                    .accessibilityIdentifier("manager-request")
            } header: {
                ListLabel("Request")
            }
            Section {
                if team.isEmpty {
                    Text(NewAgentForm.words.teamEmpty).foregroundStyle(Quiet.ink2)
                }
                ForEach(team, id: \.self) { member($0) }
                    .onDelete { team.remove(atOffsets: $0) }
            } header: {
                ListLabel("Team", count: team.count)
            }
            Section {
                teamChoices
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets())
            } footer: {
                Text(
                    "A manager runs other agents in its project for you, with standing instructions like the Master's and your request. "
                        + "The agents it starts run on the team model and effort unless it picks others.")
            }
        }
    }

    /// A project is chosen for a manager, for an agent whose project was named, and once one that asks where is chosen.
    private var picking: Bool { kind == .manager || project != nil || form.project?.offersPlaces == true }

    /// The computer the chosen project's agent starts on, which opens the
    /// project's places where it has several.
    @ViewBuilder
    private var placeSection: some View {
        if form.project != nil {
            Section {
                HostRow(form: form) { pickingPlace = true }.disabled(starting != nil)
                RunNameField(form: $form, row: true).disabled(starting != nil)
            } header: {
                ListLabel("Host")
            }
        }
    }

    /// Provider, model, and effort, side by side so the projects stay in view.
    @ViewBuilder
    private var launchChoices: some View {
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(spacing: 8)) : AnyLayout(HStackLayout(alignment: .top, spacing: 8))
        layout {
            LaunchChoice(
                title: "Harness", value: model.harnessWords(form),
                provider: form.shown.runs, id: "new-agent-provider"
            ) {
                HarnessItems(form: $form)
            }
            .id(model.logos.generation)
            .task(id: model.harnesses) { model.logos.want(model.harnesses.launchable, dark: scheme == .dark) }
            if form.shown.logins.count > 1 {
                LoginChoice(form: $form) { value, items in
                    LaunchChoice(title: "Login", value: value, id: "new-agent-login") { items }
                }
            }
        }
        if !form.shown.notes.isEmpty {
            VStack(alignment: .leading, spacing: 2) {
                ForEach(form.shown.notes, id: \.self) { Text($0) }
            }
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.ink2)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 4)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("new-agent-placement")
        }
        if form.reading {
            layout {
                LaunchChoiceWords(title: "Model", value: "…").readingChoice("Model")
                LaunchChoiceWords(title: "Effort", value: "…").readingChoice("Effort")
            }
        }
        if !form.reading, let choices = form.choices {
            layout {
                if let models = form.models(choices) {
                    ModelChoice(title: "Model", id: "new-agent-model", menu: models, pick: { form.agentPick.model = $0 }) {
                        typeModel(form.agentPick.model, of: choices, team: false)
                    }
                }
                if let efforts = form.efforts() {
                    EffortChoice(title: "Effort", id: "new-agent-effort", menu: efforts) { form.agentPick.effort = $0 }
                }
            }
        }
        HeadlessChoice(form: $form).disabled(starting != nil)
    }

    /// A new manager's team model and effort for the provider chosen above,
    /// each unset showing the config's.
    @ViewBuilder
    private var teamChoices: some View {
        if let choices = form.choices {
            let layout = typeSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(spacing: 8)) : AnyLayout(HStackLayout(alignment: .top, spacing: 8))
            layout {
                if let models = form.models(choices, team: true) {
                    ModelChoice(title: "Team model", id: "new-agent-team-model", menu: models, pick: { form.teamPick.model = $0 }) {
                        typeModel(form.teamPick.model, of: choices, team: true)
                    }
                }
                if let efforts = form.efforts(team: true) {
                    EffortChoice(title: "Team effort", id: "new-agent-team-effort", menu: efforts) { form.teamPick.effort = $0 }
                }
            }
        }
    }

    /// Asks for a model the provider does not suggest, starting from one typed before.
    private func typeModel(_ current: String?, of choices: LaunchChoices, team: Bool) {
        typedModel.text = current.flatMap { choices.suggests($0) ? nil : $0 } ?? ""
        typingTeam = team
        typingModel = true
    }

    /// The projects, best matches first while searching, else most recently
    /// used first with a named project at the top. An agent starts at a tap,
    /// or Start starts it in the named project; a manager's project is chosen,
    /// and Start starts it.
    @ViewBuilder
    private var projectSection: some View {
        let managing = kind == .manager
        let live = model.listing.roll.live
        let found: [ProjectSession] = {
            let found = search.found
            // From a project: that one alone, unless the owner looks further.
            if !otherProjects, query.isEmpty, let project, let named = found.first(where: { $0.title == project }) {
                return [named]
            }
            guard query.isEmpty, let project, let named = found.firstIndex(where: { $0.title == project }) else { return found }
            var ordered = found
            ordered.insert(ordered.remove(at: named), at: 0)
            return ordered
        }()
        // What it runs on follows, so the list starts short.
        let short = query.isEmpty && !allProjects && found.count > Self.firstProjects + 1
        let shown: [ProjectSession] = {
            guard short else { return found }
            var first = Array(found.prefix(Self.firstProjects))
            if let picked = found.first(where: { $0.id == form.project?.id }), !first.contains(picked) { first.append(picked) }
            return first
        }()
        Section {
            // Chats needs no list; the server's projects follow it once listed.
            if !model.projectsLoaded && query.trimmingCharacters(in: .whitespaces).isEmpty {
                if let error = model.projectsError {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(error).foregroundStyle(Quiet.ink2)
                        Button("Try again") { Task { await model.refreshProjects() } }
                    }
                    .accessibilityIdentifier("new-agent-projects-error")
                } else {
                    ProgressView().frame(maxWidth: .infinity)
                }
            } else if found.isEmpty {
                Text("No project matches “\(query.trimmingCharacters(in: .whitespaces))”.")
                    .foregroundStyle(Quiet.ink2)
            }
            ForEach(shown) { session in
                // A tap picks it, or starts an agent there where there is nothing to choose.
                let picks = managing || session.offersPlaces
                let row = form.rows[session.id]
                let refused = picks ? row?.noPick : row?.noStart
                let chosen = picking && form.project?.id == session.id
                Button {
                    if picks {
                        Haptics.select()
                        form.pick(project: session)
                    } else {
                        start(session)
                    }
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "folder").font(.system(size: 16)).foregroundStyle(refused == nil ? Quiet.ink2 : Quiet.faint)
                            .frame(width: Quiet.Metrics.icon)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(session.name).font(Quiet.Fonts.rowTitle).foregroundStyle(refused == nil ? Quiet.ink : Quiet.muted).lineLimit(1)
                            Text(refused ?? row?.line ?? "")
                                .font(Quiet.Fonts.meta).foregroundStyle(refused == nil ? Quiet.ink2 : Quiet.muted)
                                .lineLimit(refused == nil ? 1 : nil)
                        }
                        Spacer(minLength: 4)
                        if let count = live[session.title], count > 0 {
                            Text(count == 1 ? "1 agent" : "\(count) agents")
                                .font(Quiet.Fonts.time)
                                .foregroundStyle(Quiet.ink2)
                        }
                        if starting == session.id && !managing {
                            ProgressView()
                        } else if here && !managing && session.title == project && !session.offersPlaces && refused == nil {
                            Text("Start").font(Quiet.Fonts.rowTitleUnread).foregroundStyle(Quiet.ink)
                        } else if chosen {
                            Image(systemName: "checkmark").font(.system(size: 15, weight: .semibold)).foregroundStyle(Quiet.ink)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .disabled(starting != nil || refused != nil)
                .accessibilityAddTraits(chosen ? .isSelected : [])
                .accessibilityHint(picks ? "Chooses this project" : "Starts an agent in this project")
                .accessibilityIdentifier("new-agent-project-\(session.id)")
            }
            if !otherProjects && query.isEmpty {
                Button {
                    Haptics.select()
                    withAnimation(.snappy) { otherProjects = true }
                } label: {
                    Label("Another project…", systemImage: "folder")
                        .font(Quiet.Fonts.rowTitle)
                }
                .accessibilityIdentifier("new-agent-other-projects")
            }
            if short {
                Button {
                    Haptics.select()
                    withAnimation(.snappy) { allProjects = true }
                } label: {
                    Label("Show all \(found.count) projects", systemImage: "chevron.down")
                        .font(Quiet.Fonts.rowTitle)
                }
                .accessibilityIdentifier("new-agent-all-projects")
            }
        } header: {
            let named = form.project?.name
            if managing {
                ListLabel("Project · \(named ?? "choose one")")
            } else if !otherProjects && query.isEmpty {
                ListLabel("Project")
            } else if picking, let named {
                ListLabel(query.isEmpty ? "Project · \(named), or tap another" : "Project")
            } else {
                ListLabel(query.isEmpty ? "Project · tap to start" : "Project")
            }
        }
    }

    private func member(_ id: String) -> some View {
        let topic = model.listing.topics[id]
        let title = model.listing.displayName(id)
        return HStack(spacing: 12) {
            if let topic {
                AgentRow(topic: topic, title: title) { EmptyView() }
            } else {
                Text(title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
            }
            Spacer(minLength: 4)
            Button {
                Haptics.select()
                withAnimation(.quietMotion) { team.removeAll { $0 == id } }
            } label: {
                Image(systemName: "minus.circle.fill").font(.title3).foregroundStyle(Quiet.alarm)
            }
            .buttonStyle(.borderless)
            .accessibilityLabel("Remove \(title) from the team")
        }
        .accessibilityIdentifier("team-\(id)")
    }

    /// Vendetta answers at once with the new chat, which opens and shows the start; a manager's until it took its brief.
    private func start(_ session: ProjectSession) {
        let form = form.starting(in: session)
        guard starting == nil, form.shown.refused == nil else { return }
        starting = session.id
        let managing = kind == .manager
        let (from, going) = (model.here(), model.forms.send(Draft.form))
        Task {
            let started = await model.startAgent(
                form.create, manager: managing, members: managing ? team : [], task: managing ? request : "", from: from)
            model.forms.settle(going, taken: started)
            guard starting == session.id else { return }
            starting = nil
            if started {
                self.started()
                dismiss()
            }
        }
    }
}

/// The harness a new agent runs on, for a menu: each the form offers, one its place refuses grayed with why.
struct HarnessItems: View {
    @Environment(AppModel.self) private var model
    @Binding var form: NewAgentForm

    var body: some View {
        // A tap on the one shown is a pick too: in a sandbox it may not be the one picked.
        Picker("Harness", selection: Binding(get: { form.shown.provider }, set: { form.pick(provider: $0) })) {
            ForEach(form.shown.harnesses, id: \.id) { harness in
                Group {
                    if harness.id.isEmpty {
                        MenuItemText(title: harness.name, detail: harness.reason)
                    } else {
                        ProviderIcon.item(harness.id, in: model, title: harness.name, detail: harness.reason)
                    }
                }
                .tag(harness.id)
                .disabled(harness.reason != nil)
            }
        }
    }
}

/// The login a new agent runs on, in the menu `menu` makes of the one a start takes
/// and the items: each login the harness can run on, those the
/// place refuses grayed with why.
struct LoginChoice<Menu: View>: View {
    @Binding var form: NewAgentForm
    var menu: (String, AnyView) -> Menu

    var body: some View {
        let taken = form.takenLogin
        menu(taken?.label ?? "None allowed here", AnyView(
            Picker("Login", selection: Binding(get: { taken?.id ?? "" }, set: { form.pick(login: $0) })) {
                ForEach(form.shown.logins) { login in
                    MenuItemText(title: login.label, detail: login.reason).tag(login.id).disabled(!login.allowed)
                }
            }))
    }
}

/// One of a new agent's choices as a compact menu: what it is, above what is chosen.
struct LaunchChoice<Items: View>: View {
    var title: String
    var value: String
    /// A provider whose mark leads the value.
    var provider: String? = nil
    var id: String
    @ViewBuilder var items: Items

    var body: some View {
        Menu {
            items
        } label: {
            LaunchChoiceWords(title: title, value: value, provider: provider)
        }
        .accessibilityLabel(title)
        .accessibilityValue(value)
        .accessibilityIdentifier(id)
    }
}

private struct LaunchChoiceWords: View {
    var title: String
    var value: String
    var provider: String? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(Quiet.Fonts.meta)
                .foregroundStyle(Quiet.muted)
            HStack(spacing: 4) {
                if let provider, !provider.isEmpty { ProviderIcon(provider: provider, size: 14).accessibilityHidden(true) }
                Text(value).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                Image(systemName: "chevron.up.chevron.down").font(.system(size: 10, weight: .semibold)).foregroundStyle(Quiet.muted)
            }
            .font(Quiet.Fonts.rowTitle)
            .foregroundStyle(Quiet.ink)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .contentShape(Rectangle())
    }
}

extension View {
    /// A choice whose values are still being read.
    func readingChoice(_ label: String) -> some View {
        opacity(0.45)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(label)
            .accessibilityValue("Loading")
    }
}

extension AppModel {
    /// The harness a form starts, by name; quiet while that is still being read.
    func harnessWords(_ form: NewAgentForm) -> String {
        form.shown.runs.isEmpty ? (form.shown.settled ? "None here" : "…") : harnessName(form.shown.runs)
    }
}

/// The same, over a sheet that its agent's work draws again: the open menu stays as it is.
private struct SteadyChoice: View {
    var title: String
    var value: String
    var id: String
    var items: () -> [UIMenuElement]

    var body: some View {
        LaunchChoiceWords(title: title, value: value)
            .accessibilityHidden(true)
            .overlay { MenuAsOpened(label: title, hint: "", identifier: id, value: value, items: items) }
    }
}

/// Asks for a model the provider does not suggest, starting from what `typed` holds.
struct TypesModel: ViewModifier {
    let title: String
    let harness: String
    /// The agent it is for, when it is one's own model.
    var topic = ""
    @Binding var typed: TypedModel
    @Binding var isPresented: Bool
    let use: (String) -> Void

    func body(content: Content) -> some View {
        content.modifier(AsksWords(
            title: title, form: "\(title) \(harness) \(topic)", start: typed.text, text: $typed.text, isPresented: $isPresented
        ) {
            TextField("Model", text: $typed.text)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
            Button("Use") { if let typed = typed.model { use(typed) } }
                .disabled(typed.model == nil)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Any model \(harness) takes: one word, as its --model flag names it.")
        })
    }
}

/// A model menu, with Other… to type one.
struct ModelChoice: View {
    var title: String
    var id: String
    var menu: LaunchMenu
    var pick: (String?) -> Void
    var other: () -> Void

    var body: some View {
        SteadyChoice(title: title, value: menu.value, id: id) {
            [UIMenu(options: .displayInline, children: menu.actions(pick)), UIAction("Other…", symbol: "keyboard", run: other)]
        }
    }
}

struct EffortChoice: View {
    var title: String
    var id: String
    var menu: LaunchMenu
    var pick: (String?) -> Void

    var body: some View {
        SteadyChoice(title: title, value: menu.value, id: id) { menu.actions(pick) }
    }
}

extension LaunchMenu {
    @MainActor fileprivate func actions(_ pick: @escaping (String?) -> Void) -> [UIAction] {
        items.map { item in UIAction(title: item.name, state: item.id == selected ? .on : .off) { _ in pick(item.id) } }
    }
}

/// What the agents a manager starts run with, for every provider it can
/// start: each model and effort from the manager's own choices, unset showing
/// the config's. A change sends that provider's whole pair and shows the
/// worker's answer; a refusal says why and shows the old values again.
struct TeamChoicesSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var typeSize
    let topic: String
    @State private var editor = TeamChoiceEditor()
    @State private var failure: String?
    @State private var typingModel = false
    /// The provider whose model is being typed; kept past the alert's closing,
    /// which comes before its button's action.
    @State private var typingFor = ""
    @State private var typedModel = TypedModel()

    var body: some View {
        let name = model.listing.displayName(topic)
        NavigationStack {
            List {
                if editor.saved != nil, let options = model.launchOptions {
                    ForEach(options.providers, id: \.provider) { choices in
                        provider(
                            choices, offered: offer(options, choices.provider, editor.shown(choices.provider).model),
                            last: choices.provider == options.providers.last?.provider, manager: name)
                    }
                } else if let failure {
                    EmptyState("Couldn't read the team's choices", failure).aloneInScroll().quietListRows()
                } else {
                    ProgressView().frame(maxWidth: .infinity).listRowBackground(Color.clear)
                }
            }
            .quietForm()
            .listSectionSpacing(.compact)
            // Below the bar, clear of its buttons; the app's own toasts are under this sheet.
            .overlay(alignment: .top) { ToastView() }
            .navigationTitle("Team model & effort")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    VStack(spacing: 0) {
                        Text("Team model & effort").font(.headline).lineLimit(1).minimumScaleFactor(0.7)
                        if !typeSize.isAccessibilitySize {
                            Text(name).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).lineLimit(1)
                        }
                    }
                    .dynamicTypeSize(...DynamicTypeSize.xLarge)
                    .accessibilityElement(children: .combine)
                }
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
            .modifier(TypesModel(
                title: "Other team model", harness: model.harnessName(typingFor), topic: topic, typed: $typedModel, isPresented: $typingModel
            ) { typed in
                change(typingFor, LaunchPick(model: typed, effort: editor.shown(typingFor).effort))
            })
            .task { await load() }
        }
    }

    /// What a harness offers beside `picked`, and what Default is there: its project's workflows decide that.
    private func offer(_ options: LaunchOptions, _ provider: String, _ picked: String?) -> KitLaunchOffer {
        let project = model.state.topics[topic]?.group.flatMap { model.state.groups[$0] }.flatMap { $0.sharedBy == nil ? $0.name : nil }
        return options.offer(provider, model: picked, team: project ?? "", own: model.ownWorkerName)
    }

    /// One provider's model and effort, side by side; the last says what they are for.
    private func provider(_ choices: LaunchChoices, offered: KitLaunchOffer, last: Bool, manager: String) -> some View {
        let name = choices.provider
        let shown = editor.shown(name)
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(spacing: 8)) : AnyLayout(HStackLayout(alignment: .top, spacing: 8))
        return Section {
            layout {
                if let models = LaunchMenu.models(choices, picked: shown.model, start: offered.default, team: true) {
                    ModelChoice(
                        title: "Model", id: "team-model-\(name)", menu: models,
                        pick: { change(name, LaunchPick(model: $0, effort: editor.shown(name).effort)) }
                    ) {
                        typedModel.text = shown.model.flatMap { choices.suggests($0) ? nil : $0 } ?? ""
                        typingFor = name
                        typingModel = true
                    }
                } else {
                    Text("Its model is chosen in its terminal.").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                }
                if let efforts = LaunchMenu.efforts(offered.efforts, picked: shown.effort, start: offered.default, team: true) {
                    EffortChoice(title: "Effort", id: "team-effort-\(name)", menu: efforts) {
                        change(name, LaunchPick(model: editor.shown(name).model, effort: $0))
                    }
                }
            }
            .disabled(editor.isSending(name))
            .listRowBackground(Color.clear)
            .listRowInsets(EdgeInsets())
        } header: {
            HStack(spacing: 6) {
                ProviderIcon(provider: name).accessibilityHidden(true)
                Text(model.harnessName(name)).font(Quiet.Fonts.section).foregroundStyle(Quiet.muted)
                if editor.isSending(name) {
                    Spinner(color: Quiet.muted, lineWidth: 1.5).frame(width: 11, height: 11)
                        .accessibilityLabel("Saving")
                }
            }
        } footer: {
            if last {
                Text("What the agents \(manager) starts run with, unless it names others. Default is the config's.")
            }
        }
    }

    private func load() async {
        async let options: Void = model.refreshLaunchOptions()
        let result = await model.teamChoices(topic: topic)
        await options
        switch result {
        case .success(let choices):
            editor.loaded(choices)
            failure = model.launchOptions == nil ? "Vendetta did not list the harnesses." : nil
        case .failure(let error):
            failure = error.message
        }
    }

    /// Sends one provider's whole pair; the answer brings every choice. An
    /// unknown outcome reads the choices again.
    private func change(_ provider: String, _ pick: LaunchPick) {
        var pick = pick
        // An effort the model does not take goes with the one it was picked for.
        if let effort = pick.effort, let options = model.launchOptions,
            !offer(options, provider, pick.model).efforts.contains(effort) { pick.effort = nil }
        guard editor.change(provider, to: pick) else { return }
        Haptics.select()
        Task {
            let (choices, uncertain) = await model.setTeamChoice(topic: topic, provider: provider, pick)
            if let choices {
                editor.answered(provider, choices)
            } else {
                editor.refused(provider)
                if uncertain, case .success(let choices) = await model.teamChoices(topic: topic) {
                    editor.loaded(choices)
                }
            }
        }
    }
}

/// What a screen shows of all the chats, worked out again only when what it is asked from changed,
/// however often the screen draws: a letter typed, a sheet's button or a count goes through no chat.
@MainActor
final class WorkedOut<Asked: Equatable, Found> {
    private var last: (asked: Asked, found: Found)?

    func callAsFunction(_ asked: Asked, _ work: (Asked) -> Found) -> Found {
        if let last, last.asked == asked { return last.found }
        let found = work(asked)
        last = (asked, found)
        return found
    }
}

/// What a searchable list of agents is worked out from.
struct ChatsAsked: Equatable {
    var chats: Listing.Shown
    var query: String

    var listing: Listing { chats.listing }

    /// The agents that match, as the chat list orders them, but `left`; with `groups`, those that can be written in, too.
    func agents(exited: Bool = true, but left: Set<String> = [], groups: Bool = false) -> [Topic] {
        listing.tree(filter: query, exited: exited).sections.flatMap(\.topics).filter { topic in
            !left.contains(topic.id) && (topic.groupChat.map { groups && $0.out_of_use == nil } ?? true)
        }
    }
}

/// Chooses the agent to manage the chosen ones: any but the Master, one of
/// them, or one in their teams at any depth, which would make a cycle. The
/// one chosen becomes a manager if it is not one; a member becomes a sub-manager.
struct ManagerPicker: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let members: [String]
    /// Called once the team changed.
    var done: () -> Void
    @State private var query = ""
    @State private var assigning: String?
    /// Those who can manage them: managers, and others.
    @State private var worked = WorkedOut<ChatsAsked, (managers: [Topic], others: [Topic])>()

    var body: some View {
        let state = model.listing
        let (managers, others) = worked(ChatsAsked(chats: state.shown, query: query)) { asked in
            let candidates = asked.agents(but: state.roll.beneath(members).union(members))
            return (candidates.filter(\.manager), candidates.filter { !$0.manager })
        }
        let searched = !query.trimmingCharacters(in: .whitespaces).isEmpty
        NavigationStack {
            List {
                Section(label: members.count == 1 ? "Joining" : "Joining · \(members.count)") {
                    Text(ListFormatter.localizedString(byJoining: members.map(state.displayName))).secondLine()
                }
                .quietFormRows()
                if !managers.isEmpty {
                    Section(label: "Managers") { ForEach(managers) { row($0) } }.quietFormRows()
                }
                if !others.isEmpty {
                    Section {
                        ForEach(others) { row($0) }
                    } header: {
                        ListLabel("Agents")
                    } footer: {
                        Text("The agent you choose manages them too; they keep their other managers. Vendetta tells it who joined.")
                    }
                    .quietFormRows()
                }
                if managers.isEmpty && others.isEmpty {
                    EmptyState(
                        searched ? "No matches" : "No agent can manage them",
                        searched ? "No agent that can manage them matches “\(query)”." : "The Master and agents in their teams can't manage them.",
                        among: true
                    )
                    .quietFormRows()
                }
            }
            .quietForm()
            .searchable(text: $query, prompt: "Agents")
            .disabled(assigning != nil)
            .navigationTitle("Add to manager")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
        }
    }

    private func row(_ topic: Topic) -> some View {
        let team = model.listing.roll.members[topic.id]?.count ?? 0
        return Button {
            assigning = topic.id
            Task {
                let changed = await model.assign(members, to: topic.id)
                assigning = nil
                if changed {
                    done()
                    dismiss()
                }
            }
        } label: {
            AgentRow(topic: topic, title: topic.title) {
                if assigning == topic.id { ProgressView().controlSize(.small) }
            } detail: {
                if topic.manager { Text(team == 1 ? "1 member" : "\(team) members") }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityValue(model.headState(topic).label)
        .accessibilityIdentifier("manager-\(topic.id)")
    }
}

/// Pinned projects, the same on every device: drag to reorder, swipe to unpin.
struct PinsSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let pins = model.pins
        NavigationStack {
            List {
                Section(label: "Projects") {
                    if pins.projects.isEmpty { Text("Hold a project's name in the list to pin it.").secondLine() }
                    ForEach(pins.projects, id: \.self) { IconRow($0, symbol: "folder", rule: false) { EmptyView() } }
                        .onMove { from, to in Task { await model.movePinnedProject(pins.projects, from: from, to: to) } }
                        .onDelete { offsets in
                            for project in offsets.map({ pins.projects[$0] }) { Task { await model.setPinned(project: project, false) } }
                        }
                }
                .quietFormRows()
            }
            .quietForm()
            .environment(\.editMode, .constant(.active))
            .navigationTitle("Pinned projects")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

/// Chooses a chat's managers: those it has, checked, oldest first, then any
/// other agent but the Master and those in its own team at any depth, which
/// would make a cycle. Save sets exactly the ones checked (`managers`); one
/// newly checked becomes a manager. The server's refusal shows as a toast.
struct ManagersSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let topic: String
    @State private var chosen: [String]?
    @State private var query = ""
    @State private var saving = false
    /// The other agents that can manage it.
    @State private var worked = WorkedOut<ChatsAsked, [Topic]>()

    var body: some View {
        let state = model.listing
        let current = state.topics[topic]?.managers ?? []
        let picked = chosen ?? current
        let theirs = current.compactMap { state.topics[$0] }
        let others = worked(ChatsAsked(chats: state.shown, query: query)) {
            $0.agents(but: state.roll.beneath([topic]).union([topic]).union(current)).filter { !$0.master }
        }
        let searched = !query.trimmingCharacters(in: .whitespaces).isEmpty
        NavigationStack {
            List {
                if !theirs.isEmpty {
                    Section(label: "Its managers") { ForEach(theirs) { row($0, picked: picked) } }.quietFormRows()
                }
                if others.isEmpty {
                    EmptyState(
                        searched ? "No matches" : "No other agent can manage it",
                        searched ? "No other agent that can manage it matches “\(query)”." : "The Master and agents in its team can't manage it.",
                        among: true
                    )
                    .quietFormRows()
                } else {
                    Section {
                        ForEach(others) { row($0, picked: picked) }
                    } header: {
                        ListLabel("Agents")
                    } footer: {
                        Text("It shows beneath each of its managers, and each hears what it does. Vendetta tells the managers added and removed.")
                    }
                    .quietFormRows()
                }
            }
            .quietForm()
            .searchable(text: $query, prompt: "Agents")
            .disabled(saving)
            .navigationTitle("Managers")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        Button("Save") { save(picked) }
                            .disabled(picked == current)
                            .accessibilityIdentifier("managers-save")
                    }
                }
            }
        }
    }

    private func row(_ candidate: Topic, picked: [String]) -> some View {
        let on = picked.contains(candidate.id)
        return Button {
            Haptics.select()
            var next = picked
            if on { next.removeAll { $0 == candidate.id } } else { next.append(candidate.id) }
            chosen = next
        } label: {
            AgentRow(topic: candidate) {
                Image(systemName: on ? "checkmark.circle.fill" : "circle")
                    .font(.title3)
                    .foregroundStyle(on ? Quiet.ready : Quiet.faint)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier("managers-\(candidate.id)")
    }

    private func save(_ picked: [String]) {
        saving = true
        Task {
            let changed = await model.setManagers(topic: topic, picked)
            saving = false
            if changed { dismiss() }
        }
    }
}
