import MuxscopeKit
import SwiftUI

/// One project with all of its agents: live chats, exited chats, and exited
/// conversations to resume, plus its tasks, schedules, and pin. Its managers'
/// teams show beneath them, members from other projects included.
struct ProjectView: View {
    @Environment(AppModel.self) private var model
    let project: String
    @State private var stopping: Topic?
    @State private var resuming: HistoryEntry?
    @State private var newAgent = false
    /// Filters the project's agents by name.
    @State private var query = ""
    /// Managers whose teams are folded, as the chat list keeps them.
    @AppStorage(FoldedTeams.storageKey) private var foldedRaw = ""

    var body: some View {
        let listed = model.pins.arrange(model.listing.tree(starting: model.resumingTopics, project: project)).sections
            .first { $0.title == project }
        // Declared agents with no chat yet show from the project's file, in their teams.
        let section = model.projectFiles.placing(listed, project: project, history: model.history)
            .map { $0.matching(query) }
        let files = model.projectFiles.files(in: project)
        let pending = model.startingAgents(in: project)
        let topics = section?.topics ?? []
        // A team with anyone still running is live, as is one its file keeps running.
        let rows = section?.rows ?? []
        let live = rows.filter { ([$0.topic] + $0.members).contains { $0.state != .exited || $0.declared != nil } }
        let exited = rows.filter { row in !live.contains { $0.id == row.id } }
        let chats = Set(topics.map(\.id))
        // Exited conversations without a chat here, ready to resume.
        let resumable = model.history.filter { entry in
            entry.exited && entry.project == project && !(entry.topic.map(chats.contains) ?? false)
                && TreeSection.matches(entry.title, query)
        }
        let pinned = model.pins.pinned(project: project)
        List {
            Section {
                shortcuts
            }
            .listRowInsets(EdgeInsets(top: 8, leading: 16, bottom: 8, trailing: 16))
            ForEach(files) { ProjectFileSection(file: $0) }
            if !live.isEmpty || !pending.isEmpty {
                Section("Agents · \(live.flatMap { [$0.topic] + $0.members }.count + pending.count)") {
                    ForEach(live) { team($0) }
                    ForEach(pending) { PendingAgentRow(agent: $0) }
                }
            }
            if !exited.isEmpty {
                Section("Exited · \(exited.flatMap { [$0.topic] + $0.members }.count)") {
                    ForEach(exited) { team($0) }
                }
            }
            if !resumable.isEmpty {
                Section {
                    ForEach(resumable) { entry in
                        Button { resuming = entry } label: { HistoryRow(entry: entry) }
                            .buttonStyle(.plain)
                    }
                } header: {
                    Text("Resume")
                } footer: {
                    Text("Earlier conversations in this project. Resuming starts a new pane in its Agents window.")
                }
            }
            if topics.isEmpty && resumable.isEmpty && !query.trimmingCharacters(in: .whitespaces).isEmpty {
                ContentUnavailableView.search(text: query).listRowBackground(Color.clear)
            } else if topics.isEmpty && resumable.isEmpty && pending.isEmpty {
                ContentUnavailableView {
                    Label("No Agents", systemImage: "terminal")
                } description: {
                    Text("Nothing is running in \(project) right now.")
                } actions: {
                    Button("New Agent") { newAgent = true }.buttonStyle(.borderedProminent)
                }
                .listRowBackground(Color.clear)
            }
        }
        .navigationTitle(project)
        .searchable(text: $query, prompt: "Search \(project)")
        .toolbar {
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
        .sheet(isPresented: $newAgent) { NewAgentSheet(project: project, here: true) }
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
            Text("Restores the conversation in a new pane of \(project)'s Agents window.")
        }
        .refreshable { await model.refreshHistory() }
        .task { await model.refreshHistory() }
        .animation(.snappy, value: topics.map(\.id))
        .accessibilityIdentifier("project-view")
    }

    /// A chat, and its team's members beneath it, at any depth.
    @ViewBuilder
    private func team(_ row: TreeRow) -> some View {
        let folds = FoldedTeams(foldedRaw)
        ForEach(row.lines(folded: folds, searching: false)) { line in
            let fold = TeamFold(row: line.row, folded: folds.contains(line.id)) {
                Haptics.select()
                var folds = FoldedTeams(foldedRaw)
                folds.toggle(line.id)
                withAnimation(.snappy) { foldedRaw = folds.raw }
            }
            if line.topic.isPlaceholder {
                DeclaredAgentRow(topic: line.topic, depth: line.depth, team: fold)
            } else {
                ChatListRow(topic: line.topic, title: line.topic.title, depth: line.depth, team: fold) { stopping = $0 }
            }
        }
    }

