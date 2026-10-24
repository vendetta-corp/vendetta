import MuxscopeKit
import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Group {
            if model.hasCredentials {
                @Bindable var model = model
                NavigationStack(path: $model.path) {
                    TopicListView()
                        .navigationDestination(for: Route.self) { route in
                            switch route {
                            case .topic(let topic): ChatView(topic: topic)
                            case .tasks: TasksView()
                            case .settings: SettingsView()
                            }
                        }
                }
            } else {
                PairingView()
            }
        }
        .overlay(alignment: .top) { ToastView() }
        .animation(.snappy, value: model.hasCredentials)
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
