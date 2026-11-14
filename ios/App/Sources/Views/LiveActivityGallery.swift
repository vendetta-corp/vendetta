import LiveActivity
import SwiftUI

#if DEBUG

/// `-UITestScenario liveactivity` with `MUX_LIVE_GALLERY` one of `status`,
/// `working`, `quiet`, `long`, `coach`, `ended`: the Live Activity views as the
/// lock screen and the Dynamic Island place them, over a busy wallpaper, for
/// screenshots where WidgetKit cannot run.
struct LiveActivityGallery: View {
    let kind: LiveKind
    let content: LiveContent

    static var current: LiveActivityGallery? {
        let env = ProcessInfo.processInfo.environment["MUX_LIVE_GALLERY"]
        guard UITestScenario.argument("-UITestScenario") == "liveactivity" || env != nil else { return nil }
        return scenarios[env ?? "status"] ?? status
    }

    static func ms(_ seconds: Double) -> Int64 { Int64((Date().timeIntervalSince1970 + seconds) * 1000) }

    static let status = LiveActivityGallery(
        kind: .status,
        content: LiveContent(
            title: "tests", subtitle: "Run the migration now?",
            status: .init(text: "Question", tone: "ask"), icon: "questionmark.bubble", tone: "ask",
            summary: .init(needs: 1, working: 2, ready: 3), topic: "t-question"))

    static let scenarios: [String: LiveActivityGallery] = [
        "status": status,
        "working": .init(
            kind: .status,
            content: LiveContent(
                title: "release notes", subtitle: "2 agents working", icon: "gearshape.2", tone: "accent",
                summary: .init(needs: 0, working: 2, ready: 4), topic: "t-running")),
        "quiet": .init(
            kind: .status,
            content: LiveContent(
                title: "All quiet", subtitle: "0 agents ready", icon: "checkmark.circle", tone: "ok",
                summary: .init(needs: 0, working: 0, ready: 0))),
        "long": .init(
            kind: .status,
            content: LiveContent(
                title: "Refactor the messaging router's delivery",
                subtitle: "Should I also migrate the Discord adapter to the new checkpoint format now?",
                status: .init(text: "Approval", tone: "ask"), icon: "hand.raised", tone: "ask",
                summary: .init(needs: 12, working: 7, ready: 30), topic: "t-approval")),
        "coach": .init(
            kind: .agent,
            content: LiveContent(
                title: "Squats · set 3 of 5", subtitle: "Next: 8 reps at 100 kg",
                status: .init(text: "Rest", tone: "accent"), progress: .init(value: 3, total: 5),
                timer: .init(ends: ms(90)), icon: "figure.strengthtraining.traditional", tone: "accent",
                topic: "t-coach")),
        "ended": .init(
            kind: .agent,
            content: LiveContent(
                title: "Squats · set 5 of 5", subtitle: "Rest over: last set",
                status: .init(text: "Rest", tone: "accent"), progress: .init(value: 5, total: 5),
                timer: .init(ends: ms(-30)), icon: "figure.strengthtraining.traditional", tone: "accent",
                topic: "t-coach")),
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            label("Lock screen")
            LiveLockScreenView(kind: kind, content: content)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            label("Dynamic Island, expanded")
            expanded
            label("Compact and minimal")
            HStack(spacing: 10) {
                HStack(spacing: 0) {
                    LiveCompactLeading(kind: kind, content: content)
                    Spacer(minLength: 120)
                    LiveCompactTrailing(kind: kind, content: content)
                }
                .padding(.horizontal, 14).frame(height: 37)
                .background(Color.black, in: Capsule())
                Spacer(minLength: 0)
                LiveMinimal(kind: kind, content: content)
                    .frame(width: 37, height: 37)
                    .background(Color.black, in: Circle())
            }
            Spacer()
        }
        .padding(.horizontal, 12)
        .padding(.top, 70)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background { wallpaper }
    }

    /// The expanded island: leading and trailing beside the camera, center
    /// between them, bottom across.
    private var expanded: some View {
        VStack(spacing: 4) {
            HStack(alignment: .top, spacing: 10) {
                LiveExpandedLeading(kind: kind, content: content)
                LiveExpandedCenter(kind: kind, content: content).padding(.top, 2)
                LiveExpandedTrailing(kind: kind, content: content).padding(.top, 4)
            }
            LiveExpandedBottom(kind: kind, content: content)
        }
        .padding(.horizontal, 14).padding(.top, 16).padding(.bottom, 18)
        .background(Color.black, in: RoundedRectangle(cornerRadius: 44, style: .continuous))
        .environment(\.colorScheme, .dark)
    }

    /// A busy wallpaper, so legibility over it shows.
    private var wallpaper: some View {
        ZStack {
            LinearGradient(
                colors: [Color(red: 0.95, green: 0.55, blue: 0.3), Color(red: 0.35, green: 0.25, blue: 0.75),
                         Color(red: 0.1, green: 0.55, blue: 0.6)],
                startPoint: .topLeading, endPoint: .bottomTrailing)
            Circle().fill(Color.yellow.opacity(0.8)).frame(width: 220).offset(x: 120, y: -260)
            Circle().fill(Color.white.opacity(0.7)).frame(width: 160).offset(x: -140, y: -60)
            Circle().fill(Color.black.opacity(0.55)).frame(width: 240).offset(x: 110, y: 40)
            Rectangle().fill(Color.white.opacity(0.6)).frame(width: 500, height: 40).rotationEffect(.degrees(-25))
                .offset(y: -140)
        }
        .clipped()
        .ignoresSafeArea()
    }

    private func label(_ text: String) -> some View {
        Text(text).font(.footnote.weight(.semibold)).foregroundStyle(.white)
            .shadow(color: .black.opacity(0.6), radius: 3)
    }
}

#endif
