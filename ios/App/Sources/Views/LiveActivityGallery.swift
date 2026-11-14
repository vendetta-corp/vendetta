import LiveActivity
import SwiftUI

#if DEBUG

/// `-UITestScenario liveactivity`, `MUX_LIVE_GALLERY=status|coach`: the Live
/// Activity views as the lock screen and the Dynamic Island draw them, for
/// screenshots where WidgetKit cannot run.
struct LiveActivityGallery: View {
    let kind: LiveKind
    let content: LiveContent

    static var current: LiveActivityGallery? {
        let env = ProcessInfo.processInfo.environment["MUX_LIVE_GALLERY"]
        guard UITestScenario.argument("-UITestScenario") == "liveactivity" || env != nil else { return nil }
        return env == "coach" ? coach : status
    }

    static let status = LiveActivityGallery(
        kind: .status,
        content: LiveContent(
            title: "muxscope / tests", subtitle: "Run the migration now?",
            status: .init(text: "Question", tone: "ask"), icon: "hand.raised.fill", tone: "ask",
            summary: .init(needs: 1, working: 2, ready: 3), topic: "t-question"))

    static let coach = LiveActivityGallery(
        kind: .agent,
        content: LiveContent(
            title: "Squats", subtitle: "Set 3 of 5 · 100 kg",
            status: .init(text: "Rest", tone: "accent"), progress: .init(value: 3, total: 5),
            timer: .init(ends: Int64((Date().timeIntervalSince1970 + 90) * 1000)),
            counters: [.init(label: "Reps", value: "8"), .init(label: "Weight", value: "100 kg")],
            icon: "figure.strengthtraining.traditional", tone: "accent", topic: "t-coach"))

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                label("Lock screen")
                LiveLockScreenView(kind: kind, content: content)
                    .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 22))
                label("Dynamic Island, expanded")
                VStack(spacing: 6) {
                    HStack(alignment: .top) {
                        LiveExpandedLeading(kind: kind, content: content)
                        Spacer()
                        LiveExpandedTrailing(kind: kind, content: content)
                    }
                    LiveExpandedBottom(kind: kind, content: content)
                }
                .padding(.horizontal, 18).padding(.vertical, 16)
                .background(Color.black, in: RoundedRectangle(cornerRadius: 40))
                .environment(\.colorScheme, .dark)
                label("Compact and minimal")
                HStack(spacing: 16) {
                    HStack {
                        LiveCompactLeading(kind: kind, content: content)
                        Spacer(minLength: 90)
                        LiveCompactTrailing(kind: kind, content: content)
                    }
                    .padding(.horizontal, 14).frame(height: 37)
                    .background(Color.black, in: Capsule())
                    LiveMinimal(kind: kind, content: content)
                        .frame(width: 37, height: 37)
                        .background(Color.black, in: Circle())
                }
                .environment(\.colorScheme, .dark)
            }
            .padding(16)
        }
        .background(Color(white: 0.5).opacity(0.25))
    }

    private func label(_ text: String) -> some View {
        Text(text).font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
    }
}

#endif
