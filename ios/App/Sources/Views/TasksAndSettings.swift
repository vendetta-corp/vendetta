import MuxscopeKit
import SwiftUI
import UserNotifications

struct TasksView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        List {
            if let tasks = model.tasks {
                if !tasks.available {
                    ContentUnavailableView(
                        "Tasks unavailable", systemImage: "checklist",
                        description: Text(tasks.message ?? "Try again later."))
                } else if tasks.items.isEmpty {
                    ContentUnavailableView("All clear", systemImage: "checkmark.seal", description: Text("No active tasks."))
                } else {
                    let overdue = tasks.items.filter(\.overdue)
                    let upcoming = tasks.items.filter { !$0.overdue }
                    if !overdue.isEmpty {
                        Section("Overdue") { ForEach(overdue) { TaskRow(item: $0) } }
                    }
                    if !upcoming.isEmpty {
                        Section(overdue.isEmpty ? "To-dos" : "Upcoming") { ForEach(upcoming) { TaskRow(item: $0) } }
                    }
                    ForEach(tasks.notes, id: \.self) { note in
                        Text(note).font(.footnote).foregroundStyle(.secondary)
                    }
                }
            } else {
                ProgressView().frame(maxWidth: .infinity)
            }
        }
        .navigationTitle("Tasks")
        .refreshable {
            model.refreshTasks()
            try? await Task.sleep(nanoseconds: 600_000_000)
        }
        .onAppear { model.refreshTasks() }
        .overlay { if model.tasksLoading && model.tasks != nil { ProgressView().controlSize(.small).padding().frame(maxHeight: .infinity, alignment: .top) } }
        .accessibilityIdentifier("tasks-list")
    }
}

struct TaskRow: View {
    let item: TaskList.Item

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: item.overdue ? "exclamationmark.circle.fill" : "circle")
                .foregroundStyle(item.overdue ? Color.red : Color.secondary)
                .font(.title3)
            VStack(alignment: .leading, spacing: 4) {
                Text(item.title).font(.body)
                HStack(spacing: 8) {
                    if let due = item.due {
                        Label(due, systemImage: "calendar").foregroundStyle(item.overdue ? Color.red : Color.secondary)
                    }
                    if let priority = item.priority {
                        Label(priority.capitalized, systemImage: "flag.fill").foregroundStyle(.orange)
                    }
                }
                .font(.caption)
                if !item.other.isEmpty {
                    Text(item.other.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }
}

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var confirmUnpair = false
    @State private var notifications: UNAuthorizationStatus = .notDetermined

    var body: some View {
        Form {
            Section("Connection") {
                LabeledContent("Server", value: model.server?.host() ?? "—")
                LabeledContent("Status") {
                    switch model.link {
                    case .online: Label("Connected", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                    case .connecting: Text("Connecting…")
                    case .waiting: Text("Reconnecting…")
                    case .refused(_, let message): Text(message).foregroundStyle(.red)
                    case .idle: Text("Idle")
                    }
                }
                if let device = model.state.device { LabeledContent("Device", value: device) }
                Button("Reconnect") { model.reconnectNow() }
            }
            Section("Notifications") {
                switch notifications {
                case .authorized, .provisional, .ephemeral:
                    Label("Enabled", systemImage: "bell.badge.fill")
                case .denied:
                    Button("Enable in Settings") {
                        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                    }
                default:
                    Button("Enable notifications") {
                        Task {
                            await AppDelegate.requestNotifications()
                            await refresh()
                        }
                    }
                }
            }
            Section {
                Button("Unpair this device", role: .destructive) { confirmUnpair = true }
            } footer: {
                Text("Removes the device token and local history. Revoke it on the server with `muxscope-messaging app revoke`.")
            }
            Section {
                LabeledContent("Version", value: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "—")
                LabeledContent("Build", value: Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "—")
            }
        }
        .navigationTitle("Settings")
        .task { await refresh() }
        .confirmationDialog("Unpair this device?", isPresented: $confirmUnpair, titleVisibility: .visible) {
            Button("Unpair", role: .destructive) { model.unpair() }
        }
    }

    func refresh() async {
        notifications = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
    }
}
