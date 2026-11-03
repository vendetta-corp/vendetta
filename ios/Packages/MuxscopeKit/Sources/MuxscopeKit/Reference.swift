import Foundation

/// A reference link to an agent's chat, `muxscope://conversation/HASH`, or to
/// one final reply in it, `muxscope://conversation/HASH/reply/ANCHOR`.
public struct Reference: Equatable, Hashable, Sendable {
    /// The first 32 lowercase hex digits of SHA-256 over the conversation key.
    public var hash: String
    /// The reply's anchor, for a link to one reply.
    public var anchor: String?

    public init?(hash: String, anchor: String? = nil) {
        let hash = hash.lowercased()
        let anchor = anchor?.lowercased()
        guard hash.count == 32, Self.isHex(hash) else { return nil }
        if let anchor, anchor.isEmpty || anchor.count > 64 || !Self.isHex(anchor) { return nil }
        self.hash = hash
        self.anchor = anchor
    }

    public init?(_ url: URL) {
        guard url.scheme?.lowercased() == "muxscope", url.host()?.lowercased() == "conversation" else { return nil }
        let parts = url.pathComponents.filter { $0 != "/" }
        switch parts.count {
        case 1: self.init(hash: parts[0])
        case 3 where parts[1] == "reply": self.init(hash: parts[0], anchor: parts[2])
        default: return nil
        }
    }

    public init?(link: String) {
        guard let url = URL(string: link.trimmingCharacters(in: .whitespaces)) else { return nil }
        self.init(url)
    }

    public var link: String {
        "muxscope://conversation/\(hash)" + (anchor.map { "/reply/\($0)" } ?? "")
    }

    private static func isHex(_ text: String) -> Bool {
        text.unicodeScalars.allSatisfy { ("0"..."9").contains($0) || ("a"..."f").contains($0) }
    }
}

extension ChatState {
    /// The chat a reference names, as the messages that link to it say: the
    /// one tapped first, then any other the app holds, newest first. Nil when
    /// none names a chat the app has; history may still know it by its hash.
    public func topic(for reference: Reference, linkedFrom refs: [WireRef]? = nil) -> String? {
        func named(_ refs: [WireRef]) -> String? {
            refs.lazy.compactMap { ref -> String? in
                guard let topic = ref.topic, self.topics[topic] != nil,
                    Reference(link: ref.link)?.hash == reference.hash
                else { return nil }
                return topic
            }.first
        }
        if let topic = named(refs ?? []) { return topic }
        for message in messages.values.joined().filter({ $0.refs != nil }).sorted(by: { $0.ts > $1.ts }) {
            if let topic = named(message.refs ?? []) { return topic }
        }
        return nil
    }

    /// The final reply a reference's anchor names in a chat: the newest of
    /// the messages that carry it.
    public func reply(anchored anchor: String, in topic: String?) -> Message? {
        let anchor = anchor.lowercased()
        return messages[Self.key(topic)]?.last { $0.anchor?.lowercased() == anchor }
    }
}
