import MuxscopeKit
import ShareQueue
import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.horizontalSizeClass) private var sizeClass
    /// The open screen, restored when the app relaunches.
    @SceneStorage("route") private var savedRoute = ""
    @State private var restored = false

    var body: some View {
        content
            .tint(Color.app)
            .onChange(of: AccentStore.shared.choice, initial: true) { _, _ in AccentStore.shared.applyToWindows() }
            .onChange(of: AccentStore.shared.custom) { _, _ in AccentStore.shared.applyToWindows() }
            .onChange(of: AccentStore.shared.matchProjects) { _, _ in AccentStore.shared.applyToWindows() }
            .onChange(of: model.accentContext(model.current), initial: true) { _, context in
                // The accent follows the screen, in step with the navigation.
                withAnimation(.easeInOut(duration: 0.35)) { AccentStore.shared.context = context }
                AccentStore.shared.applyToWindows()
            }
            .sheet(item: inspection) { InspectionSheet(request: $0) }
            .overlay(alignment: .top) { ToastView() }
            .overlay(alignment: .top) { AlertBannerView() }
            .animation(.snappy, value: model.alertNotice?.id)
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
            }
            .animation(.snappy, value: model.voiceMode == nil)
            .animation(.snappy, value: model.hasCredentials)
            .onAppear {
                model.wide = sizeClass == .regular
                restore()
            }
            .onChange(of: sizeClass) { _, size in model.wide = size == .regular }
            .onChange(of: model.current) { _, route in
                if restored { savedRoute = route?.path ?? "" }
            }
            .onOpenURL { url in
                guard model.hasCredentials else { return }
                if url.isFileURL {
                    model.receiveShared(url)
                } else if ShareQueue.shareID(url) != nil {
                    // The share extension left files for a chat or a new chat.
                    model.takeShares()
                } else if url.scheme == "muxscope", url.host() == "voice" {
                    // muxscope://voice talks to Master from wherever you are;
                    // muxscope://voice/<topic> opens that agent's chat to talk there.
                    if let id = url.pathComponents.dropFirst().first {
                        model.show(.topic(id))
                        model.startVoiceMode(topic: id)
                    } else {
                        model.startVoiceMode(topic: model.state.tree(filter: "").master?.id)
                    }
                } else if let reference = Reference(url) {
                    // A reference link names a chat, or one reply in it, by
                    // its conversation's hash, as notification taps do.
                    Task { await model.openReference(reference) }
                } else if let route = Route(url: url) {
                    model.show(route)
                }
            }
    }

    @ViewBuilder
    private var content: some View {
        if !model.hasCredentials {
            PairingView()
        } else if sizeClass == .regular {
            SplitLayout()
        } else {
            @Bindable var model = model
            NavigationStack(path: $model.path) {
                TopicListView()
                    .navigationDestination(for: Route.self) { RouteDestination(route: $0) }
            }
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
                } else {
                    ContentUnavailableView(
                        "Choose a Conversation", systemImage: "bubble.left.and.bubble.right",
                        description: Text("Master, Muxscope, and every agent are in the list."))
                }
            }
        }
    }
}

struct RouteDestination: View {
    let route: Route

    var body: some View {
        switch route {
        case .topic(let topic): ChatView(topic: topic)
        case .project(let project): ProjectView(project: project)
        case .tasks: TasksView().modifier(AdvancedNote())
        case .task(let id): TasksView(open: id).modifier(AdvancedNote())
        case .projectTasks(let project): TasksView(project: project).modifier(AdvancedNote())
        case .schedules: SchedulesView().modifier(AdvancedNote())
        case .projectSchedules(let project): SchedulesView(project: project).modifier(AdvancedNote())
        case .schedule(let id): ScheduleDetailView(id: id).modifier(AdvancedNote())
        case .settings: SettingsView()
        case .people: PeopleView()
        case .sharing: SharesView()
        case .claudeLogin: ClaudeLoginView().modifier(AdvancedNote())
        case .connections: ConnectionsView()
        case .providerItems(let provider, let owner): ProviderEntriesScreen(provider: provider, owner: owner)
        case .overview: CanvasScreen().modifier(AdvancedNote())
        }
    }
}

/// A screen Simple mode leaves out, reached by a link or a notification
/// anyway: it opens as usual, under a note saying so with the switch.
struct AdvancedNote: ViewModifier {
    @Environment(AppModel.self) private var model

    func body(content: Content) -> some View {
        content.safeAreaInset(edge: .top, spacing: 0) {
            if model.simple {
                HStack(spacing: 10) {
                    Image(systemName: "slider.horizontal.3").foregroundStyle(Quiet.ink2)
                    Text("This is in Advanced mode.")
                        .font(Quiet.Fonts.rowSecondary)
                        .foregroundStyle(Quiet.ink)
                    Spacer(minLength: 4)
                    Button("Switch to Advanced") {
                        Haptics.select()
                        withAnimation(.quietMotion) { model.simple = false }
                    }
                    .font(Quiet.Fonts.rowSecondary.weight(.semibold))
                    .accessibilityIdentifier("advanced-note-switch")
                }
                .padding(.horizontal, Quiet.Metrics.gutter)
                .padding(.vertical, 10)
                .background(Quiet.paper2)
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("advanced-note")
            }
        }
    }
}

