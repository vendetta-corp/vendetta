import MuxscopeKit
import SwiftUI

/// The home screen's two lists.
enum HomeTab: String, CaseIterable, Identifiable {
    case chats = "Chats", history = "History"
    var id: Self { self }
}

/// Chats and History, under the search field at the top of each list.
struct HomeTabs: View {
    @Binding var tab: HomeTab

    var body: some View {
        Picker("View", selection: $tab) {
            ForEach(HomeTab.allCases) { Text($0.rawValue).tag($0) }
        }
        .pickerStyle(.segmented)
        .listRowSeparator(.hidden)
        .listRowInsets(EdgeInsets(top: 4, leading: 16, bottom: 8, trailing: 16))
        .accessibilityIdentifier("home-tab")
    }
}

/// Muxscope's activity history, like the TUI's: live agents first, then exited
/// conversations newest first. Live ones open their chat; exited ones resume.
struct HistoryList: View {
    @Environment(AppModel.self) private var model
    var query: String
    @Binding var tab: HomeTab
    @State private var resuming: HistoryEntry?
    @State private var deleting: HistoryDeletion?
    @State private var loaded = false

    var body: some View {
        let entries = model.history.filter { $0.matches(query) }
        let live = entries.filter { !$0.exited }
        let exited = entries.filter(\.exited)
        List {
            HomeTabs(tab: $tab)
            if !loaded && model.history.isEmpty {
                Section { ForEach(0..<5, id: \.self) { _ in SkeletonRow() } }
            } else if let error = model.historyError, model.history.isEmpty {
                ContentUnavailableView("History Unavailable", systemImage: "clock.badge.exclamationmark", description: Text(error))
            } else if entries.isEmpty && !query.isEmpty {
                ContentUnavailableView.search(text: query)
            } else if entries.isEmpty {
                ContentUnavailableView(
                    "No History Yet", systemImage: "clock",
                    description: Text("Conversations appear here once Muxscope sees them."))
            }
            if !live.isEmpty {
                Section { ForEach(live) { row($0) } } header: { header("Live", count: live.count) }
            }
            if !exited.isEmpty {
                Section { ForEach(exited) { row($0) } } header: { header("Exited", count: exited.count) }
            }
        }
        .listStyle(.plain)
        // As dense as the chat list: headers sit right on their rows.
        .listSectionSpacing(0)
        .environment(\.defaultMinListHeaderHeight, 0)
        .refreshable { await model.refreshHistory() }
        .task(id: model.link == .online) {
            // Opened before the connection, as at launch, it waits for it.
            guard model.link == .online else { return }
            await model.refreshHistory()
            loaded = true
        }
        .confirmationDialog(
            "Resume \(resuming?.title ?? "")?", isPresented: Binding(get: { resuming != nil }, set: { if !$0 { resuming = nil } }),
            titleVisibility: .visible
        ) {
            if let entry = resuming {
                Button("Resume") { Task { await model.resume(entry) } }
            }
        } message: {
            Text("Restores the conversation in a new pane of \(resuming?.project ?? "its project")'s Agents window.")
        }
        .confirmationDialog(
            "Delete \(deleting?.title ?? "")?", isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
            titleVisibility: .visible
        ) {
            if let deletion = deleting {
                Button("Delete", role: .destructive) { Task { await model.delete(deletion) } }
            }
        } message: {
            if let deletion = deleting {
                Text(Self.deletes(deletion))
            }
        }
    }

    /// What a deletion takes with it, and what it keeps.
    static func deletes(_ deletion: HistoryDeletion) -> String {
        let places = deletion.places.isEmpty
            ? "It has no chats or topics."
            : "Also deletes " + ListFormatter.localizedString(byJoining: deletion.places.map(\.label)) + "."
        return places + " The conversation's files stay on the computer."
    }

    private func askToDelete(_ entry: HistoryEntry) {
        Task {
            if let plan = await model.planDeletion(entry) { deleting = plan }
        }
    }

    /// Small, like the chat list's project headers.
    private func header(_ title: String, count: Int) -> some View {
        HStack(spacing: 6) {
            Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(.primary)
            Text("\(count)").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            Spacer()
        }
        .textCase(nil)
        .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
    }

