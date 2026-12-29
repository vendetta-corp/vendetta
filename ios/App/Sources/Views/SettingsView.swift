import VendettaKit
import SwiftUI
import UserNotifications

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var confirmUnpair = false
    /// The Manager updates setting, nil until the server has said.
    @State private var teamUpdates: Bool?
    @State private var notifications: UNAuthorizationStatus = .notDetermined
    @State private var liveSystem = LiveActivities.system
    @AppStorage(Appearance.key) private var appearance = Appearance.system
    @AppStorage(RowSize.key) private var rowSize = RowSize.regular
    @AppStorage(ChatView.thinkingKey) private var showThinking = true
    @AppStorage(ChatView.toolCallsKey) private var showToolCalls = true
    @AppStorage(ChatView.liveDiffsKey) private var showLiveDiffs = true
    @AppStorage(TopicListView.projectLimitKey) private var projectLimit = 5
    @AppStorage(AlertPlayer.soundsKey) private var alertSounds = true
    /// Unset, command mode barges in and voice mode does not; set, both follow it.
    @AppStorage(VoiceMode.bargeInKey) private var bargeIn = true

    var body: some View {
        List {
            VStack(alignment: .leading, spacing: 3) {
                Text(model.server?.host() ?? "Not paired")
                    .font(Quiet.Fonts.heading)
                    .foregroundStyle(Quiet.ink)
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 1).unhyphenated()
                connection.labelStyle(InlineLabel()).secondFont()
            }
            .padding(.vertical, 10)
            .quietSettingsRow(separator: false)
            if let device = model.state.device {
                RuledRow("This device", device, divider: false).quietSettingsRow()
            }
            if let computers = model.computers, model.hasCredentials {
                Menu { ComputerItems() } label: {
                    RuledRow("Computer", computers.name, divider: false)
                }
                .disabled(computers.workers.isEmpty)
                .accessibilityIdentifier("settings-computer")
                .quietSettingsRow()
            }
            Button {
                Haptics.select()
                model.reconnectNow()
            } label: {
                SettingsLabel("Reconnect", symbol: "arrow.triangle.2.circlepath")
            }
            .quietSettingsRow()

            ListLabel("Look").padding(.top, Quiet.Metrics.labelAbove).quietSettingsRow(separator: false)
            SettingsPicker("Appearance", symbol: "circle.lefthalf.filled", selection: $appearance, options: Appearance.allCases, name: \.title)
            .accessibilityIdentifier("appearance")
            .quietSettingsRow()
            SettingsPicker("Row size", symbol: "list.bullet", selection: $rowSize, options: RowSize.allCases, name: \.title)
            .accessibilityIdentifier("row-size")
            .quietSettingsRow()
            NavigationLink(value: Route.bottomBar) {
                SettingsLabel("Bottom bar", symbol: "dock.rectangle")
            }
            .accessibilityIdentifier("bottom-bar")
            .quietSettingsRow()
            AccentPicker().quietSettingsRow()
            Toggle(isOn: Binding(get: { AccentStore.shared.matchProjects }, set: { AccentStore.shared.matchProjects = $0 })) {
                SettingsLabel("Match project colors", symbol: "paintpalette")
            }
            .accessibilityIdentifier("match-project-colors")
            .quietSettingsRow()
            note("Buttons and highlights. Your own messages and links stay blue. With Match project colors, a chat takes its team's color, or its project's, and a project's screens take the project's.")

            chatSettings

            ListLabel("Notifications").padding(.top, Quiet.Metrics.labelAbove).quietSettingsRow(separator: false)
            Group {
                switch notifications {
                case .authorized, .provisional, .ephemeral:
                    LabeledContent {
                        Text("On").secondFont().foregroundStyle(Quiet.ink)
                    } label: {
                        SettingsLabel("Notifications", symbol: "bell.badge")
                    }
                case .denied:
                    Button {
                        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                    } label: {
                        SettingsLabel("Enable in Settings", symbol: "bell.slash")
                    }
                default:
                    Button {
                        Task {
                            await AppDelegate.requestNotifications()
                            await refresh()
                        }
                    } label: {
                        SettingsLabel("Enable notifications", symbol: "bell")
                    }
                }
            }
            .quietSettingsRow()
            Toggle(isOn: $alertSounds) {
                SettingsLabel("Alert sounds", symbol: "speaker.wave.3")
            }
            .accessibilityIdentifier("alert-sounds")
            .quietSettingsRow()
            note("An agent's alert, such as the start of your next set, plays aloud while the app is open, even with the ring switch on silent.")
            Toggle(isOn: Binding(get: { teamUpdates ?? false }, set: { setTeamUpdates($0) })) {
                SettingsLabel("Manager updates", symbol: "person.2.badge.gearshape")
            }
            .disabled(teamUpdates == nil)
            .accessibilityIdentifier("manager-updates")
            .quietSettingsRow()
            note("A manager's replies to its team's updates alert you too. Each manager can override this in its menu. While off, those replies fold in its chat.")
            Toggle(isOn: $bargeIn) {
                SettingsLabel("Talk over replies", symbol: "waveform")
            }
            .accessibilityIdentifier("voice-barge-in")
            .quietSettingsRow()
            note("In command mode, speaking while a reply is read stops it and takes your turn; the iPhone's echo cancellation keeps its own voice out. On here, voice mode does it too.")
            RuledRow("Voice", model.state.narration ? "Server" : model.state.narrationAway != nil ? "Off" : "This iPhone", divider: false)
                .accessibilityIdentifier("settings-voice")
                .quietSettingsRow()
            note(LocalizedStringKey(
                model.state.narration
                    ? "The server's voice reads replies. This iPhone keeps them, so a replay is instant."
                    : (model.state.narrationAway ?? "The server has no voice service, so this iPhone's own voice reads replies.")
            ))
            Toggle(isOn: Binding(get: { model.liveStatusOn }, set: { model.setLiveStatus($0) })) {
                SettingsLabel("Live Activities", symbol: "platter.filled.bottom.iphone")
            }
            .accessibilityIdentifier("live-activities")
            .quietSettingsRow()
            if liveSystem.enabled {
                RuledRow("Frequent updates", liveSystem.frequent ? "On" : "Off", divider: false)
                    .quietSettingsRow()
            } else {
                Button {
                    if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                } label: {
                    SettingsLabel("Allow in iOS Settings", symbol: "exclamationmark.triangle")
                }
                .accessibilityIdentifier("live-activities-settings")
                .quietSettingsRow()
            }
            note(liveNote)

            ListLabel("This app").padding(.top, Quiet.Metrics.labelAbove).quietSettingsRow(separator: false)
            RuledRow("Version", Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "—", mono: true, divider: false)
                .quietSettingsRow()
            RuledRow("Build", Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "—", mono: true, divider: false)
                .quietSettingsRow()
            Button(role: .destructive) { confirmUnpair = true } label: {
                Text("Unpair this device").foregroundStyle(Quiet.alarmInk).frame(minHeight: 36)
            }
                .quietSettingsRow()
            note("Removes the device token and local history. Revoke it on the server with `vendetta app revoke`.")
        }
        .listStyle(.plain)
        .environment(\.defaultMinListRowHeight, 0)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("Settings")
        .navigationBarTitleDisplayMode(.inline)
        .task { await refresh() }
        // The setting is the server's: read when the link is up, again when it comes back.
        .task(id: model.isOnline) {
            if model.isOnline { teamUpdates = await model.teamUpdatesSetting() ?? teamUpdates }
        }
        // Back from iOS Settings, where Live Activities may have been allowed.
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
            Task { await refresh() }
        }
        .confirmationDialog("Unpair this device?", isPresented: $confirmUnpair, titleVisibility: .visible) {
            Button("Unpair", role: .destructive) { model.unpair() }
        }
    }

    /// How chats show on this device.
    @ViewBuilder
    private var chatSettings: some View {
        ListLabel("Chats").padding(.top, Quiet.Metrics.labelAbove).quietSettingsRow(separator: false)
        SettingsPicker("Agents per project", symbol: "rectangle.stack", selection: $projectLimit, options: TopicListView.projectLimits) {
            $0 == 0 ? "All" : "\($0)"
        }
        .accessibilityIdentifier("project-limit")
        .quietSettingsRow()
        Toggle(isOn: $showThinking) {
            SettingsLabel("Show thinking", symbol: "brain")
        }
        .accessibilityIdentifier("show-thinking")
        .quietSettingsRow()
        Toggle(isOn: $showToolCalls) {
            SettingsLabel("Show tool calls", symbol: "list.bullet.indent")
        }
        .accessibilityIdentifier("show-tool-calls")
        .quietSettingsRow()
        Toggle(isOn: $showLiveDiffs) {
            SettingsLabel("Show live diffs", symbol: "plus.forwardslash.minus")
        }
        .accessibilityIdentifier("show-live-diffs")
        .quietSettingsRow()
        .onChange(of: showLiveDiffs) { _, on in model.setLiveDiffs(on) }
        note("Each project lists this many agents before See all. How much of a turn a chat shows is its view: Reply, Normal or All, from the chat's ⋯ menu. Thinking shows dimmed under its own label and tool calls one line each between replies; these settings are this device's alone. Live diffs show each file an agent edits as a card while it works, and the app asks for them only when on.")
    }

    private func note(_ text: LocalizedStringKey) -> some View {
        Text(text)
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 6)
            .quietSettingsRow(separator: false)
    }

    /// Writes the Manager updates setting; the switch shows the server's answer, and returns on a failure.
    private func setTeamUpdates(_ on: Bool) {
        let before = teamUpdates
        teamUpdates = on
        Task { teamUpdates = await model.setTeamUpdatesSetting(on) ?? before }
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
        // The coordinator's, whichever computer is on screen.
        if let computers = model.computers, model.away {
            if !computers.reported {
                return "Not registered with your coordinator yet: this iPhone tries again when you open the app."
            }
            if computers.coordinator.liveSupported, computers.coordinator.liveRegistration?.start != true {
                return "Registered with your coordinator. Until iOS gives this iPhone a start token, the status starts only while the app is connected to it."
            }
            return liveServerNote(computers.coordinator)
        }
        if model.link != .online {
            return "Not registered yet: this iPhone registers when it connects to Vendetta."
        }
        return liveServerNote(model)
    }

    private func liveServerNote(_ server: AppModel) -> LocalizedStringKey {
        if !server.liveSupported {
            return "Vendetta on your computer can't show Live Activities: it needs APNs set up."
        }
        switch server.liveRegistration {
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
            Label("Connected", systemImage: "checkmark.circle").foregroundStyle(Quiet.liveInk)
        case .connecting: Label("Connecting…", systemImage: "ellipsis.circle").foregroundStyle(Quiet.muted)
        case .waiting: Label(AppModel.offline, systemImage: "wifi.slash").foregroundStyle(Quiet.askInk)
        case .refused(_, let message): Label(message, systemImage: "lock.slash").foregroundStyle(Quiet.alarmInk)
        case .idle: Label("Idle", systemImage: "pause.circle").foregroundStyle(Quiet.muted)
        }
    }
}

