import MuxscopeKit
import SwiftUI
import UserNotifications

struct TasksView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        List {
            if let tasks = model.tasks {
                if !tasks.available {
                    ContentUnavailableView {
                        Label("Tasks Unavailable", systemImage: "checklist")
                    } description: {
                        Text(tasks.message ?? "Try again later.")
                    } actions: {
                        Button("Try Again") { model.refreshTasks() }
                            .buttonStyle(.borderedProminent)
                    }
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
            Section {
                HStack(spacing: 14) {
                    AgentAvatar(
                        name: "Muxscope", state: nil, symbol: "server.rack",
                        colors: (Color.accentColor.opacity(0.8), Color.accentColor), size: 48)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(model.server?.host() ?? "Not paired").font(.headline).lineLimit(1)
                        connection.font(.subheadline)
                    }
                }
                .padding(.vertical, 4)
                if let device = model.state.device {
                    LabeledContent { Text(device).font(.footnote.monospaced()) } label: {
                        SettingsLabel("This device", symbol: "iphone", color: .gray)
                    }
                }
                Button {
                    Haptics.select()
                    model.reconnectNow()
                } label: {
                    SettingsLabel("Reconnect", symbol: "arrow.triangle.2.circlepath", color: .blue)
                }
            }
            Section {
                switch notifications {
                case .authorized, .provisional, .ephemeral:
                    LabeledContent { Text("On") } label: {
                        SettingsLabel("Notifications", symbol: "bell.badge.fill", color: .red)
                    }
                case .denied:
                    Button {
                        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                    } label: {
                        SettingsLabel("Enable in Settings", symbol: "bell.slash.fill", color: .red)
                    }
                default:
                    Button {
                        Task {
                            await AppDelegate.requestNotifications()
                            await refresh()
                        }
                    } label: {
                        SettingsLabel("Enable Notifications", symbol: "bell.fill", color: .red)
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

    @ViewBuilder
    var connection: some View {
        switch model.link {
        case .online: Label("Connected", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
        case .connecting: Label("Connecting…", systemImage: "ellipsis.circle").foregroundStyle(.secondary)
        case .waiting: Label("Reconnecting…", systemImage: "wifi.exclamationmark").foregroundStyle(.orange)
        case .refused(_, let message): Label(message, systemImage: "lock.slash").foregroundStyle(.red)
        case .idle: Label("Idle", systemImage: "pause.circle").foregroundStyle(.secondary)
        }
    }
}

/// A Settings-style row label: a symbol on a rounded colored tile.
struct SettingsLabel: View {
    var title: String
    var symbol: String
    var color: Color
    @ScaledMetric(relativeTo: .body) private var tile: CGFloat = 28

    init(_ title: String, symbol: String, color: Color) {
        self.title = title
        self.symbol = symbol
        self.color = color
    }

    var body: some View {
        Label {
            Text(title).foregroundStyle(.primary)
        } icon: {
            Image(systemName: symbol)
                .font(.system(size: tile * 0.5, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: tile, height: tile)
                .background(color, in: RoundedRectangle(cornerRadius: tile / 4, style: .continuous))
        }
    }
}
