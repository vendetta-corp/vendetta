import VendettaKit
import SwiftUI
import UserNotifications

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var confirmUnpair = false
    @State private var notifications: UNAuthorizationStatus = .notDetermined
    @State private var liveSystem = LiveActivities.system
    @AppStorage(Appearance.key) private var appearance = Appearance.system
    @AppStorage(ChatView.foldKey) private var foldResponses = false
    @AppStorage(ChatView.thinkingKey) private var showThinking = true
    @AppStorage(ChatView.toolCallsKey) private var showToolCalls = true
    @AppStorage(TopicListView.projectLimitKey) private var projectLimit = 5
    @AppStorage(AlertPlayer.soundsKey) private var alertSounds = true
    /// Unset, command mode barges in and voice mode does not; set, both follow it.
    @AppStorage(VoiceMode.bargeInKey) private var bargeIn = true

    var body: some View {
        List {
            // First: Simple until switched, on this device.
            Toggle(isOn: Binding(get: { !model.simple }, set: { model.simple = !$0 })) {
                SettingsLabel("Advanced", symbol: "slider.horizontal.3", color: .gray)
            }
            .accessibilityIdentifier("advanced-mode")
            .quietSettingsRow()
            note(
                model.simple
                    ? "Simple shows your chats by project and what you need to talk to them. Advanced adds models, managers, history, the overview, tasks, and schedules."
                    : "Advanced: models, managers, history, the overview, tasks, and schedules. Turn it off for Simple, your chats by project and nothing more.")
            HStack(spacing: Quiet.Metrics.markGap) {
                RowMark(state: nil, symbol: "server.rack", size: 48)
                VStack(alignment: .leading, spacing: 3) {
                    Text(model.server?.host() ?? "Not paired")
                        .font(Quiet.Fonts.heading)
                        .foregroundStyle(Quiet.ink)
                        .lineLimit(1)
                    connection.font(Quiet.Fonts.rowSecondary)
                }
            }
            .padding(.vertical, 12)
            .quietSettingsRow(separator: false)
            if let device = model.state.device {
                RuledRow("This device", device, mono: true, divider: false).quietSettingsRow()
            }
            Button {
                Haptics.select()
                model.reconnectNow()
            } label: {
                SettingsLabel("Reconnect", symbol: "arrow.triangle.2.circlepath", color: .blue)
            }
            .quietSettingsRow()

            SectionLabel(title: "Connections").quietSettingsRow(separator: false)
            NavigationLink(value: Route.connections) {
                SettingsLabel("Connections", symbol: "link", color: .blue)
            }
            .accessibilityIdentifier("settings-connections")
            .quietSettingsRow()
            note("Accounts and services you connect to Vendetta, and those the admin gives you.")

            // The `settings` slot after the app's own entries, by order: each a
            // row opening its page, such as the worker's Secrets.
            // The admin's Secrets live on Sharing.
            let slot = model.uiSlot("settings").filter { !(model.listing.admin && $0.isSecrets) }
            if !slot.isEmpty {
                Color.clear.frame(height: Quiet.Metrics.sectionAbove).quietSettingsRow(separator: false)
                ForEach(slot) { entry in
                    SettingsSlotRow(entry: entry).quietSettingsRow()
                }
            }

            Color.clear.frame(height: Quiet.Metrics.sectionAbove).quietSettingsRow(separator: false)
            NavigationLink(value: Route.homePins) {
                HStack(spacing: 8) {
                    SettingsLabel("Home Screen", symbol: "apps.iphone", color: .gray)
                    Spacer(minLength: 0)
                    if !model.homePins.isEmpty {
                        Text("\(model.homePins.count)").font(Quiet.Fonts.figure).foregroundStyle(Quiet.muted)
                    }
                }
            }
            .accessibilityIdentifier("settings-home-pins")
            .quietSettingsRow()
            note("Pages and apps you put on the Home Screen, which the Vendetta widget opens.")

            // The coordinator's workers, and the admin's hosts its workers make as VMs.
            let hosts = model.listing.admin && !model.simple
            if hosts || !model.workers.isEmpty {
                SectionLabel(title: "Fleet").quietSettingsRow(separator: false)
            }
            if !model.workers.isEmpty {
                NavigationLink(value: Route.workers) {
                    HStack(spacing: 8) {
                        SettingsLabel("Workers", symbol: "desktopcomputer", color: .teal)
                        Spacer(minLength: 0)
                        Text("\(model.workers.count)").font(Quiet.Fonts.figure).foregroundStyle(Quiet.muted)
                    }
                }
                .accessibilityIdentifier("settings-workers")
                .quietSettingsRow()
                note(model.listing.admin ? "The computers your agents run on, and the icon each one's chats show." : "The computers your agents run on.")
            }
            if hosts {
                NavigationLink(value: Route.hosts) {
                    HStack(spacing: 8) {
                        SettingsLabel("Hosts", symbol: "server.rack", color: .indigo)
                        Spacer(minLength: 0)
                        if model.madeHostCount > 0 {
                            Text("\(model.madeHostCount)").font(Quiet.Fonts.figure).foregroundStyle(Quiet.muted)
                        }
                    }
                }
                .accessibilityIdentifier("settings-hosts")
                .quietSettingsRow()
                note("Computers the fleet's workers make as VMs, each with its own worker.")
            }

            SectionLabel(title: "Look").quietSettingsRow(separator: false)
            Picker(selection: $appearance) {
                ForEach(Appearance.allCases) { Text($0.title).tag($0) }
            } label: {
                SettingsLabel("Appearance", symbol: "circle.lefthalf.filled", color: .indigo)
            }
            .accessibilityIdentifier("appearance")
            .quietSettingsRow()
            AccentPicker().quietSettingsRow()
            Toggle(isOn: Binding(get: { AccentStore.shared.matchProjects }, set: { AccentStore.shared.matchProjects = $0 })) {
                SettingsLabel("Match Project Colors", symbol: "paintpalette", color: .pink)
            }
            .accessibilityIdentifier("match-project-colors")
            .quietSettingsRow()
            note("Color: buttons, links, your message bubbles, and highlights. With Match Project Colors, a chat takes its team's color, or its project's, and a project's screens take the project's.")

            if !model.simple { chatSettings }

            SectionLabel(title: "Notifications").quietSettingsRow(separator: false)
            Group {
                switch notifications {
                case .authorized, .provisional, .ephemeral:
                    LabeledContent {
                        Text("On").font(Quiet.Fonts.value).foregroundStyle(Quiet.ink)
                    } label: {
                        SettingsLabel("Notifications", symbol: "bell.badge", color: .red)
                    }
                case .denied:
                    Button {
                        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                    } label: {
                        SettingsLabel("Enable in Settings", symbol: "bell.slash", color: .red)
                    }
                default:
                    Button {
                        Task {
                            await AppDelegate.requestNotifications()
                            await refresh()
                        }
                    } label: {
                        SettingsLabel("Enable Notifications", symbol: "bell", color: .red)
                    }
                }
            }
            .quietSettingsRow()
            Toggle(isOn: $alertSounds) {
                SettingsLabel("Alert Sounds", symbol: "speaker.wave.3", color: .orange)
            }
            .accessibilityIdentifier("alert-sounds")
            .quietSettingsRow()
            note("An agent's alert, such as the start of your next set, plays aloud while the app is open, even with the ring switch on silent.")
            Toggle(isOn: $bargeIn) {
                SettingsLabel("Talk Over Replies", symbol: "waveform", color: .green)
            }
            .accessibilityIdentifier("voice-barge-in")
            .quietSettingsRow()
            note("In command mode, speaking while a reply is read stops it and takes your turn; the iPhone's echo cancellation keeps its own voice out. On here, voice mode does it too.")
            Toggle(isOn: Binding(get: { model.liveStatusOn }, set: { model.setLiveStatus($0) })) {
                SettingsLabel("Live Activities", symbol: "platter.filled.bottom.iphone", color: .blue)
            }
            .accessibilityIdentifier("live-activities")
            .quietSettingsRow()
            if liveSystem.enabled {
                RuledRow("Frequent Updates", liveSystem.frequent ? "On" : "Off", divider: false)
                    .quietSettingsRow()
            } else {
                Button {
                    if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                } label: {
                    SettingsLabel("Allow in iOS Settings", symbol: "exclamationmark.triangle", color: .orange)
                }
                .accessibilityIdentifier("live-activities-settings")
                .quietSettingsRow()
            }
            note(liveNote)

            SectionLabel(title: "This app").quietSettingsRow(separator: false)
            RuledRow("Version", Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "—", mono: true, divider: false)
                .quietSettingsRow()
            RuledRow("Build", Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "—", mono: true, divider: false)
                .quietSettingsRow()
            Button("Unpair this device", role: .destructive) { confirmUnpair = true }
                .tint(Quiet.alarm)
                .padding(.vertical, 6)
                .quietSettingsRow()
            note("Removes the device token and local history. Revoke it on the server with `vendetta app revoke`.")
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("Settings")
        .task { await refresh() }
        // Back from iOS Settings, where Live Activities may have been allowed.
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
            Task { await refresh() }
        }
        .confirmationDialog("Unpair this device?", isPresented: $confirmUnpair, titleVisibility: .visible) {
            Button("Unpair", role: .destructive) { model.unpair() }
        }
    }

    /// How chats show on this device; Advanced alone.
    @ViewBuilder
    private var chatSettings: some View {
        SectionLabel(title: "Chats").quietSettingsRow(separator: false)
        Picker(selection: $projectLimit) {
            ForEach(TopicListView.projectLimits, id: \.self) { limit in
                Text(limit == 0 ? "All" : "\(limit)").tag(limit)
            }
        } label: {
            SettingsLabel("Agents per Project", symbol: "rectangle.stack", color: .orange)
        }
        .accessibilityIdentifier("project-limit")
        .quietSettingsRow()
        // Stored as folding, which Off here turns on.
        Toggle(isOn: Binding(get: { !foldResponses }, set: { foldResponses = !$0 })) {
            SettingsLabel("Show In-Between Responses", symbol: "rectangle.expand.vertical", color: .teal)
        }
        .accessibilityIdentifier("fold-responses")
        .quietSettingsRow()
        Toggle(isOn: $showThinking) {
            SettingsLabel("Show Thinking", symbol: "brain", color: .purple)
        }
        .accessibilityIdentifier("show-thinking")
        .quietSettingsRow()
        Toggle(isOn: $showToolCalls) {
            SettingsLabel("Show Tool Calls", symbol: "list.bullet.indent", color: .indigo)
        }
        .accessibilityIdentifier("show-tool-calls")
        .quietSettingsRow()
        note("Each project lists this many agents before See all. What agents write between your prompt and their final reply, when hidden, folds into one row that still shows what they are working on; final replies are outlined. Thinking shows dimmed under its own label and tool calls one line each between replies; these two settings are this device's alone.")
    }

    private func note(_ text: LocalizedStringKey) -> some View {
        Text(text)
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 6)
            .quietSettingsRow(separator: false)
    }

    func refresh() async {
        notifications = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
        liveSystem = LiveActivities.system
        #if DEBUG
            // isim has no ActivityKit: `MUX_LIVE` (`registered`, `off`) stands in for iOS and the server.
            if VendettaApp.testing, let live = ProcessInfo.processInfo.environment["MUX_LIVE"] {
                liveSystem = (live != "off", live != "off")
                model.debugLiveRegistered()
            }
        #endif
    }

    /// Where Live Activities stand on this device, in one line.
    private var liveNote: LocalizedStringKey {
        if !liveSystem.enabled {
            return "iOS has Live Activities off for Vendetta. Allow them to see your agents on the Lock Screen and in the Dynamic Island."
        }
        if !model.liveStatusOn {
            return "Status off: only agents' own activities show, such as a training's rest timer."
        }
        if model.link != .online {
            return "Not registered yet: this iPhone registers when it connects to Vendetta."
        }
        if !model.liveSupported {
            return "Vendetta on your computer can't show Live Activities: it needs APNs set up."
        }
        switch model.liveRegistration {
        case .some((start: true, _)):
            return "Registered with Vendetta. Your agents' status stays on the Lock Screen and in the Dynamic Island, and starts again by itself."
        case .some((start: false, _)):
            return "Registered with Vendetta. Until iOS gives this iPhone a start token, the status starts each time you open the app."
        case .none:
            return "Not registered yet: this iPhone registers when it connects to Vendetta."
        }
    }

    @ViewBuilder
    var connection: some View {
        // The link's state in words, tinted only when it is live or needs you.
        switch model.link {
        case .online:
            if let direct = model.direct {
                Label("Direct to \(direct.name)", systemImage: "server.rack").foregroundStyle(Quiet.live)
            } else {
                Label("Connected", systemImage: "checkmark.circle").foregroundStyle(Quiet.live)
            }
        case .connecting: Label("Connecting…", systemImage: "ellipsis.circle").foregroundStyle(Quiet.muted)
        case .waiting: Label("Reconnecting…", systemImage: "wifi.exclamationmark").foregroundStyle(Quiet.ask)
        case .refused(_, let message): Label(message, systemImage: "lock.slash").foregroundStyle(Quiet.alarm)
        case .idle: Label("Idle", systemImage: "pause.circle").foregroundStyle(Quiet.muted)
        }
    }
}