private extension HomeTabID {
    /// Its row's identity while off the bar.
    var offName: String { "off " + name }
}

/// Which places stand on the bar at the bottom, and in what order: those on it, dragged, then what More lists, to add.
struct BarSettings: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let on = model.barPlaces()
        let off = model.allPlaces.filter { !on.contains($0) }
        let full = on.count >= BarLayout.most
        List {
            ListLabel("On the bar", count: on.count).padding(.top, Quiet.Metrics.labelAbove).quietSettingsRow(separator: false)
            ForEach(on, id: \.name) { place in
                row(place) {
                    if place == .more {
                        Text("Always").secondFont().foregroundStyle(Quiet.muted)
                    } else {
                        button("Remove", place, "minus.circle", Quiet.muted) { model.bar.remove(place) }
                    }
                }
            }
            .onMove { model.bar.move(on, from: $0, to: $1) }
            note(full ? "Drag to reorder. The bar is full: remove one to add another." : "Drag to reorder. The bar holds up to \(BarLayout.most).")
            if !off.isEmpty {
                ListLabel("In More", count: off.count).padding(.top, Quiet.Metrics.labelAbove).quietSettingsRow(separator: false)
                ForEach(off, id: \.offName) { place in
                    row(place) {
                        button("Add", place, "plus.circle", Quiet.ink) { model.bar.add(place) }
                            .disabled(full)
                            .opacity(full ? 0.3 : 1)
                    }
                }
            }
            Button {
                Haptics.select()
                model.resetBar()
            } label: {
                SettingsLabel("Reset", symbol: "arrow.counterclockwise")
            }
            .buttonStyle(.borderless)
            .disabled(model.bar == BarLayout())
            .opacity(model.bar == BarLayout() ? 0.4 : 1)
            .accessibilityIdentifier("bar-reset")
            .quietSettingsRow()
        }
        .listStyle(.plain)
        .environment(\.editMode, .constant(.active))
        .environment(\.defaultMinListRowHeight, 0)
        .scrollContentBackground(.hidden)
        .background(Quiet.paper)
        .navigationTitle("Bottom bar")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func row<Trailing: View>(_ place: HomeTabID, @ViewBuilder trailing: () -> Trailing) -> some View {
        HStack(spacing: 10) {
            SettingsLabel(model.title(place), symbol: model.symbol(place)).accessibilityIdentifier("bar-\(place.key)")
            Spacer(minLength: 0)
            trailing()
        }
        .quietSettingsRow()
    }

    private func button(_ verb: String, _ place: HomeTabID, _ symbol: String, _ tint: Color, _ change: @escaping () -> Void) -> some View {
        Button {
            Haptics.select()
            withAnimation(.quietMotion, change)
        } label: {
            Image(systemName: symbol).font(.system(size: 20)).foregroundStyle(tint).frame(width: 44, height: 44).contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel("\(verb) \(model.title(place))")
        .accessibilityIdentifier("bar-\(verb.lowercased())-\(place.key)")
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .font(Quiet.Fonts.meta)
            .foregroundStyle(Quiet.muted)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 6)
            .quietSettingsRow(separator: false)
    }
}

