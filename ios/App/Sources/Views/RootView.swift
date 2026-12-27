import VendettaKit
import ShareQueue
import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.horizontalSizeClass) private var sizeClass
    /// The open screen, restored when the app relaunches.
    @SceneStorage private var savedRoute: String
    @State private var restored = false
    /// The mock's previews of every official app (`vendetta://mock-previews`).
    @State private var previewGallery = false

    /// Each computer has its own open screen.
    init(computer: Computer? = nil) {
        let key = computer.map { $0.isPaired ? "route" : "route-\($0.id)" } ?? "route"
        _savedRoute = SceneStorage(wrappedValue: "", key)
    }

    var body: some View {
        content
            .tint(Color.app)
            // Every switch, whatever its screen's tint: green while on.
            .toggleStyle(SwitchToggleStyle(tint: Quiet.live))
            .onChange(of: AccentStore.shared.choice, initial: true) { _, _ in AccentStore.shared.applyToWindows() }
            .onChange(of: AccentStore.shared.custom) { _, _ in AccentStore.shared.applyToWindows() }
            .onChange(of: AccentStore.shared.matchProjects) { _, _ in AccentStore.shared.applyToWindows() }
            .onChange(of: model.accentContext(model.onScreen), initial: true) { _, context in
                // The accent follows the screen, without driving a cross-root animation during navigation transitions.
                guard AccentStore.shared.context != context else { return }
                AccentStore.shared.context = context
                AccentStore.shared.applyToWindows()
            }
            .sheet(item: inspection) { InspectionSheet(request: $0) }
            .sheet(isPresented: searchOn) { SearchSheet(query: model.searchQuery).environment(model) }
            .background {
                // Cmd+K on a hardware keyboard opens the search from anywhere, as Ctrl+K does on the web.
                if model.hasCredentials {
                    Button("Search") { model.openSearch() }
                        .keyboardShortcut("k", modifiers: .command)
                        .opacity(0).allowsHitTesting(false).accessibilityHidden(true)
                }
            }
            .fullScreenCover(item: newAgentAsk) { ask in NewChatScreen(project: ask.project, draft: ask.draft).environment(model) }
            .onChange(of: model.sharesCame, initial: true) { model.openShared() }
            .onChange(of: model.coverAsked) { _, asked in if !asked { model.openSharedAfterLink() } }
            .sheet(item: forwardAsk) { ask in ForwardSheet(draft: ask.draft).environment(model) }
            .sheet(item: snoozeAsk) { SnoozeSheet(pick: $0).environment(model) }
            .fullScreenCover(item: pageViewAsk) { view in AppPageScreen(view: view).environment(model) }
            .fullScreenCover(isPresented: $previewGallery) { PreviewGallery().environment(model) }
            .fullScreenCover(isPresented: commandOn) {
                if let command = model.command { CommandScreen(command: command).environment(model) }
            }
            .overlay(alignment: .top) { ToastView(overStack: true) }
            .overlay(alignment: .top) { AlertBannerView(overStack: true) }
            .animation(.snappy, value: model.alertNotice?.id)
            .animation(.snappy, value: model.pushNotice?.id)
            .overlay(alignment: .bottom) {
                // Voice mode follows you around the app; its chat shows the full controls.
                // Chats place it above their composer instead.
                if let voice = model.voiceMode, !model.showingChat {
                    // Outside any chat, the full panel, the same as in the chat.
                    let shape = UnevenRoundedRectangle(topLeadingRadius: 24, topTrailingRadius: 24, style: .continuous)
                    VoiceModeBar(voice: voice, showsChat: true)
                        .background(Quiet.paper2)
                        .clipShape(shape)
                        .overlay(shape.stroke(Quiet.rule2, lineWidth: 1))
                        .ignoresSafeArea(edges: .bottom)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                }
                // A call follows you around the app the same way.
                if let call = model.voiceCall, !model.showingChat {
                    let shape = UnevenRoundedRectangle(topLeadingRadius: 24, topTrailingRadius: 24, style: .continuous)
                    VoiceCallBar(call: call, showsChat: true)
                        .background(Quiet.paper2)
                        .clipShape(shape)
                        .overlay(shape.stroke(Quiet.rule2, lineWidth: 1))
                        .ignoresSafeArea(edges: .bottom)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
            .animation(.snappy, value: model.voiceMode == nil)
            .animation(.snappy, value: model.voiceCall == nil)
            .animation(.snappy, value: model.hasCredentials)
            .onAppear {
                model.wide = sizeClass == .regular
                restore()
            }
            .onChange(of: sizeClass) { _, size in model.wide = size == .regular }
            // Cover the home list the moment a compact push begins, not once its animation ends.
            .onChange(of: !model.wide && !model.path.isEmpty) { _, covered in model.homeCovered = covered }
            .onChange(of: model.current, initial: true) { _, route in
                if restored { savedRoute = route?.path ?? "" }
            }
            // The search lists the last visited first.
            .onChange(of: model.onScreen, initial: true) { _, route in model.noteVisit(route) }
            .onOpenURL { url in
                guard model.hasCredentials else { return }
                if url.isFileURL {
                    model.receiveShared(url)
                } else if ShareQueue.shareID(url) != nil {
                    // The share extension left files for a chat or a new chat.
                    model.sharedFrom = model.here()
                    model.takeShares()
                } else if url.scheme == "vendetta", url.host() == "command" {
                    // vendetta://command opens the line to the Master, as the Live Activity does.
                    model.openCommand()
                } else if url.scheme == "vendetta", url.host() == "search" {
                    // vendetta://search[/QUERY] opens the search, with QUERY typed.
                    let query = url.pathComponents.dropFirst().joined(separator: " ")
                    model.closeCovers { model.openSearch(query) }
                } else if mockSay(url) {
                } else if url.scheme == "vendetta", url.host() == "voice" {
                    // vendetta://voice talks to Master from wherever you are;
                    // vendetta://voice/<topic> opens that agent's chat to talk there.
                    model.openVoice(topic: url.pathComponents.dropFirst().first)
                } else if url.scheme == "vendetta", ["view", "preview"].contains(url.host() ?? ""),
                          let page = url.pathComponents.dropFirst().first {
                    // vendetta://view/PAGE[/TOPIC] opens a pages-folder page with its chat, as a
                    // page_view does; vendetta://preview/PAGE runs it as a preview.
                    model.openPageView(PageView(
                        page: page, preview: url.host() == "preview",
                        topic: url.host() == "view" ? url.pathComponents.dropFirst(2).first : nil))
                } else if let reference = Reference(url) {
                    // A reference link names a chat, or one reply in it, by
                    // its conversation's hash, as notification taps do.
                    Task { await model.openReference(reference) }
                } else if let route = Route(url: url) {
                    // A Live Activity's, which the paired server fills.
                    model.openLink(route, sender: .paired)
                }
            }
    }

    private var searchOn: Binding<Bool> {
        Binding(get: { model.searchOpen }, set: { model.searchOpen = $0 })
    }

    /// Command mode's screen shows while the line is open; closing it ends the line.
    private var commandOn: Binding<Bool> {
        Binding(get: { model.command != nil }, set: { if !$0 { model.leaveCommand() } })
    }

    /// `vendetta://mock-say/TEXT`: under the mock, the owner says TEXT;
    /// `vendetta://mock-hold`: they begin speaking and go on.
    private func mockSay(_ url: URL) -> Bool {
        #if DEBUG
            // vendetta://mock-app-session: the agent writes a new session into the gym log in use.
            if VendettaApp.testing, url.scheme == "vendetta", url.host() == "mock-app-session" {
                MockApps.rewrite(MockApps.instance, MockApps.newSession())
                return true
            }
            // vendetta://mock-fleet/down and /up: the mock's coordinator stops answering, and answers again; /keys: it names fleet keys again.
            if VendettaApp.testing, url.scheme == "vendetta", url.host() == "mock-fleet" {
                switch url.lastPathComponent {
                case "vm-down", "vm-up": MockFleet.setVmLinked(url.lastPathComponent == "vm-up")
                case "keys": MockFleet.releaseKeys()
                default: MockFleet.setDown(url.lastPathComponent == "down")
                }
                return true
            }
            // vendetta://mock-push/TOPIC: a push for that chat arrives while the app is open.
            if VendettaApp.testing, url.scheme == "vendetta", url.host() == "mock-push" {
                _ = model.presentPush(
                    topic: url.lastPathComponent, title: "Push", body: "The checks passed. Merging now.", alert: false)
                return true
            }
            // vendetta://mock-push-tap/TOPIC[?fleet=KEY]: the owner taps a push for that chat
            // (TOPIC "root" for the root chat), as the notification center hands it over.
            if VendettaApp.testing, url.scheme == "vendetta", url.host() == "mock-push-tap" {
                model.openPush(UITestScenario.pushTap(url.lastPathComponent, fleet: url.query()))
                return true
            }
            // vendetta://mock-share/NAME: another app shares a text file of that name for a new chat.
            if VendettaApp.testing, url.scheme == "vendetta", url.host() == "mock-share" {
                let file = FileManager.default.temporaryDirectory.appendingPathComponent(url.lastPathComponent)
                try? Data("Shared".utf8).write(to: file)
                model.receiveShared(file)
                return true
            }
            // vendetta://mock-previews: every official app's preview, as a gallery draws them.
            if VendettaApp.testing, url.scheme == "vendetta", url.host() == "mock-previews" {
                previewGallery = true
                return true
            }
            guard VendettaApp.testing, url.scheme == "vendetta", url.host() == "mock-say" || url.host() == "mock-hold" else { return false }
            // A call is on: the owner speaks to the mock's ElevenLabs.
            if model.voiceCall != nil {
                let text = url.pathComponents.dropFirst().joined(separator: " ")
                if url.host() == "mock-hold" { MockVoiceCall.shared.hold() } else { MockVoiceCall.shared.say(text.removingPercentEncoding ?? text) }
                return true
            }
            if url.host() == "mock-hold" {
                MockVoiceInput.shared.hold()
                return true
            }
            let text = url.pathComponents.dropFirst().joined(separator: " ")
            MockVoiceInput.shared.say(text.removingPercentEncoding ?? text)
            return true
        #else
            return false
        #endif
    }

    @ViewBuilder
    private var content: some View {
        if !model.hasCredentials {
            PairingView()
        } else if sizeClass == .regular {
            SplitLayout()
        } else {
            CompactTabs()
        }
    }
}

/// The list beside the open conversation, for iPad and other wide windows.
struct SplitLayout: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        NavigationSplitView {
            TopicListView()
        } detail: {
            NavigationStack {
                if let route = model.selection {
                    RouteDestination(route: route).id(route)
                        .navigationDestination(for: Route.self) { RouteDestination(route: $0) }
                } else if let home = model.uiHome, case .page(let page) = home.on {
                    // A plugin's home page, such as the dashboard's Overview, while no chat is open.
                    PluginPageScreen(plugin: home.plugin, page: page, home: true).id(home.id)
                        .navigationDestination(for: Route.self) { RouteDestination(route: $0) }
                } else {
                    EmptyState("Choose a conversation", "Master, Vendetta, and every agent are in the list.")
                }
            }
        }
    }
}

