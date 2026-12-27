import Foundation

/// A reference link to an agent's chat, `vendetta://conversation/HASH`, or to
/// one final reply in it, `…/reply/ANCHOR`: the kit's `Reference`
/// (`crates/kit/src/references.rs`), hash and anchor lowercase.
extension Reference {
    /// A reference by its hash alone; nil unless it is one.
    public static func named(hash: String) -> Reference? { referenceOfParts(hash: hash, anchor: nil) }

    public init?(link: String) {
        guard let reference = referenceParse(link: link) else { return nil }
        self = reference
    }

    public init?(_ url: URL) { self.init(link: url.absoluteString) }

    public var link: String { referenceLink(reference: self) }

    /// A link's reference, asked of the kit once per link: views that draw
    /// the same links again, such as a Progress item's, read it from here.
    public static func of(link: String) -> Reference? {
        ReferenceLinks.shared.reference(link)
    }
}

/// References by their link, as the kit parsed them.
final class ReferenceLinks: @unchecked Sendable {
    static let shared = ReferenceLinks()
    private let lock = NSLock()
    private var parsed: [String: Reference?] = [:]

    func reference(_ link: String) -> Reference? {
        if let known = lock.withLock({ parsed[link] }) { return known }
        let reference = Reference(link: link)
        lock.withLock {
            if parsed.count >= 1_000 { parsed.removeAll() }
            parsed[link] = .some(reference)
        }
        return reference
    }
}

extension ChatState {
    /// The chat a reference names, as the kit finds it among those held: the
    /// very chat whose `fleet_key` it is, as an alert names one, then the tapped
    /// message's `refs`, then the chat of that conversation, then any other
    /// message's, newest first. Nil when none does; history may still know it
    /// by its hash.
    public func topic(for reference: Reference, linkedFrom refs: [WireRef]? = nil) -> String? {
        engine.engine.referenceTopic(hash: reference.hash, linked: refs.flatMap(encoded))
    }

    /// The message a reference's anchor names in a chat: the newest carrying
    /// it, else a final reply from before anchors whose text gives it.
    public func reply(anchored anchor: String, in topic: String?) -> String? {
        engine.engine.referenceReply(topic: topic, anchor: anchor)
    }
}
