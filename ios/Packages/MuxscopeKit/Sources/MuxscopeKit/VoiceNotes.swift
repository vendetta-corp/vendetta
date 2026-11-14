import Foundation

/// How long the owner's voice notes may run: the server's limit once it says
/// one, and when to show the time left.
public enum VoiceLimit {
    /// The limit before the server says one.
    public static let standard = Int(Kit.constants.voiceSeconds)
    /// The time left shows once this little remains.
    public static let warning: TimeInterval = 60

    /// The seconds left, rounded up, once a minute or less remains; nil before.
    public static func remaining(elapsed: TimeInterval, limit: TimeInterval) -> Int? {
        let left = max(0, limit - elapsed)
        guard left <= warning else { return nil }
        return Int(left.rounded(.up))
    }

    /// The limit a recording takes: the server's last word, else the standard.
    public static func seconds(server: Int?) -> Int {
        guard let server, server > 0 else { return standard }
        return server
    }

    /// `0:42 left`, as the recorder shows it.
    public static func label(_ seconds: Int) -> String {
        "\(seconds / 60):\(String(format: "%02d", seconds % 60)) left"
    }
}

/// The owner's voice notes this device keeps until Muxscope accepted them:
/// outside the caches, which the system may clear, so Send again finds them
/// after a failure, bounded to the newest few, kept a week at most.
public enum KeptVoice {
    public static let newest = 20
    public static let age: TimeInterval = 7 * 24 * 3600

    /// Which kept notes go: all but the newest `newest`, and any older than `age`.
    public static func expired(_ notes: [(id: String, saved: Date)], now: Date) -> [String] {
        let ordered = notes.sorted { $0.saved != $1.saved ? $0.saved > $1.saved : $0.id < $1.id }
        return ordered.enumerated().compactMap { index, note in
            index >= newest || now.timeIntervalSince(note.saved) > age ? note.id : nil
        }
    }

    /// The blobs of owner voice notes that `events` settled, as `state` has
    /// them once the events are applied: accepted, or given their transcript.
    /// Those need not be kept any more.
    public static func settled(by events: [JSON], in state: ChatState) -> [String] {
        var ids: [String] = []
        for event in events {
            let message: Message?
            switch event["type"].string {
            case "outcome":
                guard let id = event["id"].id, event["outcome"].string == Outcome.accepted.rawValue else { continue }
                message = state.find(event["topic"].string, id: id)
            case "message", "edit":
                message = Message(json: event["message"]).flatMap { state.find($0.topic, id: $0.id) ?? $0 }
            default:
                continue
            }
            guard let message, settled(message) else { continue }
            ids += message.blobs.map(\.id).filter { !$0.hasPrefix("local-") }
        }
        return ids
    }

    /// An owner voice note Muxscope accepted or transcribed.
    public static func settled(_ message: Message) -> Bool {
        message.from == .owner && message.kind == .voice && (message.delivery == .accepted || message.transcript != nil)
    }
}