struct RouteDestination: View {
    let route: Route

    var body: some View {
        if case .topic(let topic) = route {
            ChatView(topic: topic).id(topic).toolbar(.hidden, for: .tabBar)
        } else if case .log(let name) = route {
            LogChatView(name: name).id(name).toolbar(.hidden, for: .tabBar)
        } else {
            screen.tabBarGround()
        }
    }

    @ViewBuilder private var screen: some View {
        switch route {
        case .topic, .log: EmptyView()
        case .project(let project): ProjectView(project: project)
        case .tasks: TasksView()
        case .task(let id): TasksView(open: id)
        case .projectTasks(let project): TasksView(project: project)
        case .schedules: SchedulesView()
        case .projectSchedules(let project): SchedulesView(project: project)
        case .schedule(let id): ScheduleDetailView(id: id)
        case .settings: SettingsView()
        case .bottomBar: BarSettings()
        case .history: HistoryScreen()
        case .plugin(let plugin, let page): PluginPageScreen(plugin: plugin, page: page)
        }
    }
}

extension RootView {
    /// Reopens the screen from the last launch once, if it still exists.
    private func restore() {
        guard !restored else { return }
        restored = true
        // A link or a push that came first has the screen.
        if model.hasCredentials, model.current == nil, model.pendingPush == nil, let route = Route(path: savedRoute) {
            model.movingScreens {
                // The saved screen stood on Inbox's stack, whatever tab the launch starts on.
                if !model.wide { model.tab = .inbox }
                model.show(route)
            }
        }
    }
}

