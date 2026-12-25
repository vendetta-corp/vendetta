import VendettaKit
import SwiftUI

/// One project with all of its agents: live chats, exited chats, and exited conversations to
/// resume, plus its tasks, schedules, pin, and settings. Its managers' teams
/// show beneath them, members from other projects included.
struct ProjectView: View {
    @Environment(AppModel.self) private var model
    /// Its title (`ProjectGroup.title`).
    let project: String
    @State private var stopping: Topic?
    @State private var resuming: HistoryEntry?
    @State private var newAgent = false
    @State private var settings = false
    /// Filters the project's agents by name.
    @State private var query = ""
    /// Its agents and ended conversations that match.
    @State private var worked = WorkedOut<Asked, Found>()

    private struct Asked: Equatable {
        var project: String, chats: Listing.Shown, groups: [StateGroup], resuming: Set<String>, placed: TreeSection?
        var history: [HistoryEntry], query: String

        /// Declared agents with no chat yet show from the project's file, in their teams.
        var whole: TreeSection? {
            placed ?? chats.listing.tree(starting: resuming, project: project).sections.first { $0.title == project }
        }
    }

    private struct Found {
        var section: TreeSection?
        /// How its agents stand, whatever is searched for.
        var standing: String
        /// Its chats, each once, by id.
        var chats: [String]
        /// Exited conversations without a chat here, ready to resume.
        var ended: [HistoryEntry]

        @MainActor
        init(_ asked: Asked, in model: AppModel) {
            let whole = asked.whole
            let held = Set((whole?.topics ?? []).map(\.id))
            section = whole.map { $0.matching(asked.query) }
            standing = model.standing(held)
            chats = section?.topics.map(\.id) ?? []
            ended = asked.history.filter { entry in
                entry.exited && entry.projectTitle == asked.project && !(entry.topic.map(held.contains) ?? false)
                    && TreeSection.matches(entry.title, asked.query)
            }
        }
    }

    /// Managers whose teams are folded, as the chat list keeps them.
    @AppStorage(FoldedTeams.storageKey) private var foldedRaw = ""

