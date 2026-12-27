import Foundation

extension WireSecretCard {
    /// What the card says (the kit's `secret_card`): who asks for what, how
    /// long a yes lasts, how it ended, each agent's or manager's text under
    /// one text rule. A kit call: a message asks it once as its card changes
    /// (`Message.secretWords`), and views read that.
    public var words: SecretCardWords {
        let json = (try? JSONEncoder().encode(self)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
        return secretCardWords(card: json, harnesses: KnownHarnesses.json)
            ?? SecretCardWords(
                lead: "Agent", agent: secretQuoted(text: requester.name), verb: "", what: "a secret", provider: "Secret",
                requester: "", items: [], save: nil, vaults: [], decidedVault: nil, origin: nil, askLabel: nil, wordsLabel: nil,
                reason: nil, command: nil, changes: [], alwaysTitle: "", alwaysMessage: "", outcome: nil)
    }
}

/// A message's card words, asked of the kit when its card changes. Not saved:
/// a message read back without them has none, and its card shows none.
public struct SecretWordsKept: Codable, Equatable, Sendable {
    public let card: WireSecretCard?
    public let words: SecretCardWords?

    init(_ card: WireSecretCard?) {
        self.card = card
        words = card?.words
    }

    public init(from decoder: Decoder) throws {
        card = nil
        words = nil
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encodeNil()
    }

    /// The words alone: a card asked again (as the harnesses changed) redraws;
    /// a message without a card compares nothing.
    public static func == (lhs: Self, rhs: Self) -> Bool { lhs.words == rhs.words }
}

/// How long an open card waits, asked of the kit only when the minute it shows changes.
final class SecretWordsCache: @unchecked Sendable {
    static let shared = SecretWordsCache()
    private let lock = NSLock()

    private var left: (expires: Int64, minute: Int64, text: String)?

    /// How long an open card waits, asked of the kit only when the minute it shows changes.
    func left(_ expiresMs: Int64, now: Date) -> String {
        let ms = expiresMs - Int64(now.timeIntervalSince1970 * 1000)
        let minute = ms > 0 ? (ms + 59_999) / 60_000 : 0
        if let left = lock.withLock({ left }), left.expires == expiresMs, left.minute == minute { return left.text }
        let text = secretTimeLeft(expiresMs: expiresMs, nowMs: expiresMs - ms)
        lock.withLock { left = (expiresMs, minute, text) }
        return text
    }
}

extension WireSecretCard {
    /// How long it stays open, as of `now`; nothing for one that waits until it is decided.
    public func left(now: Date) -> String { expires_ms.map { SecretWordsCache.shared.left($0, now: now) } ?? "" }
}
