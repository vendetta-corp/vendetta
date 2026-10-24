import MuxscopeKit
import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.horizontalSizeClass) private var sizeClass
    /// The open screen, restored when the app relaunches.
    @SceneStorage("route") private var savedRoute = ""
    @State private var restored = false

    var body: some View {
        content
            .sheet(item: inspection) { InspectionSheet(request: $0) }
            .overlay(alignment: .top) { ToastView() }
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
                if url.scheme == "muxscope", url.host() == "voice" {
                    // muxscope://voice talks to Master; muxscope://voice/<topic> to that agent.
                    let id = url.pathComponents.dropFirst().first
                    let topic = id ?? model.state.tree(filter: "").master?.id
                    model.show(.topic(topic))
                    model.startVoiceMode(topic: topic)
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
        case .tasks: TasksView()
        case .schedules: SchedulesView()
        case .schedule(let id): ScheduleDetailView(id: id)
        case .settings: SettingsView()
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
        case .plan: return "Plan"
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
            case .plan:
                ScrollView {
                    MessageContent(message: reply, active: false, toggle: nil)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding()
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
            Label(toast.text, systemImage: toast.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .font(.subheadline.weight(.medium))
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(.regularMaterial, in: Capsule())
                .foregroundStyle(toast.isError ? Color.red : Color.primary)
                .shadow(color: .black.opacity(0.15), radius: 12, y: 4)
                .padding(.top, 8)
                .transition(.move(edge: .top).combined(with: .opacity))
                .accessibilityIdentifier("toast")
                .task(id: toast.id) {
                    try? await Task.sleep(nanoseconds: 2_600_000_000)
                    withAnimation(.snappy) { model.toast = nil }
                }
                .onTapGesture { withAnimation(.snappy) { model.toast = nil } }
        }
    }
}

/// Live connection state, shown only when it matters.
struct ConnectionBanner: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        switch model.link {
        case .online, .idle:
            EmptyView()
        case .connecting:
            banner("Connecting…", icon: nil)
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