    var body: some View {
        let asked = Asked(
            project: project, chats: model.listing.shown, groups: model.liveGroups, resuming: model.resumingTopics,
            placed: model.placed[project], history: model.history, query: query)
        let found = worked(asked) { Found($0, in: model) }
        let section = found.section
        let files = model.projectFiles.files(in: project)
        let chats = found.chats
        let allRows = section?.rows ?? []
        let resumable = found.ended
        let pinned = model.pins.pinned(project: project)
        List {
            // The head: who shares it, straight under the search field.
            if let line = sharedLine {
                Section {
                    Label(line, systemImage: "person.2")
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .accessibilityIdentifier("project-shared-line")
                        .listRowInsets(EdgeInsets(top: 0, leading: Quiet.Metrics.side, bottom: 0, trailing: Quiet.Metrics.side))
                }
                .quietListRows()
            }
            Group {
                if query.trimmingCharacters(in: .whitespaces).isEmpty {
                    Section {
                        places(more: !files.isEmpty)
                        ForEach(files) { ProjectFileRow(file: $0, folder: files.count > 1, rule: $0.id != files.last?.id) }
                    }
                }
                // All project chats in one unified list (live and exited together), each moved by dragging it among its siblings.
                if !allRows.isEmpty {
                    Section {
                        let folds = FoldedTeams(foldedRaw).shown(searching: query, dragged: model.rowDrag.flatMap { $0.shown ? $0.id : nil })
                        let lines = allRows.flatMap { $0.lines(folded: folds) }
                        let moves = query.trimmingCharacters(in: .whitespaces).isEmpty
                        ForEach(Array(lines.enumerated()), id: \.element.id) { at, line in
                            // A declared agent with no chat yet has no place in the order.
                            team(line, folds: folds, teams: section?.teams ?? [:], siblings: moves ? {
                                let placeholders = Set(lines.filter(\.topic.isPlaceholder).map(\.row.id))
                                return TreeSection.siblings(lines, at: at).filter { !placeholders.contains($0) }
                            } : nil)
                        }
                    } header: {
                        let label = ListLabel("Agents", count: chats.count)
                        let said = Text(found.standing).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted).lineLimit(1)
                            .accessibilityIdentifier("project-standing")
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 6) { label; said }
                            VStack(alignment: .leading, spacing: 0) { label; said }
                        }
                            .modifier(QuietHeader())
                            .accessibilityIdentifier("project-agents")
                    }
                }
                if !resumable.isEmpty {
                    Section {
                        ForEach(resumable) { entry in
                            Button { resuming = entry } label: { HistoryRow(entry: entry, inProject: true) }
                                .buttonStyle(.plain)
                                .listRowInsets(TopicRow.insets)
                        }
                    } header: {
                        ListLabel("Ended", count: resumable.count).modifier(QuietHeader())
                    } footer: {
                        Text(model.speaksTerminal(project)
                            ? "Earlier conversations in this project. Resuming starts a new pane in its Agents window."
                            : "Earlier conversations in this project. Resuming one continues it here.")
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.muted)
                            .listRowInsets(TopicRow.insets)
                    }
                }
            }
            .quietListRows()
            if chats.isEmpty && resumable.isEmpty && !query.trimmingCharacters(in: .whitespaces).isEmpty {
                EmptyState("No matches", "No agent here matches “\(query)”.", among: true).quietListRows()
            } else if chats.isEmpty && resumable.isEmpty {
                EmptyState("No agents in \(name)", among: true) {
                    if startsAgents { Button("New agent") { newAgent = true }.buttonStyle(QuietButtonStyle(primary: true)) }
                }
                .quietListRows()
            }
        }
        .listStyle(.plain)
        .listSectionSpacing(0)
        .environment(\.defaultMinListHeaderHeight, 0)
        // The list starts right under the bar.
        .contentMargins(.top, 0, for: .scrollContent)
        .quietListSurface()
        .navigationTitle(name)
        // The board gives the project and its managers their colours.
        .task(id: model.link == .online) { await model.readColors(for: [project]) }
        .searchable(text: $query, prompt: "Search \(name)")
        .toolbar {
            // The title, with the project's square in the colour the owner gave it.
            ToolbarItem(placement: .principal) {
                let color = model.projectColor(project, group: group?.id)
                HStack(spacing: 6) {
                    if let color {
                        RoundedRectangle(cornerRadius: 2, style: .continuous).fill(Quiet.project(color)).frame(width: 9, height: 9)
                            .accessibilityHidden(true)
                    }
                    Text(name).font(.headline).foregroundStyle(Quiet.ink).lineLimit(1)
                }
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isHeader)
            }
            ToolbarItem(placement: .primaryAction) {
                Button(pinned ? "Unpin project" : "Pin project", systemImage: pinned ? "pin.slash" : "pin") {
                    Haptics.select()
                    Task { await model.setPinned(project: project, !pinned) }
                }
                .accessibilityIdentifier("project-pin")
            }
            // Mark as read, and its settings or colour.
            if model.hasUnread(projects: [project]) || hasRecord || colorTarget != nil {
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        if model.hasUnread(projects: [project]) {
                            Button("Mark as read", systemImage: "envelope.open") { model.markRead(projects: [project]) }
                                .accessibilityIdentifier("project-read")
                        }
                        if hasRecord {
                            Button("Project settings…", systemImage: "slider.horizontal.3") { settings = true }
                                .accessibilityIdentifier("project-settings")
                        } else if let target = colorTarget {
                            ProjectColorMenu(project: target.project, person: target.person)
                        }
                    } label: {
                        Image(systemName: "ellipsis.circle")
                    }
                    .accessibilityLabel("Project actions")
                    .accessibilityIdentifier("project-actions")
                }
            }
            if startsAgents {
                ToolbarItem(placement: .primaryAction) {
                    Button("New agent", systemImage: "square.and.pencil") { newAgent = true }
                        .accessibilityIdentifier("project-new-agent")
                }
            }
        }
        .fullScreenCover(isPresented: $newAgent) { NewChatScreen(project: project).environment(model) }
        .sheet(isPresented: $settings) {
            if let record {
                ProjectSettingsSheet(project: record).environment(model)
            } else {
                ProgressView().task { await model.refreshProjects() }
            }
        }
        // Read again once online: opened from a link, it may show before the connection.
        .task(id: model.link == .online) {
            if group?.sandbox == nil { await model.refreshProjects() }
        }
        .modifier(StopConfirmation(topic: $stopping))
        .confirmationDialog(
            "Resume \(resuming?.title ?? "")?", isPresented: Binding(get: { resuming != nil }, set: { if !$0 { resuming = nil } }),
            titleVisibility: .visible
        ) {
            if let entry = resuming {
                Button("Resume") { Task { await model.resume(entry) } }
            }
        } message: {
            Text(model.resumeWording(project))
        }
        .minuteTimes()
        .refreshable { await model.refreshHistory() }
        .task { await model.refreshHistory() }
        .animation(.quietMotion, value: chats)
        .modifier(ChatModalHost())
        // A container: on iOS 27 an identifier on a group replaces its parts' own.
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("project-view")
    }

    /// A chat's line: a manager's with its team's fold, a declared agent's before its chat.
    @ViewBuilder
    private func team(_ line: TeamLine, folds: FoldedTeams, teams: [String: TeamFoldWords.Pair], siblings: (() -> [String])?) -> some View {
        // Nothing folds while a search shows every match.
        let searching = !query.trimmingCharacters(in: .whitespaces).isEmpty
        let fold = searching ? nil : TeamFold(row: line.row, folded: folds.contains(line.row.id), teams: teams) {
            Haptics.select()
            var folds = FoldedTeams(foldedRaw)
            folds.toggle(line.row.id)
            withAnimation(.quietMotion) { foldedRaw = folds.raw }
        }
        if line.topic.isPlaceholder {
            DeclaredAgentRow(topic: line.topic, depth: line.depth, team: fold)
        } else {
            ChatListRow(
                topic: line.topic, title: line.topic.title, depth: line.depth, ancestors: line.ancestors, team: fold,
                siblings: siblings, inProject: true
            ) {
                stopping = $0
            }
        }
    }

    private var group: ProjectGroup? { model.projectGroup(project) }
    /// Its own name: who shares it stands under the search field.
    private var name: String { group?.name ?? project }
    /// A shared project's agents start at its sharer's: none while they are out of reach.
    private var startsAgents: Bool { group?.startsAgents ?? true }
    /// Its project record, whose name, colour, and default place the owner sets.
    private var record: ProjectSession? { model.record(project) }
    /// Its group is a record's, known before the records are read.
    private var hasRecord: Bool { (group?.sharedBy == nil && group?.projectId != nil) || record != nil }
    private var colorTarget: (project: String, person: String?)? { model.colorTarget(project, group: group?.id) }

    /// Who shares this project with this person, or whom its chats are shared with.
    private var sharedLine: String? {
        if let by = group?.sharedBy { return "Shared by \(by)" }
        return sharedWith(model.listing.roll.shares[project] ?? [])
    }

    /// The project's own tasks and schedules, each a row with how many it has; `more` rows follow.
    @ViewBuilder private func places(more: Bool) -> some View {
        if model.listing.personalHub {
            place("Tasks", symbol: "checklist", count: model.tasks?.count(in: project) ?? 0, identifier: "project-tasks", rule: group?.sharedBy == nil || more) {
                model.push(.projectTasks(project))
            }
        }
        // Schedules stay with their owner.
        if group?.sharedBy == nil {
            let schedules = model.schedules?.schedules.filter { $0.tmuxSession == project }.count ?? 0
            place("Schedules", symbol: "clock", count: schedules, identifier: "project-schedules", rule: more) {
                model.push(.projectSchedules(project))
            }
        }
    }

    private func place(
        _ title: String, symbol: String, count: Int, identifier: String, rule: Bool, open: @escaping () -> Void
    ) -> some View {
        Button(action: open) {
            IconRow(title, symbol: symbol, rule: rule) {
                HStack(spacing: 8) {
                    if count > 0 { Text("\(count)").font(Quiet.Fonts.time).foregroundStyle(Quiet.muted) }
                    RowChevron()
                }
            }
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(identifier)
        .listRowInsets(TopicRow.insets)
    }
}

