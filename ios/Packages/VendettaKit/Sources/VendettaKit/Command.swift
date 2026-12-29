import Foundation

/// Command mode's view of the chat state, from the kit (`crates/kit/src/command.rs`).
extension ChatState {
    /// Every open question and approval the command feed covers that can be answered from here,
    /// newest first. `away`: the hosts out of reach, whose agents would not hear one.
    public func priorityCards(away: [String] = []) -> [PriorityCard] { engine.engine.priorityCards(away: away) }

    /// The open cards a computer raised itself: they wait outside every agent's chat, so Needs you holds them.
    public func waitingCards() -> [Message] {
        let ids = engine.engine.waitingCards()
        guard !ids.isEmpty, let root = messages[Self.rootKey] else { return [] }
        return ids.compactMap { id in root.first { $0.id == id } }
    }

    /// The Notices screen's waiting decisions, alerts, and bell mark (`crates/kit/src/notices.rs`).
    public func notices() -> KitNotices {
        engine.engine.notices()
    }

    /// A message's agent lines, as its Markdown writes them: shown as rows in command mode.
    public func agentLines(_ message: Message) -> [AgentLine] {
        engine.engine.commandAgentLines(topic: message.topic, id: message.id)
    }

    /// What of a message is shown large: its speakable text without the
    /// agent lines its Markdown shows as rows, those `only` names or all.
    public func commandSpoken(_ message: Message, only: [String]? = nil) -> String {
        engine.engine.commandSpoken(topic: message.topic, id: message.id, only: only)
    }
}

extension PriorityCard: Identifiable {
    public var id: String { message }
}

extension CardButton {
    /// As the message holds it, to press.
    public var choice: Choice { Choice(text: text, data: data, role: role.flatMap(WireButtonRole.init(rawValue:))) }
}

extension WireOrigin {
    public init(kind: WireOriginKind, name: String?, topic: String?, via: WireOriginVia?) {
        self.init(kind: kind, name: name, topic: topic, via: via, computer: nil, target: nil)
    }
}