/// A `settings` contribution: a row that opens its page, or runs what it names,
/// with its badge, such as a change waiting for the owner.
extension UiContribution {
    /// The worker's own Secrets page.
    var isSecrets: Bool { plugin == "vendetta" && name == "secrets" }
}

struct SettingsSlotRow: View {
    @Environment(AppModel.self) private var model
    var entry: UiContribution

    var body: some View {
        Group {
            if case .page(let page) = entry.on {
                NavigationLink(value: Route.plugin(plugin: entry.plugin, page: page)) { label }
            } else {
                Button { model.run(entry) } label: { label.contentShape(Rectangle()) }
                    .buttonStyle(.plain)
            }
        }
        .accessibilityIdentifier("settings-ui-\(entry.plugin)-\(entry.name)")
    }

    private var label: some View {
        HStack(spacing: 8) {
            SettingsLabel(entry.label, symbol: UiSymbol.system(entry.symbol), color: .gray)
            // Vendetta's own settings stand as its own; any other plugin's say whose.
            if entry.plugin != "vendetta" {
                Text(verbatim: "from \(SecretWords.isolated(entry.plugin))")
                    .font(Quiet.Fonts.meta)
                    .foregroundStyle(Quiet.muted)
                    .lineLimit(1)
                    .accessibilityIdentifier("settings-ui-from-\(entry.plugin)")
            }
            Spacer(minLength: 0)
            if entry.badge > 0 {
                // Something there waits for the owner: a count in the asking tone.
                Text(entry.badge > 99 ? "99+" : "\(entry.badge)")
                    .font(Quiet.Fonts.count)
                    .monospacedDigit()
                    .foregroundStyle(Quiet.ask)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1)
                    .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.chipRadius, style: .continuous))
                    .fixedSize()
                    .accessibilityLabel("\(entry.badge) waiting")
            }
        }
    }
}

/// A settings row's label: a monochrome symbol in a fixed column, then the title.
/// `color` is kept for callers; the quiet look draws every symbol in ink.
struct SettingsLabel: View {
    var title: String
    var symbol: String
    var color: Color
    @ScaledMetric(relativeTo: .body) private var column: CGFloat = 24

    init(_ title: String, symbol: String, color: Color) {
        self.title = title
        self.symbol = symbol
        self.color = color
    }

    var body: some View {
        Label {
            Text(title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
        } icon: {
            Image(systemName: symbol).font(.system(size: 16, weight: .regular))
            .foregroundStyle(Quiet.ink2)
            .frame(width: column)
        }
    }
}

extension View {
    /// A row of the quiet settings list: the gutter, the page's paper, a hairline under it.
    func quietSettingsRow(separator: Bool = true) -> some View {
        listRowInsets(EdgeInsets(top: 0, leading: Quiet.Metrics.gutter, bottom: 0, trailing: Quiet.Metrics.gutter))
            .listRowBackground(Quiet.paper)
            .listRowSeparator(separator ? .visible : .hidden)
            .listRowSeparatorTint(Quiet.rule)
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