/// Marks an agent its project's vendetta.toml declares with an icon, and its pause or
/// failure when `state`. Monochrome but for a failure.
struct DeclaredMark: View {
    var declared: WireDeclared?
    var state = true

    var body: some View {
        if let declared {
            let label = state ? declared.stateLabel : nil
            HStack(spacing: 3) {
                Image(systemName: "doc.badge.gearshape")
                if let label { Text(label).lineLimit(1) }
            }
                .font(Quiet.Fonts.meta.weight(.medium))
                .foregroundStyle(declared.failed != nil && state ? Quiet.alarmInk : Quiet.ink2)
                .fixedSize()
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Declared in vendetta.toml" + (declared.stateLabel.map { ", \($0)" } ?? ""))
                .accessibilityIdentifier("declared-mark")
        }
    }
}

/// A declared agent with no chat yet: its name and state from its file, and
/// Start while paused or failed, or Approve while it waits for approval.
struct DeclaredAgentRow: View {
    @Environment(AppModel.self) private var model
    var topic: Topic
    var depth = 0
    var team: TeamFold? = nil

    var body: some View {
        let file = model.projectFiles.files.first { $0.declares(topic.declared) }
        let agent = model.projectFiles.agent(topic.declared)
        let pending = file?.pending.first { $0.kind == "agent" && $0.id == agent?.id }
        HStack(spacing: Quiet.Metrics.iconGap) {
            StateGlyph(state: topic.state, size: Quiet.Metrics.icon)
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                HStack(spacing: 6) {
                    Text(topic.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                    DeclaredMark(declared: topic.declared, state: false)
                }
                Text(agent?.detail ?? topic.state.label)
                    .secondLine(agent?.state == .failed ? Quiet.alarmInk : Quiet.ink2)
                    .lineLimit(2)
                if let team { TeamFoldLine(team: team) }
            }
            Spacer(minLength: 4)
            if let file, let agent, agent.startable {
                let busy = model.projectBusy.contains(file.id + "#" + agent.id)
                Button("Start") { Task { await model.startDeclared(agent, in: file) } }
                    .buttonStyle(QuietButtonStyle()).disabled(busy)
                    .accessibilityIdentifier("declared-start-\(agent.id)")
            } else if let file, let pending {
                ApproveButton(file: file, item: pending)
            }
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .rowRule()
        .accessibilityElement(children: .contain)
        .modifier(TeamIndent(depth: depth))
        .accessibilityIdentifier("declared-\(agent?.id ?? topic.id)")
    }
}

/// A declared manager's team, folded and unfolded from its row: how many it has, and which need the owner.
private struct TeamFoldLine: View {
    var team: TeamFold

