import Foundation

extension WireProgressDelta {
    /// The message this change makes of `held`, when `held` is at `base` and
    /// has the responses it keeps; nil otherwise. Responses and their content
    /// keys up to `from` stay and the event's follow; thinking, links, and
    /// refs come whole; plan and footer change unless `plan_unchanged`.
    /// Revisions are only compared, never counted.
    func applied(to held: Message) -> Message? {
        let responses = held.responses ?? []
        let from = Int(self.from)
        guard held.revision == base, held.format == .progress, from <= responses.count else { return nil }
        var message = held
        message.responses = Array(responses.prefix(from)) + self.responses
        message.same = Array((held.same ?? []).prefix(from)) + same
        message.thinking = thinking.flatMap { $0.isEmpty ? nil : $0.map(Int.init) }
        message.links = links.flatMap { $0.isEmpty ? nil : $0 }
        message.refs = refs.flatMap { $0.isEmpty ? nil : $0 }
        if plan_unchanged != true {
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
        guard let delta = try? frame.decode(WireProgressDelta.self) else { return [] }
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
        let copy = try? frame.decode(WireMessageCopy.self)
        guard let id = copy?.id ?? frame["id"].string else { return }
        let topic = copy?.topic ?? frame["topic"].string
        let held = awaiting.removeValue(forKey: Self.awaitingKey(topic, id))?.held ?? []
        // A copy whose origin is of a kind this app does not know yet is read
        // as any message is, without it.
        let message = copy?.message.map(Message.init(wire:)) ?? (frame["message"].isNull ? nil : Message(json: frame["message"]))
        if let message { upsert(message) }
        for event in held {
            guard let delta = try? event.decode(WireProgressDelta.self), let current = find(topic, id: id),
                let next = delta.applied(to: current)
            else { continue }
            upsert(next)
        }
    }
}
