import MuxscopeKit
import SwiftUI
import UserNotifications

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var confirmUnpair = false
    @State private var notifications: UNAuthorizationStatus = .notDetermined
    @AppStorage(Appearance.key) private var appearance = Appearance.system
    @AppStorage(ChatView.foldKey) private var foldResponses = false
    @AppStorage(ChatView.thinkingKey) private var showThinking = true
    @AppStorage(ChatView.toolsKey) private var showTools = true
    @AppStorage(TopicListView.projectLimitKey) private var projectLimit = 5
    @AppStorage(AlertPlayer.soundsKey) private var alertSounds = true

    var body: some View {
        Form {
            Section {
                HStack(spacing: 14) {
                    AgentAvatar(
                        name: "Muxscope", state: nil, symbol: "server.rack",
                        colors: (Color.app.opacity(0.8), Color.app), size: 48)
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
                NavigationLink(value: Route.sharing) {
                    SettingsLabel("Sharing", symbol: "person.2.fill", color: .teal)
                }
                .accessibilityIdentifier("settings-sharing")
                if model.state.admin {
                    NavigationLink(value: Route.people) {
                        SettingsLabel("People", symbol: "person.3.fill", color: .blue)
                    }
                    .accessibilityIdentifier("settings-people")
                    NavigationLink(value: Route.claudeLogin) {
                        SettingsLabel("Claude Login", symbol: "key.fill", color: .orange)
                    }
                    .accessibilityIdentifier("settings-claude-login")
                }
            } footer: {
                if model.state.admin {
                    Text("People and the Claude login are yours to manage as this computer's admin.")
                }
            }
            Section {
                Picker(selection: $appearance) {
                    ForEach(Appearance.allCases) { Text($0.title).tag($0) }
                } label: {
                    SettingsLabel("Appearance", symbol: "circle.lefthalf.filled", color: .indigo)
                }
                .accessibilityIdentifier("appearance")
            }
            Section {
                AccentPicker()
            } header: {
                Text("Color")
            } footer: {
                Text("Buttons, links, your message bubbles, and highlights.")
            }
            Section {
                Picker(selection: $projectLimit) {
                    ForEach(TopicListView.projectLimits, id: \.self) { limit in
                        Text(limit == 0 ? "All" : "\(limit)").tag(limit)
                    }
                } label: {
                    SettingsLabel("Agents per Project", symbol: "rectangle.stack", color: .orange)
                }
                .accessibilityIdentifier("project-limit")
                Toggle(isOn: $foldResponses) {
                    SettingsLabel("Collapse In-Between Responses", symbol: "rectangle.compress.vertical", color: .teal)
                }
                .accessibilityIdentifier("fold-responses")
                Toggle(isOn: $showThinking) {
                    SettingsLabel("Show Thinking", symbol: "brain", color: .purple)
                }
                .accessibilityIdentifier("show-thinking")
                Toggle(isOn: $showTools) {
                    SettingsLabel("Show Current Tools", symbol: "wrench.and.screwdriver", color: .gray)
                }
                .accessibilityIdentifier("show-tools")
            } header: {
                Text("Chats")
            } footer: {
                Text("Each project lists this many agents before See all. What agents write between your prompt and their final reply folds into one row that still shows what they are working on; final replies are outlined. Thinking shows dimmed under its own label, and a working agent's current tool call in the bar above the message box; these two settings are this device's alone.")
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
                Toggle(isOn: $alertSounds) {
                    SettingsLabel("Alert Sounds", symbol: "speaker.wave.3.fill", color: .orange)
                }
                .accessibilityIdentifier("alert-sounds")
            } footer: {
                Text("An agent's alert, such as the start of your next set, plays aloud while the app is open, even with the ring switch on silent.")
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

/// The app's color scheme: the system's, or always light or dark.
enum Appearance: String, CaseIterable, Identifiable {
    case system, light, dark

    static let key = "appearance"
    var id: Self { self }

    var title: String {
        switch self {
        case .system: return "System"
        case .light: return "Light"
        case .dark: return "Dark"
        }
    }

    var scheme: ColorScheme? {
        switch self {
        case .system: return nil
        case .light: return .light
        case .dark: return .dark
        }
    }
}