    var body: some View {
        Button(action: team.toggle) {
            HStack(spacing: 4) {
                Text(team.summary).font(Quiet.Fonts.time).foregroundStyle(Quiet.ink2)
                FoldMark(folded: team.folded)
            }
            .frame(minHeight: 28)
            // Down to the row's end, and over the end of the line above, which takes no tap.
            .tapArea(above: 16 - Quiet.Metrics.rowPad, below: Quiet.Metrics.rowPad, sides: 8)
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(team.actionName)
        .accessibilityValue(team.summary)
        .accessibilityIdentifier("team-fold")
    }
}

/// Approves an agent or schedule a trusted file added, as it was shown.
struct ApproveButton: View {
    @Environment(AppModel.self) private var model
    var file: ProjectFile
    var item: ProjectFile.Pending

    @State private var confirming = false

    var body: some View {
        Button("Approve") { confirming = true }
            .buttonStyle(QuietButtonStyle())
            .disabled(model.projectBusy.contains(file.id + "#" + item.kind + ":" + item.id))
            .accessibilityIdentifier("approve-\(item.kind)-\(item.id)")
            .confirmationDialog(
                "Approve \(file.label(item))?", isPresented: $confirming, titleVisibility: .visible
            ) {
                // The file as shown: a change since is refused, and the files read again.
                Button("Approve") { Task { await model.approve(item, in: file) } }
            } message: {
                Text(
                    file.runsOn + (file.runLine(item).isEmpty ? "" : "\(file.runLine(item))\n\n")
                        + (item.kind == "agent" ? "It starts now and always runs."
                            : item.kind == "workflow" ? "Its text reaches the project's agents from their next turn."
                            : "It runs on its schedule from now on."))
            }
    }
}

/// A project's vendetta.toml in one row, with what it waits for at the end. It opens the file's details.
struct ProjectFileRow: View {
    var file: ProjectFile
    /// Names its place, where a project has several files.
    var folder: Bool
    var rule = true
    @State private var info = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        // In large letters its folder and what it waits for stand under its name.
        let stacks = typeSize.isAccessibilitySize
        Button { info = true } label: {
            IconRow("vendetta.toml", symbol: "doc.text", rule: rule, file: true, under: stacks ? said : nil) {
                HStack(spacing: 8) {
                    if folder, !stacks {
                        Text(place)
                            .font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted).lineLimit(1).truncationMode(.head)
                    }
                    if let (words, ink) = waits, !stacks {
                        Text(words).secondFont(.medium).foregroundStyle(ink).lineLimit(1).fixedSize()
                    }
                    RowChevron()
                }
            }
        }
        .buttonStyle(.plain)
        .accessibilityHint("Shows what the file declares")
        .accessibilityIdentifier("project-file")
        .listRowInsets(TopicRow.insets)
        .sheet(isPresented: $info) { ProjectFileInfo(id: file.id, folder: file.folder) }
    }