    private func row(_ entry: HistoryEntry) -> some View {
        // One this device is resuming opens its chat, if any, rather than resuming again.
        let exited = model.shownState(entry) == .exited
        return Button {
            if let topic = entry.topic, model.state.topics[topic] != nil, !exited {
                model.show(.topic(topic))
            } else if exited {
                resuming = entry
            } else if let topic = entry.topic, model.state.topics[topic] != nil {
                model.show(.topic(topic))
            }
        } label: {
            HistoryRow(entry: entry)
        }
        .buttonStyle(.plain)
        .listRowInsets(TopicRow.insets)
        .swipeActions(edge: .trailing) {
            if exited {
                Button { resuming = entry } label: { Label("Resume", systemImage: "play.fill") }.tint(.green)
                Button { askToDelete(entry) } label: { Label("Delete", systemImage: "trash") }.tint(.red)
            }
        }
        .contextMenu {
            if exited {
                Button { resuming = entry } label: { Label("Resume", systemImage: "play.fill") }
            }
            if let topic = entry.topic, model.state.topics[topic] != nil {
                Button { model.show(.topic(topic)) } label: { Label("Open Chat", systemImage: "bubble.left") }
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

    var body: some View {
        let state = model.shownState(entry)
        let exited = state == .exited
        HStack(spacing: 12) {
            AgentAvatar(
                name: entry.title, state: state, picture: entry.topic.flatMap { model.state.topics[$0]?.picture }, size: 44)
                .opacity(exited ? 0.55 : 1)
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline) {
                    Text(entry.title).font(.body.weight(.medium)).lineLimit(1)
                        .foregroundStyle(exited ? Color.secondary : Color.primary)
                    Spacer(minLength: 4)
                    // An agent still starting has no activity yet.
                    if entry.updated.timeIntervalSince1970 > 0 {
                        Text(entry.updated, format: .relative(presentation: .numeric, unitsStyle: .narrow))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                HStack(spacing: 6) {
                    Text(entry.project).lineLimit(1)
                    if !entry.provider.isEmpty {
                        Text("·")
                        Text(entry.provider.capitalized)
                    }
                    Spacer(minLength: 4)
                    if model.deletingHistory.contains(entry.id) {
                        Spinner(color: .red, lineWidth: 1.8).frame(width: 14, height: 14)
                            .accessibilityLabel("Deleting")
                    } else if exited {
                        Label("Resume", systemImage: "play.circle").labelStyle(.iconOnly).foregroundStyle(.green)
                    } else {
                        StateIcon(state: state)
                    }
                }
                .font(.subheadline).foregroundStyle(.secondary)
            }
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityValue(state.label)
        .accessibilityHint(exited ? "Resumes this conversation" : "Opens its chat")
    }
}

/// A small state symbol for rows that have room for one.
struct StateIcon: View {
    let state: AgentState

    var body: some View {
        Group {
            if state == .starting {
                Spinner(color: state.color, lineWidth: 1.8).frame(width: 12, height: 12)
            } else {
                Circle().fill(state.color).frame(width: 8, height: 8)
            }
        }
        .accessibilityLabel(state.label)
    }
}

/// Starts an agent in any project, including ones without agents right now.
struct NewAgentSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var project: String?
    @State private var query = ""
    @State private var provider = ""
    @State private var starting: String?

    static let providers = [("", "Default"), ("claude", "Claude"), ("codex", "Codex"), ("omp", "OMP"), ("opencode", "OpenCode")]

    var body: some View {
        let live = Dictionary(grouping: model.state.tree(filter: "").sections, by: \.title).mapValues { $0.first?.topics.count ?? 0 }
        let projects = model.projects.filter { query.isEmpty || $0.name.localizedCaseInsensitiveContains(query) }
        NavigationStack {
            List {
                Section {
                    Picker("Provider", selection: $provider) {
                        ForEach(Self.providers, id: \.0) { Text($0.1).tag($0.0) }
                    }
                }
                Section("Project") {
                    if model.projects.isEmpty {
                        ProgressView().frame(maxWidth: .infinity)
                    }
                    ForEach(projects) { session in
                        Button {
                            start(session)
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "folder.fill").foregroundStyle(.tint).frame(width: 28)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(session.name).font(.body.weight(.medium)).foregroundStyle(Color.primary)
                                    Text(session.cwd.replacingOccurrences(of: "/home/[^/]+", with: "~", options: .regularExpression))
                                        .font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                                }
                                Spacer()
                                if starting == session.name {
                                    ProgressView()
                                } else if let count = live[session.name], count > 0 {
                                    Text("\(count) live").font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                        .disabled(starting != nil)
                        .accessibilityHint("Starts an agent in this project")
                    }
                }
            }
            .searchable(text: $query, prompt: "Projects")
            .navigationTitle("New Agent")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
            .task {
                if let project { query = project }
                await model.refreshProjects()
            }
        }
    }

    private func start(_ session: ProjectSession) {
        starting = session.name
        Task {
            let started = await model.startAgent(in: session, provider: provider.isEmpty ? nil : provider)
            starting = nil
            if started { dismiss() }
        }
    }
}

/// Pinned projects and chats: drag to reorder, swipe to unpin.
struct PinsSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let pins = model.pins
        NavigationStack {
            List {
                Section("Projects") {
                    if pins.projects.isEmpty { Text("Pin a project from its header.").foregroundStyle(.secondary) }
                    ForEach(pins.projects, id: \.self) { Label($0, systemImage: "folder") }
                        .onMove { from, to in model.updatePins { $0.projects.move(fromOffsets: from, toOffset: to) } }
                        .onDelete { offsets in model.updatePins { $0.projects.remove(atOffsets: offsets) } }
                }
                Section("Chats") {
                    if pins.chats.isEmpty { Text("Pin a chat by swiping it right.").foregroundStyle(.secondary) }
                    ForEach(pins.chats, id: \.self) { chat in
                        Label(model.state.displayName(chat), systemImage: "bubble.left")
                    }
                    .onMove { from, to in model.updatePins { $0.chats.move(fromOffsets: from, toOffset: to) } }
                    .onDelete { offsets in model.updatePins { $0.chats.remove(atOffsets: offsets) } }
                }
            }
            .environment(\.editMode, .constant(.active))
            .navigationTitle("Pinned")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

/// The overview: what needs you, what works, what is ready or ended, what is
/// scheduled next, and today's tasks, as the server prepares them.
struct OverviewView: View {
    @Environment(AppModel.self) private var model
    @State private var resuming: HistoryEntry?
    @State private var stopping: Topic?

    /// Changes whenever an agent appears, leaves, or changes state.
    private var agentStates: String {
        model.state.topics.sorted { $0.key < $1.key }.map { "\($0.key):\($0.value.state.rawValue)" }.joined(separator: ",")
    }

    var body: some View {
        List {
            if let overview = model.overview {
                content(overview)
            } else if let error = model.overviewError {
                ContentUnavailableView("Overview Unavailable", systemImage: "square.grid.2x2", description: Text(error))
            } else {
                Section { ForEach(0..<5, id: \.self) { _ in SkeletonRow() } }
            }
        }
        .navigationTitle("Overview")
        .refreshable { await model.refreshOverview() }
        // Reread when agents change, and each minute for the clock-driven parts.
        .task(id: agentStates) { await model.refreshOverview() }
        .task {
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 60_000_000_000)
                await model.refreshOverview()
            }
        }
        .confirmationDialog(
            "Resume \(resuming?.title ?? "")?", isPresented: Binding(get: { resuming != nil }, set: { if !$0 { resuming = nil } }),
            titleVisibility: .visible
        ) {
            if let entry = resuming {
                Button("Resume") {
                    Task {
                        await model.resume(entry)
                        await model.refreshOverview()
                    }
                }
            }
        } message: {
            Text("Restores the conversation in a new pane of \(resuming?.project ?? "its project")'s Agents window.")
        }
        .confirmationDialog(
            "Stop \(stopping.map { model.state.displayName($0.id) } ?? "")?",
            isPresented: Binding(get: { stopping != nil }, set: { if !$0 { stopping = nil } }), titleVisibility: .visible
        ) {
            if let topic = stopping {
                Button("Stop Agent", role: .destructive) { Task { await model.stop(topic: topic.id) } }
            }
        } message: {
            Text("The agent process exits; its conversation is kept and can be resumed from History.")
        }
    }

    @ViewBuilder
    private func content(_ overview: Overview) -> some View {
        let wire = overview.wire
        Section {
            VStack(alignment: .leading, spacing: 4) {
                Text(overview.headline).font(.title2.weight(.semibold))
                Text(
                    "\(wire.attention.count) need you · \(wire.running.count) working · \(wire.ready.count) ready"
                        + (wire.tasks.available ? " · \(wire.tasks.items.count) today" : "")
                )
                .font(.subheadline).foregroundStyle(.secondary)
                if let error = model.overviewError {
                    Text("Not current: \(error)").font(.caption).foregroundStyle(.orange)
                }
            }
            .padding(.vertical, 4)
            .accessibilityElement(children: .combine)
        }
        agentSection("Needs You", wire.attention, empty: "Nothing needs you.")
        agentSection("Working", wire.running, empty: "No agent is working.")
        agentSection("Ready", wire.ready, empty: "No agent is waiting for a prompt.", latest: true)
        Section("Coming Up") {
            if !wire.schedules.available {
                nothing("Schedules are unavailable.")
            } else {
                if !wire.schedules.worker_running {
                    Label("The schedule worker is stopped", systemImage: "exclamationmark.triangle")
                        .font(.subheadline).foregroundStyle(.orange)
                }
                if wire.schedules.next.isEmpty && wire.schedules.problems.isEmpty {
                    nothing(
                        wire.schedules.paused == 0
                            ? "Nothing scheduled." : "Nothing scheduled to run; \(wire.schedules.paused) paused.")
                }
                ForEach(Array((wire.schedules.next + wire.schedules.problems).enumerated()), id: \.offset) { _, schedule in
                    scheduleRow(schedule, zone: .current)
                }
                if wire.schedules.paused > 0 && !(wire.schedules.next.isEmpty && wire.schedules.problems.isEmpty) {
                    nothing("\(wire.schedules.paused) paused.")
                }
            }
        }
        Section("Today") {
            if !wire.tasks.available {
                nothing("Personal tasks are off or unreadable.")
            } else if wire.tasks.items.isEmpty {
                nothing("Nothing due today.")
            }
            ForEach(wire.tasks.items, id: \.id) { task in
                Button { model.show(.task(task.id)) } label: {
                    HStack(alignment: .firstTextBaseline) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(task.title).font(.body.weight(.medium)).lineLimit(2)
                            if let project = task.project {
                                Text(project).font(.subheadline).foregroundStyle(.secondary)
                            }
                        }
                        Spacer(minLength: 8)
                        Text(Overview.due(task, zone: overview.zone))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(task.overdue ? Color.red : Color.secondary)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        Section("Projects") {
            if wire.projects.isEmpty {
                nothing("No agents are running.")
            }
            ForEach(wire.projects, id: \.name) { project in
                Button { model.show(.project(project.name)) } label: {
                    HStack {
                        Text(project.name).font(.body.weight(.medium)).lineLimit(1)
                        Spacer(minLength: 8)
                        if project.attention > 0 { countBadge(project.attention, state: .question) }
                        if project.running > 0 { countBadge(project.running, state: .running) }
                        if project.ready > 0 { countBadge(project.ready, state: .idle) }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        agentSection("Recently Ended", wire.ended, empty: "No conversation ended in the last day.")
    }

    private func nothing(_ text: String) -> some View {
        Text(text).font(.subheadline).foregroundStyle(.secondary)
    }

    private func countBadge(_ value: UInt32, state: AgentState) -> some View {
        HStack(spacing: 4) {
            StateIcon(state: state)
            Text("\(value)").font(.caption.weight(.semibold)).monospacedDigit()
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder
    /// `latest`: each agent's peek shows only its last message, so a long list stays short.
    private func agentSection(_ title: String, _ agents: [WireOverviewAgent], empty: String, latest: Bool = false) -> some View {
        Section(title) {
            if agents.isEmpty {
                nothing(empty)
            }
            ForEach(Array(agents.enumerated()), id: \.offset) { _, agent in
                // A live agent with a chat has its chat row's own actions.
                if agent.state != .exited, let topic = agent.topic.flatMap({ model.state.topics[$0] }) {
                    agentRow(agent, latest: latest)
                        .modifier(ChatActions(topic: topic, title: agent.title, stop: { stopping = $0 }))
                } else {
                    agentRow(agent, latest: latest)
                }
            }
        }
    }

    /// One message an agent said or was asked: the owner's in their bubble, text between steps muted.
    @ViewBuilder
    private func peekLine(_ message: WireOverviewMessage) -> some View {
        if message.owner {
            Text(message.text)
                .font(.subheadline).lineLimit(2)
                .foregroundStyle(Color.white)
                .padding(.horizontal, 10).padding(.vertical, 4)
                .background(Color.app, in: RoundedRectangle(cornerRadius: 12))
                .frame(maxWidth: .infinity, alignment: .trailing)
        } else {
            Text(message.text)
                .font(.subheadline).italic(message.response).lineLimit(3)
                .foregroundStyle(message.response ? Color.secondary : Color.primary)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func agentRow(_ agent: WireOverviewAgent, latest: Bool = false) -> some View {
        let restarting = agent.state == .exited && model.resumingConversations.contains(agent.conversation_key)
        let state = restarting ? .starting : AgentState(agent.state)
        let exited = state == .exited
        let meta = [agent.project, agent.provider.capitalized].filter { !$0.isEmpty }.joined(separator: " · ")
        return Button {
            if let topic = agent.topic, model.state.topics[topic] != nil, !exited {
                model.show(.topic(topic))
            } else if exited, !agent.id.isEmpty {
                resuming = HistoryEntry(
                    wire: WireHistoryEntry(
                        id: agent.id, title: agent.title, provider: agent.provider, project: agent.project, state: agent.state,
                        updated_ms: agent.updated_ms, topic: agent.topic, conversation_key: agent.conversation_key))
            } else if let topic = agent.topic, model.state.topics[topic] != nil {
                model.show(.topic(topic))
            }
        } label: {
            HStack(spacing: 12) {
                AgentAvatar(
                    name: agent.title, state: state, picture: agent.topic.flatMap { model.state.topics[$0]?.picture },
                    size: 36)
                    .opacity(exited ? 0.55 : 1)
                VStack(alignment: .leading, spacing: 2) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(agent.title).font(.body.weight(.medium)).lineLimit(1)
                        Spacer(minLength: 4)
                        Text(Overview.ago(agent.updated_ms)).font(.caption).foregroundStyle(.secondary)
                    }
                    if state == .starting {
                        StartingLabel()
                    }
                    Text(agent.detail.isEmpty || exited ? meta : agent.detail)
                        .font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                    if !agent.detail.isEmpty && !exited {
                        Text(meta).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                    if let peek = agent.peek, !peek.isEmpty, !exited {
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(Array((latest ? Array(peek.suffix(1)) : peek).enumerated()), id: \.offset) { _, message in
                                peekLine(message)
                            }
                        }
                        .padding(.top, 4)
                    }
                }
            }
            .padding(.vertical, 2)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityHint(exited ? "Resumes this conversation" : "Opens its chat")
    }

    private func scheduleRow(_ schedule: WireOverviewSchedule, zone: TimeZone) -> some View {
        Button { model.show(.schedule(schedule.id)) } label: {
            HStack(alignment: .firstTextBaseline) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(schedule.prompt.isEmpty ? schedule.id : schedule.prompt).font(.body.weight(.medium)).lineLimit(2)
                    Text([schedule.project, schedule.provider.capitalized].filter { !$0.isEmpty }.joined(separator: " · "))
                        .font(.subheadline).foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                if let problem = schedule.problem {
                    Text(Overview.label(problem)).font(.caption.weight(.semibold)).foregroundStyle(.red)
                } else if let next = schedule.next_ms {
                    Text(Overview.when(next, zone: zone)).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