/// An icon beside its words as one line of text.
private struct InlineLabel: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 6) {
            configuration.icon
            configuration.title
        }
    }
}

/// A setting picked from a menu, its value at the row's end; beneath the label at the accessibility sizes, on the
/// margin the other rows' values have.
struct SettingsPicker<Value: Hashable>: View {
    var title: String
    var symbol: String
    @Binding var selection: Value
    var options: [Value]
    var name: (Value) -> String
    @Environment(\.dynamicTypeSize) private var typeSize

    init(_ title: String, symbol: String, selection: Binding<Value>, options: [Value], name: @escaping (Value) -> String) {
        self.title = title
        self.symbol = symbol
        _selection = selection
        self.options = options
        self.name = name
    }

    var body: some View {
        if typeSize.isAccessibilitySize {
            Menu {
                picker.pickerStyle(.inline).labelsHidden()
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    SettingsLabel(title, symbol: symbol)
                    HStack(spacing: 6) {
                        Text(name(selection)).secondFont()
                        Image(systemName: "chevron.up.chevron.down").symbolSize(12).accessibilityHidden(true)
                    }
                    .foregroundStyle(Quiet.ink2)
                }
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .accessibilityLabel(title)
            .accessibilityValue(name(selection))
        } else {
            picker
        }
    }