    /// Its folder, on its worker in a fleet.
    private var place: String { ProjectPlace.shortPath(file.folder) + (file.worker.map { " on \($0)" } ?? "") }

    private var said: Text? {
        let place = folder ? Text(verbatim: place).foregroundStyle(Quiet.muted) : nil
        let waits = waits.map { Text(verbatim: $0.0).fontWeight(.medium).foregroundStyle($0.1) }
        guard let place, let waits else { return place ?? waits }
        return place + Text(verbatim: " · ").foregroundStyle(Quiet.faint) + waits
    }

    private var waits: (String, Color)? {
        if file.error != nil { return ("Invalid", Quiet.alarmInk) }
        if file.canTrust { return ("Trust…", Quiet.askInk) }
        return file.pending.isEmpty ? nil : ("\(file.pending.count) to approve", Quiet.askInk)
    }
}

/// Trusting says exactly what starts; untrusting what stops. A file changed
/// since it was shown is refused.
struct TrustDialogs: ViewModifier {
    @Environment(AppModel.self) private var model
    var file: ProjectFile
    @Binding var trusting: Bool
    @Binding var untrusting: Bool

    func body(content: Content) -> some View {
        content
            .confirmationDialog("Trust \(file.project)'s vendetta.toml?", isPresented: $trusting, titleVisibility: .visible) {
                Button("Trust") { Task { await model.trust(file) } }
            } message: {
                Text(
                    file.runsOn + (file.trustSummary.isEmpty ? "It declares nothing yet." : file.trustSummary.joined(separator: "\n"))
                        + "\n\nThese start now and always run. Anything added to the file later waits for your approval.")
            }
            .confirmationDialog("Stop trusting \(file.project)'s vendetta.toml?", isPresented: $untrusting, titleVisibility: .visible) {
                Button("Untrust", role: .destructive) { Task { await model.trust(file, false) } }
            } message: {
                Text(file.runsOn + "Its agents keep running as ordinary agents, and its schedules are removed.")
            }
    }
}