extension RootView {
    var inspection: Binding<AppModel.Inspection?> {
        Binding(get: { model.inspection }, set: { model.inspection = $0 })
    }

    var newAgentAsk: Binding<NewAgentAsk?> {
        Binding(get: { model.newAgentAsk }, set: { model.newAgentAsk = $0 })
    }

    var snoozeAsk: Binding<SnoozePick?> {
        Binding(get: { model.snoozing }, set: { model.snoozing = $0 })
    }

    var forwardAsk: Binding<ForwardAsk?> {
        Binding(get: { model.forwardAsk }, set: { model.forwardAsk = $0 })
    }

    var pageViewAsk: Binding<PageView?> {
        Binding(get: { model.pageViewAsk }, set: { model.pageViewAsk = $0 })
    }
}

/// The reply to a status, plan, or terminal request.
struct InspectionSheet: View {
    @Environment(AppModel.self) private var model
    let request: AppModel.Inspection

    /// The live request, which fills in after the sheet opens.
    private var current: AppModel.Inspection { model.inspection?.id == request.id ? model.inspection! : request }

    var body: some View {
        NavigationStack {
            content
                .navigationTitle("Terminal")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Done") { model.inspection = nil }
                    }
                    ToolbarItem(placement: .primaryAction) {
                        Button {
                            Haptics.select()
                            model.inspect(topic: current.topic)
                        } label: {
                            Image(systemName: "arrow.clockwise")
                        }
                        .accessibilityLabel("Refresh")
                        .disabled(current.reply == nil && current.failed == nil)
                    }
                }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    @ViewBuilder
    private var content: some View {
        if let reply = current.reply {
            TerminalView(text: reply.text)
        } else if let failed = current.failed {
            EmptyState(failed) {
                Button("Try again") { model.inspect(topic: current.topic) }
                    .buttonStyle(QuietButtonStyle())
            }
        } else {
            VStack(spacing: 12) {
                ProgressView()
                Text("Asking Vendetta…").secondFont().foregroundStyle(Quiet.ink2)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

/// A read-only copy of an agent's terminal screen.
struct TerminalView: View {
    let text: String

    private var screen: String {
        // The first line is the router's label for the snapshot.
        guard text.hasPrefix(AppModel.terminalPrefix), let newline = text.firstIndex(of: "\n") else { return text }
        return String(text[text.index(after: newline)...])
    }

    var body: some View {
        VStack(spacing: 0) {
            Label("Read-only snapshot of the agent's screen", systemImage: "eye")
                .font(Quiet.Fonts.meta)
                .foregroundStyle(Quiet.ink2)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal)
                .padding(.vertical, 8)
            ScrollView([.vertical, .horizontal]) {
                Text(screen)
                    .font(.system(.caption, design: .monospaced))
                    .foregroundStyle(Color(white: 0.9))
                    .textSelection(.enabled)
                    .fixedSize()
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .defaultScrollAnchor(.bottomLeading)
            .background(Color(white: 0.08))
            .environment(\.colorScheme, .dark)
        }
    }
}

struct ToastView: View {
    @Environment(AppModel.self) private var model
    /// Over the navigation stack, which spans the whole screen.
    var overStack = false

    var body: some View {
        if overStack { toast.belowStatusBar() } else { toast }
        #if DEBUG
            if VendettaApp.testing {
                Text(model.lastToast).font(.system(size: 2)).opacity(0.02).accessibilityIdentifier("last-toast")
            }
        #endif
    }

    @ViewBuilder private var toast: some View {
        if let toast = model.toast {
            let warns = toast.isError || toast.isWarning
            Label(toast.text, systemImage: warns ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .secondFont(.medium)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
                        .strokeBorder(Quiet.rule2, lineWidth: 1))
                .foregroundStyle(toast.isError ? Quiet.alarmInk : toast.isWarning ? Quiet.askInk : Quiet.ink)
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .transition(.move(edge: .top).combined(with: .opacity))
                .accessibilityIdentifier("toast")
                .task(id: toast.id) {
                    try? await Task.sleep(for: .seconds(toast.shownFor))
                    // A newer toast cancels this one's wait; it must not clear the newer one.
                    guard !Task.isCancelled else { return }
                    withAnimation(.snappy) { model.toast = nil }
                }
                .onTapGesture { withAnimation(.snappy) { model.toast = nil } }
        }
    }
}

/// Live connection state, shown only when it matters.
struct ConnectionBanner: View {
    @Environment(AppModel.self) private var model
    /// Connecting for a while; a quick reconnect, as after a refresh or coming
    /// back to the app, shows nothing.
    @State private var slow = false

    var body: some View {
        Group {
            // One view through every try, which would close its menu.
            if let unreached = model.computers?.unreached {
                Menu { ComputerItems(retry: true) } label: {
                    banner(unreached, icon: "wifi.slash", id: "unreached-banner")
                }
                .buttonStyle(.plain)
            } else {
                content
            }
        }
        .task(id: model.link == .connecting) {
            slow = false
            guard model.link == .connecting else { return }
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            slow = !Task.isCancelled
        }
    }

    @ViewBuilder private var content: some View {
        switch model.link {
        case .online:
            VStack(spacing: 0) {
                // The coordinator is not answering: a worker serves directly, until it is back.
                if let direct = model.direct {
                    Button {
                        model.toast = .init(
                            text: "Your coordinator isn't answering, so this iPhone talks to \(direct.name) directly. "
                                + "It moves back once the coordinator answers.", isWarning: true)
                    } label: {
                        banner("Direct to \(direct.name)", icon: "server.rack")
                    }
                    .buttonStyle(.plain)
                }
                // An install replaced the worker's binary while it ran: it asks for a restart.
                if model.workerOutdated {
                    Button {
                        model.toast = .init(
                            text: "Vendetta was updated while the worker ran, so it still runs the old build. "
                                + "Restart it on your computer, on Linux with systemctl --user restart vendetta-notify, "
                                + "on a Mac with launchctl kickstart -k gui/$(id -u)/dev.vendetta.notify", isWarning: true)
                    } label: {
                        banner("Restart the worker: it runs the old build", icon: "arrow.clockwise",
                               tint: Quiet.alarmInk, id: "worker-outdated-banner")
                    }
                    .buttonStyle(.plain)
                }
            }
        case .idle:
            EmptyView()
        case .connecting:
            if slow { banner("Connecting…", icon: nil) }
        case .waiting:
            Button {
                model.reconnectNow()
            } label: {
                banner(AppModel.offline, icon: "wifi.slash")
            }
            .buttonStyle(.plain)
            .accessibilityHint("Tries again now")
        case .refused(_, let message):
            banner(message, icon: "lock.slash")
        }
    }

    func banner(_ text: String, icon: String?, tint: Color? = nil, id: String = "connection-banner") -> some View {
        HStack(spacing: 8) {
            if let icon { Image(systemName: icon) } else { ProgressView().controlSize(.small) }
            Text(text)
        }
        .font(Quiet.Fonts.meta)
        .foregroundStyle(tint ?? Quiet.ink2)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, Quiet.Metrics.side)
        .padding(.vertical, 6)
        .background(Quiet.paper)
        .tapArea(above: 8, below: 8)
        .accessibilityIdentifier(id)
    }
}

extension AppModel {
    /// No connection, wherever it is said.
    static let offline = "Offline · reconnecting"
}

/// Voice mode while you are elsewhere in the app: its state, a tap to pause or
/// interrupt, and buttons to open its chat or end it.
struct VoicePill: View {
    @Environment(AppModel.self) private var model
    let voice: VoiceMode

    var body: some View {
        HStack(spacing: 12) {
            Button {
                Haptics.select()
                model.endVoiceMode()
            } label: {
                ZStack {
                    Circle().fill(color.opacity(0.2)).frame(width: 40, height: 40)
                        .scaleEffect(voice.phase == .listening ? 1 + CGFloat(voice.level) * 0.3 : 1)
                    Image(systemName: symbol).foregroundStyle(color).font(.body.weight(.semibold))
                }
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(title). Ends voice mode")
            Button {
                model.show(.topic(voice.topic))
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text(model.listing.displayName(voice.topic)).secondFont(.semibold).lineLimit(1)
                    Text(title).font(Quiet.Fonts.meta).foregroundStyle(Quiet.ink2).lineLimit(1)
                }
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens the conversation")
        }
        .padding(.leading, 8)
        .padding(.trailing, 12)
        .padding(.vertical, 8)
        .background(Quiet.paper2, in: Capsule())
        .overlay(Capsule().strokeBorder(Quiet.rule2, lineWidth: 1))
        .accessibilityIdentifier("voice-pill")
    }

    private var color: Color { VoiceSound(voice.phase, heard: voice.heard).tone }

    private var symbol: String {
        switch voice.phase {
        case .listening: return "mic.fill"
        case .speaking: return "speaker.wave.2.fill"
        case .paused, .muted: return "mic.slash.fill"
        case .needsScreen: return "hand.raised.fill"
        case .sending, .waiting: return "ellipsis"
        }
    }

    private var title: String {
        switch voice.phase {
        case .listening: return voice.heard ? "Listening…" : "Speak now"
        case .sending: return "Sending"
        case .waiting: return "Working"
        case .speaking: return "Speaking"
        case .paused: return "Paused"
        case .needsScreen: return "Needs you on screen"
        case .muted: return "Muted"
        }
    }
}