    /// Tasks, schedules, and a new agent for this project, one tap away.
    private var shortcuts: some View {
        let tasks = model.tasks?.count(in: project) ?? 0
        let schedules = model.schedules?.schedules.filter { $0.tmuxSession == project }.count ?? 0
        return HStack(spacing: 10) {
            if model.listing.personalHub {
                shortcut("Tasks", count: tasks, symbol: "checklist") { model.show(.projectTasks(project)) }
            }
            shortcut("Schedules", count: schedules, symbol: "calendar.badge.clock") { model.show(.projectSchedules(project)) }
            shortcut("New Agent", count: nil, symbol: "plus.bubble") { newAgent = true }
        }
    }

    private func shortcut(_ title: String, count: Int?, symbol: String, action: @escaping () -> Void) -> some View {
        Button {
            Haptics.select()
            action()
        } label: {
            VStack(spacing: 4) {
                Image(systemName: symbol).font(.title3)
                Text(count.map { "\(title) · \($0)" } ?? title)
                    .font(.caption.weight(.medium))
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
            }
            .frame(maxWidth: .infinity, minHeight: 56)
            .foregroundStyle(.tint)
            .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// Marks an agent its project's muxscope.toml declares, with its pause or
/// failure when `state`. Monochrome but for a failure.
struct DeclaredMark: View {
    var declared: WireDeclared?
    var state = true

    var body: some View {
        if let declared {
            let label = state ? declared.stateLabel : nil
            Text(label.map { "declared · \($0)" } ?? "declared")
                .font(.caption2.weight(.medium))
                .foregroundStyle(declared.failed != nil && state ? Color.red : Color.secondary)
                .padding(.horizontal, 5)
                .padding(.vertical, 1)
                .overlay(Capsule().strokeBorder(Color.secondary.opacity(0.5), lineWidth: 0.5))
                .lineLimit(1)
                .fixedSize()
                .accessibilityLabel("Declared in muxscope.toml" + (declared.stateLabel.map { ", \($0)" } ?? ""))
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
        let file = model.projectFiles.files.first { $0.folder == topic.declared?.folder }
        let agent = model.projectFiles.agent(topic.declared)
        let pending = file?.pending.first { $0.kind == "agent" && $0.id == agent?.id }
        HStack(spacing: 12) {
            AgentAvatar(name: topic.title, state: topic.state, size: depth > 0 ? 42 : 52)
                .opacity(topic.state == .exited ? 0.55 : 1)
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(topic.title).font(.body.weight(.medium)).lineLimit(1)
                    DeclaredMark(declared: topic.declared, state: false)
                }
                Text(agent?.detail ?? topic.state.label)
                    .font(.subheadline)
                    .foregroundStyle(agent?.state == .failed ? Color.red : Color.secondary)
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
        .accessibilityElement(children: .contain)
        .listRowInsets(TopicRow.insets(depth: depth))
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

/// A project's muxscope.toml: its state, Trust while untrusted, what waits
/// for approval, and agents it no longer manages.
struct ProjectFileSection: View {
    @Environment(AppModel.self) private var model
    var file: ProjectFile
    @State private var trusting = false
    @State private var untrusting = false

    var body: some View {
        let superseded = file.agents.filter { $0.state == .superseded }
        Section {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Image(systemName: file.state == .trusted ? "checkmark.shield" : "doc.text")
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text("muxscope.toml").font(.body.weight(.medium).monospaced())
                        Text(file.state.label)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(file.state == .invalid ? Color.red : Color.secondary)
                    }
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
                            .textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 4)
                if file.canTrust {
                    Button("Trust") { trusting = true }
                        .buttonStyle(.borderedProminent).controlSize(.small)
                        .disabled(model.projectBusy.contains(file.folder))
                        .accessibilityIdentifier("trust-project")
                }
            }
            .padding(.vertical, 2)
            .contextMenu {
                if file.canUntrust {
                    Button("Stop Trusting…", systemImage: "xmark.shield", role: .destructive) { untrusting = true }
                }
            }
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
        } header: {
            Text("Project File")
        }
        .confirmationDialog("Trust \(file.project)'s muxscope.toml?", isPresented: $trusting, titleVisibility: .visible) {
            Button("Trust") { Task { await model.trust(file) } }
        } message: {
            // Exactly what starts, as shown; a file changed since is refused.
            Text(
                (file.trustSummary.isEmpty ? "It declares nothing yet." : file.trustSummary.joined(separator: "\n"))
                    + "\n\nThese start now and always run. Anything added to the file later waits for your approval.")
        }
        .confirmationDialog("Stop trusting \(file.project)'s muxscope.toml?", isPresented: $untrusting, titleVisibility: .visible) {
            Button("Stop Trusting", role: .destructive) { Task { await model.trust(file, false) } }
        } message: {
            Text("Its agents keep running as ordinary agents, and its schedules are removed.")
        }
    }

    private var counts: String {
        let agents = file.agents.count
        let schedules = file.schedules.count
        return "\(agents) agent\(agents == 1 ? "" : "s") and \(schedules) schedule\(schedules == 1 ? "" : "s")"
    }
}