/// Everything a project file's listing says: what waits for approval first, then its folder and
/// state, its agents and schedules, and Trust or Untrust. Prompts and briefs never reach the app.
struct ProjectFileInfo: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var id: ProjectFile.ID
    var folder: String
    @State private var trusting = false
    @State private var untrusting = false

    var body: some View {
        NavigationStack {
            Group {
                if let file = model.projectFiles.files.first(where: { $0.id == id }) {
                    content(file)
                        .safeAreaInset(edge: .bottom, spacing: 0) { decision(file) }
                        .modifier(TrustDialogs(file: file, trusting: $trusting, untrusting: $untrusting))
                } else {
                    EmptyState("No vendetta.toml", folder)
                }
            }
            .navigationTitle("vendetta.toml")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
        .accessibilityIdentifier("file-info-sheet")
    }

    /// Trust or Untrust, under the details; neither for an untrusted file that does not check.
    @ViewBuilder private func decision(_ file: ProjectFile) -> some View {
        if file.canTrust || file.canUntrust {
            Button { if file.canTrust { trusting = true } else { untrusting = true } } label: {
                Text(file.canTrust ? "Trust" : "Untrust").frame(maxWidth: .infinity, minHeight: 44)
            }
            .buttonStyle(QuietButtonStyle(primary: file.canTrust))
            .disabled(model.projectBusy.contains(file.id))
            .accessibilityIdentifier(file.canTrust ? "file-info-trust" : "file-info-untrust")
            .padding(.horizontal, Quiet.Metrics.side)
            .padding(.vertical, 12)
            .background(Quiet.paper)
            .overlay(alignment: .top) { Hairline() }
        }
    }

    private func content(_ file: ProjectFile) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if !file.note.isEmpty {
                    Text(file.note).secondFont().foregroundStyle(Quiet.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 12)
                }
                if let error = file.error {
                    Text(error)
                        .font(Quiet.Fonts.code)
                        .foregroundStyle(Quiet.alarmInk)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .quietInset()
                        .padding(.top, 12)
                        .accessibilityIdentifier("file-info-error")
                }
                if !file.pending.isEmpty {
                    fileSection("Awaiting approval", file.pending.count)
                    ForEach(file.pending, id: \.key) { item in
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                                Text(file.label(item)).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                                if let schedule = item.schedule { Text(schedule.when).secondLine() }
                                let run = item.agent.map(file.run) ?? item.schedule.map(\.target) ?? ""
                                if !run.isEmpty { Text(run).secondLine() }
                            }
                            Spacer(minLength: 0)
                            ApproveButton(file: file, item: item)
                        }
                        .fileRow(last: item.key == file.pending.last?.key)
                    }
                }
                RuledTable {
                    RuledRow("Project", file.project)
                    RuledRow("Folder", ProjectPlace.shortPath(file.folder), mono: true)
                    if let worker = file.worker { RuledRow("Worker", worker) }
                    RuledRow(label: "State", divider: false) {
                        Text(file.stateLine).foregroundStyle(file.error != nil ? Quiet.alarmInk : Quiet.ink)
                    }
                }
                .padding(.top, 12)
                if !file.agents.isEmpty {
                    fileSection("Agents", file.agents.count)
                    ForEach(file.agents) { agent in
                        VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Text(agent.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink).lineLimit(1)
                                Spacer(minLength: 0)
                                Text(agent.detail).font(Quiet.Fonts.meta)
                                    .foregroundStyle(agent.state == .failed ? Quiet.alarmInk : Quiet.muted)
                                    .multilineTextAlignment(.trailing)
                            }
                            Text(file.run(agent)).secondLine()
                        }
                        .fileRow(last: agent.id == file.agents.last?.id)
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("file-info-agent-\(agent.id)")
                    }
                }
                if !file.schedules.isEmpty {
                    fileSection("Schedules", file.schedules.count)
                    ForEach(file.schedules) { schedule in
                        VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                            Text(schedule.id).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                            Text(schedule.when).secondLine()
                            Text(schedule.target).secondLine()
                            if let cwd = schedule.cwd {
                                Text(ProjectPlace.shortPath(cwd)).font(Quiet.Fonts.code).foregroundStyle(Quiet.muted)
                                    .lineLimit(1).truncationMode(.head)
                            }
                        }
                        .fileRow(last: schedule.id == file.schedules.last?.id)
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("file-info-schedule-\(schedule.id)")
                    }
                }
                Text(Kit.constants.trustNote)
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, Quiet.Metrics.gutter)
            }
            .padding(.horizontal, Quiet.Metrics.side)
            .padding(.bottom, 24)
        }
        .background(Quiet.paper)
    }

    /// A section's label with how many it holds.
    private func fileSection(_ title: String, _ count: Int) -> some View {
        ListLabel(title, count: count).padding(.top, Quiet.Metrics.labelAbove)
    }
}

