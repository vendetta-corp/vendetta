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
            } else if entries.isEmpty {
                ContentUnavailableView.search(text: query)
            }
            if !live.isEmpty {
                Section("Live") { ForEach(live) { row($0) } }
            }
            if !exited.isEmpty {
                Section("Exited") { ForEach(exited) { row($0) } }
            }
        }
        .listStyle(.plain)
        .refreshable { await model.refreshHistory() }
        .task {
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
    }

    private func row(_ entry: HistoryEntry) -> some View {
        Button {
            if let topic = entry.topic, model.state.topics[topic] != nil, !entry.exited {
                model.show(.topic(topic))
            } else if entry.exited {
                resuming = entry
            } else if let topic = entry.topic, model.state.topics[topic] != nil {
                model.show(.topic(topic))
            }
        } label: {
            HistoryRow(entry: entry)
        }
        .buttonStyle(.plain)
        .swipeActions(edge: .trailing) {
            if entry.exited {
                Button { resuming = entry } label: { Label("Resume", systemImage: "play.fill") }.tint(.green)
            }
        }
        .contextMenu {
            if entry.exited {
                Button { resuming = entry } label: { Label("Resume", systemImage: "play.fill") }
            }
            if let topic = entry.topic, model.state.topics[topic] != nil {
                Button { model.show(.topic(topic)) } label: { Label("Open Chat", systemImage: "bubble.left") }
            }
        }
    }
}

struct HistoryRow: View {
    let entry: HistoryEntry

    var body: some View {
        HStack(spacing: 12) {
            AgentAvatar(name: entry.title, state: entry.state, size: 44)
                .opacity(entry.exited ? 0.55 : 1)
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline) {
                    Text(entry.title).font(.body.weight(.medium)).lineLimit(1)
                        .foregroundStyle(entry.exited ? Color.secondary : Color.primary)
                    Spacer(minLength: 4)
                    Text(entry.updated, format: .relative(presentation: .numeric, unitsStyle: .narrow))
                        .font(.caption).foregroundStyle(.secondary)
                }
                HStack(spacing: 6) {
                    Text(entry.project).lineLimit(1)
                    if !entry.provider.isEmpty {
                        Text("·")
                        Text(entry.provider.capitalized)
                    }
                    Spacer(minLength: 4)
                    if entry.exited {
                        Label("Resume", systemImage: "play.circle").labelStyle(.iconOnly).foregroundStyle(.green)
                    } else {
                        StateIcon(state: entry.state)
                    }
                }
                .font(.subheadline).foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 4)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityHint(entry.exited ? "Resumes this conversation" : "Opens its chat")
    }
}

/// A small state symbol for rows that have room for one.
struct StateIcon: View {
    let state: AgentState

    var body: some View {
        Circle().fill(state.color).frame(width: 8, height: 8).accessibilityLabel(state.label)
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