    private var picker: some View {
        Picker(selection: $selection) {
            ForEach(options, id: \.self) { Text(name($0)).tag($0) }
        } label: {
            SettingsLabel(title, symbol: symbol)
        }
    }
}

/// A settings row's label: its symbol in the lists' icon column, then the title.
struct SettingsLabel: View {
    var title: String
    var symbol: String
    @Environment(\.dynamicTypeSize) private var typeSize

    init(_ title: String, symbol: String) {
        self.title = title
        self.symbol = symbol
    }

    var body: some View {
        // A wide symbol at twice its size reaches past its column.
        HStack(spacing: Quiet.Metrics.iconGap + (typeSize.isAccessibilitySize ? 6 : 0)) {
            ColumnIcon(symbol)
            Text(title).font(Quiet.Fonts.rowTitle).foregroundStyle(Quiet.ink)
        }
    }
}

extension View {
    /// A row of the quiet settings list: the side margin, the page's paper, a hairline under it.
    func quietSettingsRow(separator: Bool = true) -> some View {
        padding(.vertical, separator ? 6 : 0).frame(minHeight: separator ? 48 : 0).listRowInsets(EdgeInsets(top: 0, leading: Quiet.Metrics.side, bottom: 0, trailing: Quiet.Metrics.side))
            .listRowBackground(Quiet.paper)
            .listRowSeparator(separator ? .visible : .hidden)
            .listRowSeparatorTint(Quiet.rule)
            .rowSeparatorToEdge()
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

/// How tall the home list's rows are, per device: Compact tightens them, Large loosens them.
/// Regular is the list as it always looked. Only the list's rows, never a chat's messages.
enum RowSize: String, CaseIterable, Identifiable {
    case compact, regular, large

    static let key = "rowSize"
    var id: Self { self }

    var title: String {
        switch self {
        case .compact: return "Compact"
        case .regular: return "Regular"
        case .large: return "Large"
        }
    }

    /// The room above and below a row's lines.
    func pad(shrunk: Bool = false) -> CGFloat {
        if shrunk { return 3 }
        switch self {
        case .compact: return 5
        case .regular: return 9
        case .large: return 13
        }
    }

    /// Between a row's lines.
    var lineGap: CGFloat {
        switch self {
        case .compact: return 1
        case .regular: return 3
        case .large: return 5
        }
    }

    /// A row's least height; Compact keeps the 44 pt tap target.
    var minHeight: CGFloat {
        switch self {
        case .compact: return 44
        case .regular: return 46
        case .large: return 54
        }
    }

    /// Above a section's header.
    var headerAbove: CGFloat {
        switch self {
        case .compact: return 4
        case .regular: return 8
        case .large: return 14
        }
    }

    /// How far a section's label takes taps under its words: towards 44 pt, in the room its first row lends it
    /// above that row's own lines.
    var headerReach: CGFloat { min(pad(), 44 - 26 - headerAbove) }
}

private struct RowSizeKey: EnvironmentKey {
    static let defaultValue = RowSize.regular
}

extension EnvironmentValues {
    var rowSize: RowSize {
        get { self[RowSizeKey.self] }
        set { self[RowSizeKey.self] = newValue }
    }
}