extension View {
    /// A row of the project file sheet, with a hairline under all but the last.
    fileprivate func fileRow(last: Bool) -> some View {
        VStack(spacing: 0) {
            self
                .padding(.vertical, Quiet.Metrics.rowPad)
                .frame(maxWidth: .infinity, alignment: .leading)
            if !last { Hairline() }
        }
    }
}

/// A section label in a plain list: on the page, across the gutter, not sticky-filled.
struct QuietHeader: ViewModifier {
    func body(content: Content) -> some View {
        content
            .padding(.bottom, 2)
            .quietHeaderSurface()
    }
}

/// A project's name, colour, and default place, as its record keeps them:
/// every app shows the change at once.
struct ProjectSettingsSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var project: ProjectSession
    @State private var name = ""
    @State private var color: UInt32 = 0
    @State private var place = ProjectPlace.host
    @State private var saving = false

    private var changed: Bool {
        (!project.isChats && name.trimmingCharacters(in: .whitespacesAndNewlines) != project.name)
            || color != (model.projectColor(project.name) ?? project.color ?? 0) || place != project.defaultPlace
    }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                if !project.isChats {
                    Section(label: "Name") {
                        TextField("Name", text: $name)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                            .accessibilityIdentifier("project-settings-name")
                    }
                }
                Section(label: "Color") {
                    LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: 6), spacing: 12) {
                        ForEach(ProjectColor.all, id: \.self) { option in
                            Button {
                                Haptics.select()
                                color = option
                            } label: {
                                Circle()
                                    .fill(Quiet.project(option))
                                    .frame(width: 32, height: 32)
                                    .overlay {
                                        if option == color {
                                            Image(systemName: "checkmark").font(.system(size: 13, weight: .bold))
                                                .foregroundStyle(Quiet.onProject(option))
                                        }
                                    }
                                    .frame(minWidth: 44, minHeight: 44)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(ProjectColor.name(option))
                            .accessibilityAddTraits(option == color ? .isSelected : [])
                            .accessibilityIdentifier("project-settings-color-\(option)")
                        }
                    }
                    .padding(.vertical, 4)
                }
                let defaults = project.placeViews.filter(\.canBeDefault)
                if !defaults.isEmpty {
                    Section {
                        ForEach(defaults, id: \.place) { option in
                            PlaceRow(
                                view: option, runs: project.runs, isDefault: option.place == project.defaultPlace,
                                chosen: option.place == place
                            ) {
                                place = option.place
                            }
                            .accessibilityIdentifier("project-settings-place-\(option.place)")
                        }
                    } header: {
                        ListLabel("Default place")
                    } footer: {
                        Text("New agents start here unless you pick another place.").font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                    }
                }
                }
                .quietFormRows()
            }
            .quietForm()
            .navigationTitle(project.isChats ? project.name : "Project settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") { save() }
                        .disabled(!changed || saving || (!project.isChats && name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
                        .accessibilityIdentifier("project-settings-save")
                }
            }
            .onAppear {
                name = project.name
                color = model.projectColor(project.name) ?? project.color ?? 0
                place = project.defaultPlace
                if let kept = model.forms.take(draftName, as: Draft.self) { (name, color, place) = (kept.name, kept.color, kept.place) }
            }
            .keepsDraft(draftName) { changed ? Draft(name: name, color: color, place: place) : nil }
        }
    }

    /// What the sheet holds, kept as a link closes it.
    private struct Draft {
        var name: String
        var color: UInt32
        var place: String
    }

    private var draftName: String { "project \(project.id)" }

    private func save() {
        saving = true
        let old = project.name
        let new = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let going = model.forms.send(draftName)
        Task {
            let ok = await model.setProject(
                project, name: project.isChats ? nil : new, color: color, defaultPlace: place)
            model.forms.settle(going, taken: ok)
            saving = false
            guard ok else { return }
            if !project.isChats && new != old { model.renamedProject(from: old, to: new) }
            dismiss()
        }
    }
}
