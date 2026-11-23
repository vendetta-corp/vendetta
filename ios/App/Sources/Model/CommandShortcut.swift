// Not in the simulator, whose App Intents lack what this needs.
#if canImport(AppIntents) && !targetEnvironment(simulator)
import AppIntents

/// "Start command mode": from Siri, Shortcuts, or the Action button, the
/// open line to the Master, as the headset on the chat list starts it.
struct StartCommandIntent: AppIntent {
    static let title: LocalizedStringResource = "Start Command Mode"
    static let description = IntentDescription("Opens a spoken line to the Master.")
    static let openAppWhenRun = true

    @MainActor
    func perform() async throws -> some IntentResult {
        AppDelegate.model?.enterCommand()
        return .result()
    }
}

struct VendettaShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: StartCommandIntent(),
            phrases: ["Start command mode in \(.applicationName)", "Talk to the Master in \(.applicationName)"],
            shortTitle: "Command Mode", systemImageName: "headphones")
    }
}
#endif
