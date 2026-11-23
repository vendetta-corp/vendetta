import Foundation

// The app's agent card, as the plugin pages' `agent` element draws it: what
// its line says, its team, what it answers in place, and project colours.

extension WireProjectColors {
    /// The colour of a project, or of another person's shared one.
    public func color(_ project: String, person: String? = nil) -> UInt32? {
        colors.first { $0.project == project && $0.person == person }?.color
    }

    /// Every kept colour by project, a shared one's as `project@person`.
    public var projectColors: [String: UInt32] {
        var map: [String: UInt32] = [:]
        for kept in colors { map[kept.person.map { "\(kept.project)@\($0)" } ?? kept.project] = kept.color }
        return map
    }

    /// The colours with a project's changed, as the next read will say.
    public func recolored(_ project: String, person: String? = nil, to color: UInt32) -> WireProjectColors {
        var kept = colors.filter { !($0.project == project && $0.person == person) }
        kept.append(WireProjectColor(project: project, person: person, color: color))
        return WireProjectColors(colors: kept)
    }
}

extension WireOverviewAgent {
    /// What a card's second line says: the question or approval asked, what
    /// it is doing, or, ready, its last reply.
    public var cardLine: String {
        // A manager whose team works has ended its own turn: its last reply, too.
        if state == .idle || state == .teamWorking, let reply = peek?.last(where: { !$0.owner && !$0.text.isEmpty }) { return reply.text }
        return detail
    }

    /// The card's line is a tool call, drawn in mono: a name and its arguments, as `Bash(cargo test)`.
    public var cardLineIsCall: Bool {
        guard state == .running || state == .approval else { return false }
        return Self.isCall(detail)
    }

    static func isCall(_ text: String) -> Bool {
        let line = text.drop { $0 == "⏺" || $0 == " " }
        guard let open = line.firstIndex(of: "("), open > line.startIndex, line.last == ")" else { return false }
        return line[line.startIndex..<open].allSatisfy { $0.isLetter || $0.isNumber || "_:.-".contains($0) }
    }
}

/// A chat's team on a dashboard card: a manager's team size, or a member's first manager.
public enum TeamBadge: Equatable, Sendable {
    case manages(Int)
    case member(of: String)

    public var text: String {
        switch self {
        case .manages(let count): return "Manages \(count)"
        case .member(let manager): return "↳ \(manager)"
        }
    }

    /// The badge for the agent of chat `topic`; none without a chat or a team.
    public static func of(_ topic: String?, in topics: [String: Topic]) -> TeamBadge? {
        guard let topic, let chat = topics[topic] else { return nil }
        if chat.manager {
            return .manages(topics.values.filter { $0.managers.contains(topic) }.count)
        }
        if let first = chat.managers.first, let manager = topics[first] { return .member(of: manager.title) }
        return nil
    }
}

/// What a needs-you card answers in place from its chat: the open question's
/// options when one press answers it, Allow and Deny for a permission dialog,
/// or nothing, which the card offers as Open.
public enum CardAnswer: Equatable, Sendable {
    /// The question's options, the recommended first, each pressing its own button.
    case options(message: Message, prompt: String, options: [QuestionCard.Option])
    case approval(message: Message, allow: Choice, deny: Choice)

    public var message: Message {
        switch self {
        case .options(let message, _, _), .approval(let message, _, _): return message
        }
    }

    /// The answer for a chat's messages, newest last: its newest open menu.
    public static func of(_ messages: [Message]) -> CardAnswer? {
        for message in messages.reversed() where message.from == .agent && !message.buttons.isEmpty {
            if let card = QuestionCard(message: message) {
                // One question, one choice, nothing typed: anything more opens the chat.
                guard !card.multi, !card.freeform, (card.steps ?? 1) <= 1, !card.review, !card.options.isEmpty else { return nil }
                let options = card.options.filter(\.recommended) + card.options.filter { !$0.recommended }
                return .options(message: message, prompt: card.prompt, options: options)
            }
            let choices = message.buttons.flatMap { $0 }
            if let allow = choices.first(where: { $0.data.hasSuffix(":allow") }),
                let deny = choices.first(where: { $0.data.hasSuffix(":deny") })
            {
                return .approval(message: message, allow: allow, deny: deny)
            }
        }
        return nil
    }
}