extension RootView {
    /// Reopens the screen from the last launch once, if it still exists.
    private func restore() {
        guard !restored else { return }
        restored = true
        if model.hasCredentials, let route = Route(path: savedRoute) {
            model.show(route)
        }
    }
}

extension RootView {
    var inspection: Binding<AppModel.Inspection?> {
        Binding(get: { model.inspection }, set: { model.inspection = $0 })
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
                .navigationTitle(title)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Done") { model.inspection = nil }
                    }
                    ToolbarItem(placement: .primaryAction) {
                        Button {
                            Haptics.select()
                            model.inspect(current.kind, topic: current.topic)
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

    private var title: String {
        switch current.kind {
        case .status: return "Status"
        case .terminal: return "Terminal"
        }
    }

    @ViewBuilder
    private var content: some View {
        if let reply = current.reply {
            switch current.kind {
            case .terminal:
                TerminalView(text: reply.text)
            case .status:
                ScrollView {
                    VStack(spacing: 14) {
                        if let topic = current.topic.flatMap({ model.state.topics[$0] }) {
                            StateBadge(state: topic.state, size: 64)
                            Text(topic.state.label).font(.title3.weight(.semibold))
                        }
                        Text(reply.text)
                            .multilineTextAlignment(.center)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(24)
                }
            }
        } else if let failed = current.failed {
            ContentUnavailableView {
                Label(failed, systemImage: "exclamationmark.triangle")
            } actions: {
                Button("Try Again") { model.inspect(current.kind, topic: current.topic) }
                    .buttonStyle(.bordered)
            }
        } else {
            VStack(spacing: 12) {
                ProgressView()
                Text("Asking Muxscope…").font(.subheadline).foregroundStyle(.secondary)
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
                .font(.footnote)
                .foregroundStyle(.secondary)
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

    var body: some View {
        if let toast = model.toast {
            let warns = toast.isError || toast.isWarning
            Label(toast.text, systemImage: warns ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .font(.subheadline.weight(.medium))
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(Quiet.paper2, in: RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: Quiet.Metrics.insetRadius, style: .continuous)
                        .strokeBorder(Quiet.rule2, lineWidth: 1))
                .foregroundStyle(toast.isError ? Quiet.alarm : toast.isWarning ? Quiet.ask : Quiet.ink)
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .transition(.move(edge: .top).combined(with: .opacity))
                .accessibilityIdentifier("toast")
                .task(id: toast.id) {
                    try? await Task.sleep(nanoseconds: toast.isWarning ? 6_000_000_000 : 2_600_000_000)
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
        content.task(id: model.link == .connecting) {
            slow = false
            guard model.link == .connecting else { return }
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            slow = !Task.isCancelled
        }
    }

    @ViewBuilder private var content: some View {
        switch model.link {
        case .online, .idle:
            EmptyView()
        case .connecting:
            if slow { banner("Connecting…", icon: nil) }
        case .waiting(let seconds):
            Button {
                model.reconnectNow()
            } label: {
                banner(seconds < 2 ? "Reconnecting…" : "Offline · tap to retry", icon: "wifi.slash")
            }
            .buttonStyle(.plain)
        case .refused(_, let message):
            banner(message, icon: "lock.slash")
        }
    }

    func banner(_ text: String, icon: String?) -> some View {
        HStack(spacing: 8) {
            if let icon { Image(systemName: icon) } else { ProgressView().controlSize(.small) }
            Text(text)
        }
        .font(.footnote.weight(.medium))
        .foregroundStyle(.secondary)
        .frame(maxWidth: .infinity)
        .padding(.vertical, 6)
        .background(.bar)
        .accessibilityIdentifier("connection-banner")
    }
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
                        .scaleEffect(voice.phase == .listening ? 1 + CGFloat(voice.recorder.level) * 0.3 : 1)
                    Image(systemName: symbol).foregroundStyle(color).font(.body.weight(.semibold))
                }
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(title). Ends voice mode")
            Button {
                model.show(.topic(voice.topic))
            } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text(model.state.displayName(voice.topic)).font(.subheadline.weight(.semibold)).lineLimit(1)
                    Text(title).font(.caption).foregroundStyle(.secondary).lineLimit(1)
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

    private var color: Color {
        switch voice.phase {
        case .listening: return voice.heard ? .red : .app
        case .speaking: return .green
        case .needsScreen: return .orange
        default: return .gray
        }
    }

    private var symbol: String {
        switch voice.phase {
        case .listening: return "mic.fill"
        case .speaking: return "speaker.wave.2.fill"
        case .paused: return "mic.slash.fill"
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
        }
    }
}
