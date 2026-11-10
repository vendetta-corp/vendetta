import Foundation

/// How long the agent's running turn has taken, as the working line says it.
public enum Elapsed {
    /// "12s", "1m 20s", "1h 3m".
    public static func text(_ seconds: TimeInterval) -> String {
        let total = max(0, Int(seconds))
        let (hours, minutes, rest) = (total / 3600, total % 3600 / 60, total % 60)
        if hours > 0 { return "\(hours)h \(minutes)m" }
        if minutes > 0 { return "\(minutes)m \(rest)s" }
        return "\(rest)s"
    }

    /// When the running turn began: the newest owner message, when no final
    /// reply came after it (else it began an earlier turn), never after the
    /// moment the app first saw the agent running; else that moment.
    public static func turnStart(_ messages: [Message], seen: Date) -> Date {
        guard let owner = messages.lastIndex(where: { $0.from == .owner }),
            !messages[(owner + 1)...].contains(where: \.isFinal)
        else { return seen }
        return min(messages[owner].date, seen)
    }
}
