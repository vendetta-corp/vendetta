import VendettaKit
import SwiftUI

/// One project with all of its agents: live chats, by checkout or worktree
/// when they run in more than one, exited chats, and exited conversations to
/// resume, plus its tasks, schedules, pin, and settings. Its managers' teams
/// show beneath them, members from other projects included.
struct ProjectView: View {
    @Environment(AppModel.self) private var model
    let project: String
    @State private var stopping: Topic?
    @State private var resuming: HistoryEntry?
    @State private var newAgent = false
    @State private var machinePanel = false
    @State private var containing = false
    @State private var leaving = false
    @State private var settings = false
    /// Filters the project's agents by name.
    @State private var query = ""
    /// Managers whose teams are folded, as the chat list keeps them.
    @AppStorage(FoldedTeams.storageKey) private var foldedRaw = ""
    /// Simple mode shows every ended chat once asked.
    @State private var allChats = false

    var body: some View {
        let listed = model.pins.arrange(model.listing.tree(starting: model.resumingTopics, project: project)).sections
            .first { $0.title == project }
        // Declared agents with no chat yet show from the project's file, in their teams.
        let section = model.projectFiles.placing(listed, project: project, history: model.history)
            .map { $0.matching(query) }
        let files = model.projectFiles.files(in: project)
        let topics = section?.topics ?? []
        // A team with anyone still running is live, as is one its file keeps running.
        let (live, exited) = section?.liveAndEnded ?? ([], [])
        let chats = Set(topics.map(\.id))
        // Exited conversations without a chat here, ready to resume.
        let resumable = model.history.filter { entry in
            entry.exited && entry.project == project && !(entry.topic.map(chats.contains) ?? false)
                && TreeSection.matches(entry.title, query)
        }
        let pinned = model.pins.pinned(project: project)
        List {
            // The head: who shares it, straight under the search field.
            if let line = sharedLine {
                Section {
                    Label(line, systemImage: "person.2")
                        .font(Quiet.Fonts.meta)
                        .foregroundStyle(Quiet.muted)
                        .accessibilityIdentifier("project-shared-line")
                        .listRowInsets(EdgeInsets(top: 0, leading: Quiet.Metrics.gutter, bottom: 0, trailing: Quiet.Metrics.gutter))
                }
                .quietListRows()
            }
            if model.simple {
                simpleChats()
            } else {
            ForEach(files) { ProjectFileSection(file: $0) }
                .listRowBackground(Color.clear)
            Group {
                // Each checkout or worktree its own section, once there is more than one.
                ForEach(CheckoutGroup.of(live)) { checkout in
                    Section {
                        ForEach(checkout.rows) { team($0) }
                    } header: {
                        label(checkout.title ?? "Agents", rows: checkout.rows, counts: true, branch: checkout.title != nil)
                            .accessibilityIdentifier("project-checkout-\(checkout.name ?? "all")")
                    }
                }
                if !exited.isEmpty {
                    Section {
                        ForEach(exited) { team($0) }
                    } header: {
                        label("Exited", rows: exited)
                    }
                }
                if !resumable.isEmpty {
                    Section {
                        ForEach(resumable) { entry in
                            Button { resuming = entry } label: { HistoryRow(entry: entry) }
                                .buttonStyle(.plain)
                                .listRowInsets(TopicRow.insets)
                        }
                    } header: {
                        SectionLabel(title: "Resume") {
                            Text("\(resumable.count)").font(Quiet.Fonts.count).monospacedDigit().foregroundStyle(Quiet.muted)
                        }
                        .modifier(QuietHeader())
                    } footer: {
                        Text(model.speaksTerminal(project)
                            ? "Earlier conversations in this project. Resuming starts a new pane in its Agents window."
                            : "Earlier conversations in this project. Resuming one continues it here.")
                            .font(Quiet.Fonts.meta)
                            .foregroundStyle(Quiet.faint)
                            .listRowInsets(TopicRow.insets)
                    }
                }
            }
            .quietListRows()
            }
            if topics.isEmpty && (resumable.isEmpty || model.simple) && !query.trimmingCharacters(in: .whitespaces).isEmpty {
                ContentUnavailableView.search(text: query).listRowBackground(Color.clear)
            } else if topics.isEmpty && (resumable.isEmpty || model.simple) {
                ContentUnavailableView {
                    Label("No Agents", systemImage: "terminal")
                } description: {
                    Text("Nothing is running in \(project) right now.")
                } actions: {
                    if creates { Button("New Agent") { newAgent = true }.buttonStyle(.borderedProminent) }
                }
                .listRowBackground(Color.clear)
            }
        }
        .listStyle(.plain)
        .listSectionSpacing(0)
        .environment(\.defaultMinListHeaderHeight, 0)
        .quietListSurface()
        .navigationTitle(project)
        .modifier(FloatingMenu(items: menuItems, identifier: "project-menu", select: choose))
        // The board gives the project and its managers their colours.
        .task(id: model.link == .online) { await model.readColors(for: [project]) }
        .searchable(text: $query, prompt: "Search \(project)")
        .toolbar {
            // The title in the project's colour, as its row's tile shows it.
            ToolbarItem(placement: .principal) {
                let color = model.projectColor(project, group: group?.id)
                HStack(spacing: 8) {
                    Image(systemName: "folder.fill")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(color.map(Quiet.project) ?? Quiet.ink2)
                        .frame(width: 26, height: 26)
                        .background(color.map(Quiet.tile) ?? Quiet.paper2, in: Circle())
                        .accessibilityHidden(true)
                    Text(project).font(.headline).foregroundStyle(Quiet.ink).lineLimit(1)
                }
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(.isHeader)
            }
            if !model.simple {
            ToolbarItem(placement: .primaryAction) {
                Button {
                    Haptics.select()
                    model.updatePins { $0.toggle(project: project) }
                } label: {
                    Image(systemName: pinned ? "pin.slash" : "pin")
                }
                .accessibilityLabel(pinned ? "Unpin Project" : "Pin Project")
                .accessibilityIdentifier("project-pin")
            }
            }
            // Its Color, and in Simple mode otherwise only what a container project has: Share and its Machine.
            if colorTarget != nil || offersSharing || model.hasUnread(projects: [project]) {
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        if model.hasUnread(projects: [project]) {
                            Button("Mark as Read", systemImage: "envelope.open") { model.markRead(projects: [project]) }
                                .accessibilityIdentifier("project-read")
                        }
                        if record != nil {
                            Button("Project Settings…", systemImage: "slider.horizontal.3") { settings = true }
                                .accessibilityIdentifier("project-settings")
                        } else if let target = colorTarget {
                            ProjectColorMenu(project: target.project, person: target.person)
                        }
                        if !offersSharing {
                            EmptyView()
                        } else if group?.sharedBy != nil {
                            Button("Leave \(project)…", systemImage: "rectangle.portrait.and.arrow.right", role: .destructive) {
                                leaving = true
                            }
                            .accessibilityIdentifier("project-leave")
                        } else if group?.machine != nil
                            || (model.containerProjects[""] ?? []).contains(where: { $0.name == project })
                        {
                            // One's own container project, made or not, has its Machine sheet; once made, Share.
                            if group?.machine != nil
                                || (model.containerProjects[""] ?? []).contains(where: { $0.name == project && $0.state != .absent })
                            {
                                Button("Sharing", systemImage: "person.badge.plus") {
                                    model.push(.projectSharing(owner: nil, name: project))
                                }
                                .accessibilityIdentifier("project-share")
                            }
                            Button("Container…", systemImage: "shippingbox") { machinePanel = true }
                                .accessibilityIdentifier("project-machine")
                        } else {
                            // Only container projects can be shared: this one first runs in one.
                            Button("Run in a Container…", systemImage: "shippingbox") { containing = true }
                                .accessibilityIdentifier("project-run-in-container")
                        }
                    } label: {
                        Image(systemName: "ellipsis.circle")
                    }
                    .accessibilityLabel("Project Actions")
                    .accessibilityIdentifier("project-actions")
                }
            }
        }
        .fullScreenCover(isPresented: $newAgent) { NewChatScreen(project: project).environment(model) }
        .sheet(isPresented: $settings) {
            if let record { ProjectSettingsSheet(project: record).environment(model) }
        }
        .sheet(isPresented: $machinePanel) { MachinePanel(project: project).environment(model) }
        .sheet(isPresented: $containing) {
            NewContainerProjectSheet(folder: model.projects.first { $0.name == project }?.shortPath ?? "~/projects/\(project)")
                .environment(model)
        }
        .modifier(LeaveShareDialog(share: receivedProjectShare, isPresented: $leaving))
        .task {
            if group?.machine == nil {
                async let containers: Void = model.refreshContainerProjects()
                await model.refreshProjects()
                await containers
            }
        }
        .confirmationDialog(
            "\(StopWording(stopping).verb) \(stopping.map { model.listing.displayName($0.id) } ?? "")?",
            isPresented: Binding(get: { stopping != nil }, set: { if !$0 { stopping = nil } }), titleVisibility: .visible
        ) {
            if let topic = stopping {
                Button(StopWording(topic).button, role: .destructive) { Task { await model.stop(topic: topic.id) } }
            }
        } message: {
            Text(StopWording(stopping).message)
        }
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
        .refreshable { await model.refreshHistory() }
        .task { await model.refreshHistory() }
        .animation(.quietMotion, value: topics.map(\.id))
        // A container: on iOS 27 an identifier on a group replaces its parts' own (project-menu).
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("project-view")
    }

    /// A chat, and its team's members beneath it, at any depth.
    @ViewBuilder
    private func team(_ row: TreeRow) -> some View {
        let folds = FoldedTeams(foldedRaw)
        ForEach(row.lines(folded: folds, searching: false)) { line in
            let fold = TeamFold(row: line.row, folded: folds.contains(line.row.id)) {
                Haptics.select()
                var folds = FoldedTeams(foldedRaw)
                folds.toggle(line.row.id)
                withAnimation(.quietMotion) { foldedRaw = folds.raw }
            }
            if line.topic.isPlaceholder {
                DeclaredAgentRow(topic: line.topic, depth: line.depth, ancestors: line.ancestors, team: fold)
            } else {
                ChatListRow(
                    topic: line.topic, title: line.topic.title, depth: line.depth, ancestors: line.ancestors, team: fold,
                    managedBy: line.row.managedBy, elsewhere: line.row.elsewhere
                ) {
                    stopping = $0
                }
                .environment(\.inProject, true)
            }
        }
    }

    private var group: ProjectGroup? { model.listing.groups.values.first { $0.name == project } }
    /// Its project record, whose name, colour, and default place the owner sets.
    private var record: ProjectSession? { group?.sharedBy == nil ? model.record(project) : nil }
    /// Leave, Share, Machine, or Run in a Container: none for the Master's project, nor in Simple mode outside a container.
    private var offersSharing: Bool { !isMaster && !(model.simple && group?.sharedBy == nil && group?.machine == nil) }
    private var colorTarget: (project: String, person: String?)? { model.colorTarget(project, group: group?.id) }
    private var isMaster: Bool { model.listing.topics.values.contains { $0.master && model.listing.projectName($0) == project } }
    private var receivedProjectShare: WireReceivedShare? {
        model.shares?.received(group: group?.id)
    }
    private var creates: Bool { model.startsAgents(in: project) }

    /// Who shares this project with this person, or whom this person shares it with.
    private var sharedLine: String? {
        if let by = group?.sharedBy {
            let share = receivedProjectShare
            var line = "Shared by \(by)"
            if share?.state == .unreachable { line += " · \(by)'s Vendetta is not reachable" }
            return line
        }
        let shares = model.shares?.given(project: project) ?? []
        return sharedWith(shares.map { WireShareTo(id: $0.id, name: $0.name) })
    }

    /// A quiet section label: the section's name, its agents by state, and how many.
    private func label(_ title: String, rows: [TreeRow], counts: Bool = false, branch: Bool = false) -> some View {
        let agents = rows.flatMap { [$0.topic] + $0.members }.once
        let byState = counts
            ? AgentState.allCases.filter { $0 != .exited }.map { state in
                StateCount(state: state, count: agents.filter { $0.state == state }.count)
            }
            : []
        return SectionLabel(title: title, counts: byState, branch: branch) {
            Text("\(agents.count)").font(Quiet.Fonts.count).monospacedDigit().foregroundStyle(Quiet.muted)
        }
        .modifier(QuietHeader())
    }

    /// Simple mode's chats: every chat in the project flat, newest first,
    /// whether their agents run or not; the newest six and every one working
    /// or needing the person until Show more.
    @ViewBuilder
    private func simpleChats() -> some View {
        let filter = query.trimmingCharacters(in: .whitespaces)
        let tree = model.listing.tree(filter: filter, exited: true, starting: model.resumingTopics, project: project)
        let section = SimpleHome.sections(tree, activity: model.listing.lastActive).first { $0.title == project }
        let expanded = allChats || !filter.isEmpty
        Group {
            if let section, !section.chats.isEmpty {
                Section {
                    ForEach(section.shown(expanded: expanded)) { topic in
                        ChatListRow(topic: topic, title: topic.title) { stopping = $0 }
                    }
                    let more = section.hidden(expanded: expanded)
                    if more > 0 {
                        Button {
                            Haptics.select()
                            withAnimation(.quietMotion) { allChats = true }
                        } label: {
                            Text("Show \(more) more")
                                .font(Quiet.Fonts.rowSecondary.weight(.medium))
                                .foregroundStyle(Quiet.muted)
                                .frame(minHeight: 36)
                                .padding(.leading, Quiet.Metrics.mark + Quiet.Metrics.markGap)
                        }
                        .buttonStyle(.plain)
                        .listRowInsets(TopicRow.insets)
                        .accessibilityIdentifier("chats-more-\(project)")
                    }
                } header: {
                    SectionLabel(title: "Chats") {
                        Text("\(section.chats.count)").font(Quiet.Fonts.count).monospacedDigit()
                            .foregroundStyle(Quiet.muted)
                    }
                    .modifier(QuietHeader())
                }
            }
        }
        .quietListRows()
    }

    /// This project's floating menu: a new agent, then its tasks and
    /// schedules, each count a grey badge when there is any. Simple mode keeps New Agent.
    private var menuItems: [DockItem] {
        let tasks = model.tasks?.count(in: project) ?? 0
        let schedules = model.schedules?.schedules.filter { $0.tmuxSession == project }.count ?? 0
        var items: [DockItem] = []
        if creates {
            items.append(DockItem(id: "compose", symbol: "square.and.pencil", label: "New Agent", identifier: "project-new-agent"))
        }
        if model.listing.personalHub && !model.simple {
            items.append(
                DockItem(
                    id: "tasks", symbol: "checkmark.circle", label: "Tasks", identifier: "project-tasks", badge: tasks,
                    plainBadge: true))
        }
        // Schedules stay with their owner.
        if group?.sharedBy == nil && !model.simple {
            items.append(
                DockItem(
                    id: "schedules", symbol: "clock", label: "Schedules", identifier: "project-schedules", badge: schedules,
                    plainBadge: true))
        }
        return items
    }

    private func choose(_ item: DockItem) {
        switch item.id {
        case "compose": newAgent = true
        case "tasks": model.show(.projectTasks(project))
        case "schedules": model.show(.projectSchedules(project))
        default: break
        }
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
                .foregroundStyle(declared.failed != nil && state ? Quiet.alarm : Quiet.ink2)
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
    /// The chats it is drawn beneath, the top first.
    var ancestors: [String] = []
    var team: TeamFold? = nil

    var body: some View {
        let file = model.projectFiles.files.first { $0.folder == topic.declared?.folder }
        let agent = model.projectFiles.agent(topic.declared)
        let pending = file?.pending.first { $0.kind == "agent" && $0.id == agent?.id }
        HStack(alignment: .center, spacing: Quiet.Metrics.markGap) {
            RowMark(state: topic.state, size: depth > 0 ? Quiet.Metrics.markNested : Quiet.Metrics.mark,
                    dimmed: topic.state == .exited, bare: true)
            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                HStack(alignment: .center, spacing: 6) {
                    Text(topic.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.muted).lineLimit(1)
                    DeclaredMark(declared: topic.declared, state: false)
                }
                Text(agent?.detail ?? topic.state.label)
                    .font(Quiet.Fonts.rowSecondary)
                    .foregroundStyle(agent?.state == .failed ? Quiet.alarm : Quiet.faint)
                    .lineLimit(2)
            }
            Spacer(minLength: 4)
            if let file, let agent, agent.startable {
                let busy = model.projectBusy.contains(file.folder + "#" + agent.id)
                Button("Start") { Task { await model.startDeclared(folder: file.folder, id: agent.id) } }
                    .buttonStyle(.bordered).controlSize(.small).disabled(busy)
                    .accessibilityIdentifier("declared-start-\(agent.id)")
            } else if let file, let pending {
                ApproveButton(file: file, item: pending)
            }
            if let team { TeamFoldButton(team: team) }
        }
        .padding(.vertical, Quiet.Metrics.rowPad)
        .frame(minHeight: Quiet.Metrics.row2)
        .accessibilityElement(children: .contain)
        .modifier(TeamIndent(topic: topic, depth: depth, ancestors: ancestors, team: team))
        .accessibilityIdentifier("declared-\(agent?.id ?? topic.id)")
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
            .buttonStyle(.bordered).controlSize(.small)
            .disabled(model.projectBusy.contains(file.folder + "#" + item.kind + ":" + item.id))
            .accessibilityIdentifier("approve-\(item.kind)-\(item.id)")
            .confirmationDialog(
                "Approve \(file.label(item))?", isPresented: $confirming, titleVisibility: .visible
            ) {
                // The file as shown: a change since is refused, and the files read again.
                Button("Approve") { Task { await model.approve(item, in: file) } }
            } message: {
                Text(
                    (file.runLine(item).isEmpty ? "" : "\(file.runLine(item))\n\n")
                        + (item.kind == "agent" ? "It starts now and always runs." : "It runs on its schedule from now on."))
            }
    }
}

