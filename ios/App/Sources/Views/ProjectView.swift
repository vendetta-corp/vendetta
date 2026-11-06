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
        let section = model.pins.arrange(model.listing.tree(starting: model.resumingTopics, project: project)).sections
            .first { $0.title == project }
            .map { $0.matching(query) }
        let pending = model.startingAgents(in: project)
        let topics = section?.topics ?? []
        // A team with anyone still running is live.
        let rows = section?.rows ?? []
        let live = rows.filter { ([$0.topic] + $0.members).contains { $0.state != .exited } }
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
            "Stop \(stopping.map { model.listing.displayName($0.id) } ?? "")?",
            isPresented: Binding(get: { stopping != nil }, set: { if !$0 { stopping = nil } }), titleVisibility: .visible
        ) {
            if let topic = stopping {
                Button("Stop Agent", role: .destructive) { Task { await model.stop(topic: topic.id) } }
            }
        } message: {
            Text("The agent process exits; its conversation is kept and can be resumed.")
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

    /// A chat, and its team's members beneath it.
    @ViewBuilder
    private func team(_ row: TreeRow) -> some View {
        let folded = FoldedTeams(foldedRaw).contains(row.id)
        let fold = TeamFold(row: row, folded: folded) {
            Haptics.select()
            var folds = FoldedTeams(foldedRaw)
            folds.toggle(row.id)
            withAnimation(.snappy) { foldedRaw = folds.raw }
        }
        ChatListRow(topic: row.topic, title: row.topic.title, team: fold) { stopping = $0 }
        ForEach(row.shownMembers(folded: folded, searching: false)) {
            ChatListRow(topic: $0, title: $0.title, nested: true) { stopping = $0 }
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
