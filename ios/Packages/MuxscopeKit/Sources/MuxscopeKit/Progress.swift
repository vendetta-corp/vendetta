import Foundation

/// A running turn's change at its end, as a `progress` event carries it:
/// on the copy at revision `base`, responses and their content keys up to
/// `from` stay and the event's follow; thinking, links, and refs are given
/// whole; plan and footer are as given unless `planUnchanged`.
///
/// Decoded here rather than generated: the wire's 64-bit revisions are not
/// in the generated types yet.
struct ProgressDelta: Equatable, Sendable {
    var topic: String?
    var id: String
    var base: UInt64
    var rev: UInt64
    var from: Int
    var responses: [String]
    var same: [String]
    var thinking: [Int]
    var planUnchanged: Bool
    var plan: WirePlan?
    var footer: WireStyled?
    var links: [String]
    var refs: [WireRef]
    var edited: Int64

    init?(_ frame: JSON) {
        guard let id = frame["id"].id, let base = Self.count(frame["base"]), let rev = Self.count(frame["rev"]),
            let from = Self.count(frame["from"]), let responses = try? frame["responses"].decode([String].self),
            let edited = frame["edited"].number.flatMap({ Int64(exactly: $0) })
        else { return nil }
        self.id = id
        topic = frame["topic"].string
        self.base = base
        self.rev = rev
        self.from = Int(from)
        self.responses = responses
        // Absent fields are read as absent, without a decode that throws.
        func list<T: Decodable>(_ key: String, _ type: T.Type) -> [T] {
            frame[key].isNull ? [] : (try? frame[key].decode([T].self)) ?? []
        }
        same = list("same", String.self)
        thinking = list("thinking", UInt32.self).map(Int.init)
        planUnchanged = frame["plan_unchanged"].bool == true
        plan = frame["plan"].isNull ? nil : try? frame["plan"].decode(WirePlan.self)
        footer = frame["footer"].isNull ? nil : try? frame["footer"].decode(WireStyled.self)
        // A plan or footer this app cannot read makes the event one it cannot apply.
        guard frame["plan"].isNull || plan != nil, frame["footer"].isNull || footer != nil else { return nil }
        links = list("links", String.self)
        refs = list("refs", WireRef.self)
        self.edited = edited
    }

    /// A whole, non-negative number, as revisions and indices are.
    static func count(_ value: JSON) -> UInt64? {
        value.number.flatMap { UInt64(exactly: $0) }
    }

    /// The message this change makes of `held`, when `held` is at `base`
    /// and has the responses it keeps; nil otherwise.
    func applied(to held: Message) -> Message? {
        let responses = held.responses ?? []
        guard held.revision == base, held.format == .progress, from <= responses.count else { return nil }
        var message = held
        message.responses = Array(responses.prefix(from)) + self.responses
        message.same = Array((held.same ?? []).prefix(from)) + same
        message.thinking = thinking.isEmpty ? nil : thinking
        message.links = links.isEmpty ? nil : links
        message.refs = refs.isEmpty ? nil : refs
        if !planUnchanged {
            message.plan = plan
            message.footer = footer.map(Styled.init(wire:))
        }
        message.rev = rev
        message.edited = edited
        return message
    }
}

extension ChatState {
    /// What waits for a message's copy: the `progress` events held back
    /// meanwhile, in order.
    struct Awaiting: Equatable, Sendable {
        var held: [JSON] = []
    }

    static func awaitingKey(_ topic: String?, _ id: String) -> String { key(topic) + "\n" + id }

    /// A `progress` event: applied to the held copy at its `base`; otherwise
    /// nothing shown changes and the message's full copy is asked for once,
    /// with this and later events for it held until the copy arrives.
    mutating func applyProgress(_ frame: JSON) -> [Effect] {
        guard let delta = ProgressDelta(frame) else { return [] }
        let waiting = Self.awaitingKey(delta.topic, delta.id)
        if awaiting[waiting] != nil {
            awaiting[waiting]?.held.append(frame)
            return []
        }
        if let held = find(delta.topic, id: delta.id), let next = delta.applied(to: held) {
            upsert(next)
            return []
        }
        awaiting[waiting] = Awaiting(held: [frame])
        return [.getMessage(topic: delta.topic, id: delta.id)]
    }

    /// The answer to `get_message`: the message as it is now replaces the
    /// copy (none means the server no longer has it, and the copy stays);
    /// held events that follow on from it apply in order, the rest are dropped.
    mutating func applyMessageCopy(_ frame: JSON) {
        guard let id = frame["id"].id else { return }
        let topic = frame["topic"].string
        let held = awaiting.removeValue(forKey: Self.awaitingKey(topic, id))?.held ?? []
        if !frame["message"].isNull, let message = Message(json: frame["message"]) { upsert(message) }
        for event in held {
            guard let delta = ProgressDelta(event), let current = find(topic, id: id),
                let next = delta.applied(to: current)
            else { continue }
            upsert(next)
        }
    }
}
