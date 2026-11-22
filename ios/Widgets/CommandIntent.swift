// Not in the simulator, whose App Intents lack what this needs.
#if canImport(AppIntents) && !targetEnvironment(simulator)
import AppIntents
import LiveActivity

/// A command mode Live Activity button: Mute, Repeat, or End. Built into
/// both the widget extension, which draws the buttons, and the app, where
/// iOS runs it, even from the lock screen.
struct CommandLineIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Command mode"
    static let isDiscoverable = false

    @Parameter(title: "Action") var action: String

    init() {}

    init(_ action: LiveCommand.Action) {
        self.action = action.rawValue
    }

    @MainActor
    func perform() async throws -> some IntentResult {
        if let action = LiveCommand.Action(rawValue: action) { LiveCommand.handler?(action) }
        return .result()
    }
}
#endif
