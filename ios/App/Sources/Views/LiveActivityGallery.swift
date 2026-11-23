import LiveActivity
import SwiftUI

#if DEBUG

/// `-UITestScenario liveactivity` with `MUX_LIVE_GALLERY` one of `status`,
/// `many`, `needs`, `needs-busy`, `long`, `quiet`, `coach`, `print`, `ended`, `command`, `command-muted`, and with usage `usage`,
/// `usage-low`, `usage-critical`, `usage-critical-needs`, `usage-two`: the Live Activity views as the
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

    static func row(_ name: String, _ color: Int?, _ needs: Int, _ working: Int) -> LiveContent.ProjectRow {
        .init(name: name, color: color, needs: needs, working: working)
    }

    static func status(_ needs: Int, _ working: Int, _ rows: [LiveContent.ProjectRow], more: Int? = nil,
                       question: String? = nil, usage: [LiveContent.Usage]? = nil) -> LiveActivityGallery {
        .init(kind: .status, content: LiveContent(
            title: rows.first?.name ?? "All quiet", subtitle: question,
            icon: needs > 0 ? "questionmark.bubble" : "gearshape.2", tone: needs > 0 ? "ask" : "accent",
            summary: .init(needs: needs, working: working), projects: rows, more: more, usage: usage, topic: "t-running"))
    }

    /// A provider's usage, its window resetting `hours` from now.
    static func usage(_ name: String, _ left: Int, _ window: String, hours: Double) -> LiveContent.Usage {
        .init(name: name, left: left, window: window, resets: ms(hours * 3600))
    }

    static let status = Self.status(0, 4, [row("vendetta", 6, 0, 2), row("dot", 0, 0, 1), row("fit", 2, 0, 1)])

    static let scenarios: [String: LiveActivityGallery] = [
        "status": status,
        "many": Self.status(0, 9, [row("vendetta", 6, 0, 3), row("web", 9, 0, 2), row("dot", 0, 0, 1), row("fit", 2, 0, 1)], more: 2),
        "needs": Self.status(1, 3, [row("vendetta", 6, 1, 2), row("dot", 0, 0, 1)], question: "Run the migration now?"),
        "needs-busy": Self.status(2, 5, [row("vendetta", 6, 1, 2), row("fit", 2, 1, 0), row("web", 9, 0, 2), row("dot", 0, 0, 1)],
                                  question: "Run the migration now?"),
        "long": Self.status(1, 7, [row("infrastructure-provisioning-tools", 4, 1, 3), row("dot", 0, 0, 2), row("vendetta", 6, 0, 2)], more: 1,
                            question: "Should I also migrate the Discord adapter to the new checkpoint format now?"),
        "usage": Self.status(0, 4, [row("vendetta", 6, 0, 2), row("dot", 0, 0, 1), row("fit", 2, 0, 1)],
                             usage: [usage("Claude", 70, "wk", hours: 52), usage("Claude", 62, "5h", hours: 2.3)]),
        "usage-low": Self.status(0, 4, [row("vendetta", 6, 0, 2), row("dot", 0, 0, 1), row("fit", 2, 0, 1)],
                                 usage: [usage("Claude", 18, "wk", hours: 52), usage("Claude", 55, "5h", hours: 2.3)]),
        "usage-critical": Self.status(0, 3, [row("vendetta", 6, 0, 2), row("dot", 0, 0, 1)],
                                      usage: [usage("Claude", 7, "wk", hours: 30), usage("Claude", 40, "5h", hours: 1.2)]),
        "usage-critical-needs": Self.status(1, 3, [row("vendetta", 6, 1, 2), row("dot", 0, 0, 1)],
                                            question: "Run the migration now?", usage: [usage("Claude", 7, "wk", hours: 30), usage("Claude", 40, "5h", hours: 1.2)]),
        "usage-two": Self.status(1, 7, [row("vendetta", 6, 1, 3), row("web", 9, 0, 2), row("dot", 0, 0, 1), row("fit", 2, 0, 1)],
                                 more: 1, question: "Run the migration now?",
                                 usage: [usage("Claude", 70, "wk", hours: 52), usage("Codex", 15, "wk", hours: 75)]),
        "quiet": .init(kind: .status, content: LiveContent(title: "All quiet", icon: "checkmark.circle", tone: "ok",
                                                          summary: .init(needs: 0, working: 0))),
        "coach": .init(
            kind: .agent,
            content: LiveContent(
                title: "Squats · set 3 of 5", subtitle: "Next: 8 reps at 100 kg",
                status: .init(text: "Rest", tone: "accent"), progress: .init(value: 3, total: 5),
                timer: .init(ends: ms(90)), icon: "figure.strengthtraining.traditional", tone: "accent",
                source: "Coach", topic: "t-coach")),
        // A watcher's: credited to its process, with no chat to open.
        "print": .init(
            kind: .agent,
            content: LiveContent(
                title: "Bracket print", subtitle: "Layer 112 of 240",
                status: .init(text: "Printing", tone: "live"), progress: .init(value: 47, total: 100),
                icon: "printer.fill", tone: "ok", source: "bambu-watch-p1p")),
        "command": .init(
            kind: .command,
            content: LiveCommand.content(state: "listening", last: "Two agents finished. Nothing waits on you.", began: ms(-724))),
        "command-muted": .init(
            kind: .command,
            content: LiveCommand.content(state: "muted", last: "Deploy waits on your approval.", began: ms(-1260))),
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
            Group {
                if kind == .command {
                    LiveCommandView(content: content) { action, muted in LiveCommandLabel(action, muted: muted) }
                } else {
                    LiveLockScreenView(kind: kind, content: content)
                }
            }
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            label("Dynamic Island, expanded")
            if kind == .command {
                LiveCommandView(content: content, island: true) { action, muted in LiveCommandLabel(action, muted: muted, island: true) }
                    .padding(.horizontal, 14).padding(.top, 16).padding(.bottom, 18)
                    .background(Color.black, in: RoundedRectangle(cornerRadius: 44, style: .continuous))
                    .environment(\.colorScheme, .dark)
            } else {
                expanded
            }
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