/// A project's vendetta.toml: its state, Trust while untrusted, what waits
/// for approval, and agents it no longer manages. Its chevron folds it to
/// one line, kept per folder on this device; tapping it opens its details.
struct ProjectFileSection: View {
    @Environment(AppModel.self) private var model
    var file: ProjectFile
    @AppStorage(FileFolds.storageKey) private var foldsRaw = ""
    @State private var trusting = false
    @State private var untrusting = false
    @State private var info = false

    var body: some View {
        let folded = FileFolds(foldsRaw).folded(file)
        let superseded = file.agents.filter { $0.state == .superseded }
        Section {
            HStack(alignment: folded ? .center : .firstTextBaseline, spacing: 10) {
                Button { info = true } label: {
                    HStack(alignment: folded ? .center : .firstTextBaseline, spacing: 10) {
                        Image(systemName: file.state == .trusted ? "checkmark.shield" : "doc.text")
                            .foregroundStyle(.secondary)
                        if folded { foldedLine } else { details }
                        Spacer(minLength: 4)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint("Shows what the file declares")
                .accessibilityIdentifier("file-section-info")
                if !folded && file.canTrust {
                    Button("Trust") { trusting = true }
                        .buttonStyle(.borderedProminent).controlSize(.small)
                        .disabled(model.projectBusy.contains(file.folder))
                        .accessibilityIdentifier("trust-project")
                }
                Button {
                    Haptics.select()
                    var folds = FileFolds(foldsRaw)
                    folds.toggle(file)
                    withAnimation(.snappy) { foldsRaw = folds.raw }
                } label: {
                    Image(systemName: "chevron.down")
                        .font(.caption.weight(.bold))
                        .foregroundStyle(.secondary)
                        .rotationEffect(.degrees(folded ? -90 : 0))
                        .frame(minWidth: 32, minHeight: 32)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(folded ? "Show vendetta.toml" : "Fold vendetta.toml")
                .accessibilityIdentifier("file-section-fold")
            }
            .padding(.vertical, folded ? 0 : 2)
            .contextMenu {
                Button("Details", systemImage: "info.circle") { info = true }
                if file.canUntrust {
                    Button("Stop Trusting…", systemImage: "xmark.shield", role: .destructive) { untrusting = true }
                }
            }
            if !folded {
                ForEach(file.pending, id: \.key) { item in
                    HStack {
                        Text(file.label(item)).font(.subheadline)
                        Spacer()
                        ApproveButton(file: file, item: item)
                    }
                }
                ForEach(superseded) { agent in
                    HStack {
                        Text(agent.title).font(.subheadline)
                        Spacer()
                        Text(agent.detail).font(.caption).foregroundStyle(.secondary)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        } header: {
            if !folded { SectionLabel(title: "Project file").modifier(QuietHeader()) }
        }
        .modifier(TrustDialogs(file: file, trusting: $trusting, untrusting: $untrusting))
        .sheet(isPresented: $info) { ProjectFileInfo(folder: file.folder) }
    }

    /// Folded: the file's name and state, nothing else.
    private var foldedLine: some View {
        HStack(spacing: 6) {
            Text("vendetta.toml").font(.subheadline.weight(.medium).monospaced()).foregroundStyle(Quiet.ink).lineLimit(1)
            Text(file.stateLine)
                .font(.caption.weight(.semibold))
                .foregroundStyle(file.error != nil ? Quiet.alarm : Color.secondary)
                .lineLimit(1)
        }
        .accessibilityElement(children: .combine)
    }

    private var details: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("vendetta.toml").font(.body.weight(.medium).monospaced()).foregroundStyle(Quiet.ink).lineLimit(1).fixedSize()
            Text(file.stateLine)
                .font(.caption.weight(.semibold))
                .foregroundStyle(file.error != nil ? Quiet.alarm : Color.secondary)
            Text(file.folder).font(.caption.monospaced()).foregroundStyle(.secondary)
                .lineLimit(1).truncationMode(.head)
            if file.error == nil && (file.state == .untrusted || file.state == .trusted) {
                Text(counts).font(.caption).foregroundStyle(.secondary)
            }
            Text(file.note)
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if let error = file.error {
                Text(error)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(3)
            }
        }
    }

    private var counts: String {
        let agents = file.agents.count
        let schedules = file.schedules.count
        return "\(agents) agent\(agents == 1 ? "" : "s") and \(schedules) schedule\(schedules == 1 ? "" : "s")"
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
                    (file.trustSummary.isEmpty ? "It declares nothing yet." : file.trustSummary.joined(separator: "\n"))
                        + "\n\nThese start now and always run. Anything added to the file later waits for your approval.")
            }
            .confirmationDialog("Stop trusting \(file.project)'s vendetta.toml?", isPresented: $untrusting, titleVisibility: .visible) {
                Button("Stop Trusting", role: .destructive) { Task { await model.trust(file, false) } }
            } message: {
                Text("Its agents keep running as ordinary agents, and its schedules are removed.")
            }
    }
}

/// Everything a project file's listing says: its folder, state and error,
/// its agents and schedules, what waits for approval, and Trust or Untrust.
/// Prompts and briefs never reach the app.
struct ProjectFileInfo: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var folder: String
    @State private var trusting = false
    @State private var untrusting = false

    var body: some View {
        NavigationStack {
            Group {
                if let file = model.projectFiles.files.first(where: { $0.folder == folder }) {
                    content(file).modifier(TrustDialogs(file: file, trusting: $trusting, untrusting: $untrusting))
                } else {
                    ContentUnavailableView("No vendetta.toml", systemImage: "doc.text", description: Text(folder))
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

    private func content(_ file: ProjectFile) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                RuledTable {
                    RuledRow("Project", file.project)
                    RuledRow("Folder", file.folder, mono: true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(file.stateLine)
                            .font(Quiet.Fonts.rowTitle)
                            .foregroundStyle(file.error != nil ? Quiet.alarm : Quiet.ink)
                        Text(file.note)
                            .font(Quiet.Fonts.rowSecondary)
                            .foregroundStyle(Quiet.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityElement(children: .combine)
                }
                if let error = file.error {
                    Text(error)
                        .font(Quiet.Fonts.figure)
                        .foregroundStyle(Quiet.alarm)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .quietInset()
                        .accessibilityIdentifier("file-info-error")
                }
                if file.canTrust || file.canUntrust {
                    HStack(spacing: 20) {
                        if file.canTrust {
                            Button("Trust This Folder…", systemImage: "checkmark.shield") { trusting = true }
                                .disabled(model.projectBusy.contains(file.folder))
                                .accessibilityIdentifier("file-info-trust")
                        }
                        if file.canUntrust {
                            Button("Stop Trusting…", systemImage: "xmark.shield", role: .destructive) { untrusting = true }
                                .tint(Quiet.alarm)
                                .disabled(model.projectBusy.contains(file.folder))
                                .accessibilityIdentifier("file-info-untrust")
                        }
                    }
                    .font(Quiet.Fonts.label.weight(.medium))
                    .padding(.top, 12)
                }
                Text(Kit.constants.trustNote)
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 10)
                if !file.agents.isEmpty {
                    fileSection("Agents", file.agents.count)
                    ForEach(file.agents) { agent in
                        VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                            HStack(spacing: 6) {
                                Text(agent.title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                                if agent.name?.isEmpty == false {
                                    Text(agent.id).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
                                }
                            }
                            Text(file.run(agent)).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink2)
                            Text(agent.detail).font(Quiet.Fonts.meta)
                                .foregroundStyle(agent.state == .failed ? Quiet.alarm : Quiet.muted)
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
                            Text(schedule.id).font(Quiet.Fonts.rowTitle.monospaced()).foregroundStyle(Quiet.ink)
                            Text(schedule.when).font(Quiet.Fonts.rowSecondary).foregroundStyle(Quiet.ink2)
                            Text(schedule.target).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                            if let cwd = schedule.cwd {
                                Text(cwd).font(Quiet.Fonts.time).foregroundStyle(Quiet.muted)
                                    .lineLimit(1).truncationMode(.head)
                            }
                        }
                        .fileRow(last: schedule.id == file.schedules.last?.id)
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("file-info-schedule-\(schedule.id)")
                    }
                }
                if !file.pending.isEmpty {
                    fileSection("Awaiting approval", file.pending.count)
                    ForEach(file.pending, id: \.key) { item in
                        HStack {
                            VStack(alignment: .leading, spacing: Quiet.Metrics.lineGap) {
                                Text(file.label(item)).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
                                if let schedule = item.schedule {
                                    Text(schedule.when).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted)
                                }
                                let run = item.agent.map(file.run) ?? item.schedule.map(\.target) ?? ""
                                if !run.isEmpty { Text(run).font(Quiet.Fonts.meta).foregroundStyle(Quiet.muted) }
                            }
                            Spacer()
                            ApproveButton(file: file, item: item)
                        }
                        .fileRow(last: item.key == file.pending.last?.key)
                    }
                }
            }
            .padding(.horizontal, Quiet.Metrics.gutter)
            .padding(.bottom, 24)
        }
        .background(Quiet.paper)
    }

    /// A section's label with how many it holds, in mono.
    private func fileSection(_ title: String, _ count: Int) -> some View {
        SectionLabel(title: title) {
            Text("\(count)").font(Quiet.Fonts.count).monospacedDigit().foregroundStyle(Quiet.muted)
        }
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

private struct InProjectKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// Rows on a project's own screen, which leave out its container's name.
    var inProject: Bool {
        get { self[InProjectKey.self] }
        set { self[InProjectKey.self] = newValue }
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
            || color != (project.color ?? model.projectColor(project.name) ?? 0) || place != project.defaultPlace
    }

    var body: some View {
        NavigationStack {
            Form {
                if !project.isChats {
                    Section("Name") {
                        TextField("Name", text: $name)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                            .accessibilityIdentifier("project-settings-name")
                    }
                }
                Section("Color") {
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
                                            Image(systemName: "checkmark").font(.system(size: 13, weight: .bold)).foregroundStyle(.white)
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
                if !project.places.isEmpty {
                    Section {
                        ForEach(project.places, id: \.place) { option in
                            let starts = ProjectPlace.starts(option)
                            Button {
                                Haptics.select()
                                place = option.place
                            } label: {
                                HStack(spacing: 12) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(ProjectPlace.title(option.place)).foregroundStyle(starts ? Quiet.ink : Quiet.muted)
                                        let detail = ProjectPlace.detail(option)
                                        if !detail.isEmpty {
                                            Text(detail).font(.caption).foregroundStyle(Quiet.muted)
                                        }
                                        Text(ProjectPlace.status(option)).font(.caption)
                                            .foregroundStyle(starts ? Quiet.muted : Quiet.alarm)
                                    }
                                    Spacer(minLength: 4)
                                    if option.place == place {
                                        Image(systemName: "checkmark").font(.body.weight(.semibold)).foregroundStyle(Color.app)
                                    }
                                }
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .disabled(!starts && option.place != place)
                            .accessibilityAddTraits(option.place == place ? .isSelected : [])
                            .accessibilityIdentifier("project-settings-place-\(option.place)")
                        }
                    } header: {
                        Text("Default place")
                    } footer: {
                        Text("New agents start here unless you pick another place.")
                    }
                }
            }
            .navigationTitle(project.isChats ? project.name : "Project Settings")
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
                color = project.color ?? model.projectColor(project.name) ?? 0
                place = project.defaultPlace
            }
        }
    }

    private func save() {
        saving = true
        let old = project.name
        let new = name.trimmingCharacters(in: .whitespacesAndNewlines)
        Task {
            let ok = await model.setProject(
                project, name: project.isChats ? nil : new, color: color, defaultPlace: place)
            saving = false
            guard ok else { return }
            if !project.isChats && new != old { model.renamedProject(from: old, to: new) }
            dismiss()
        }
    }
}
