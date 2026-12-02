import Foundation

/// How long the agent's running turn has taken, as the working line says it.
public enum Elapsed {
    /// "12s", "1m 20s", "1h 3m".
    public static func text(_ seconds: TimeInterval) -> String { elapsedText(seconds: seconds) }

    /// When the running turn began: the worker's `started` (milliseconds),
    /// whenever it says, since a turn a manager, a schedule, or background
    /// work started has no owner message; else the newest owner message, when
    /// no final reply came after it (else it began an earlier turn), never
    /// after the moment the app first saw the agent running; else that moment.
    public static func turnStart(_ messages: [Message], seen: Date, started: Int64? = nil) -> Date {
        if let started { return Date(timeIntervalSince1970: TimeInterval(started) / 1000) }
        guard let owner = messages.lastIndex(where: { $0.from == .owner }),
            !messages[(owner + 1)...].contains(where: \.isFinal)
        else { return seen }
        return min(messages[owner].date, seen)
    }
}
