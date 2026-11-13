import Foundation

/// An agent or task the owner can name with @ in a message. The message keeps
/// the readable `@Name`; the server adds a references block telling the agent
/// how to find each one the text still names.
public struct Mention: Equatable, Sendable, Identifiable {
    public enum Kind: String, Sendable { case agent, task }

    public var kind: Kind
    /// The chat topic or task ID.
    public var id: String
    public var name: String
    /// A short qualifier for the picker: project and provider, or due date.
    public var detail: String

    public init(kind: Kind, id: String, name: String, detail: String) {
        self.kind = kind
        self.id = id
        self.name = name
        self.detail = detail
    }

    public static func agent(topic: String, name: String, project: String?, provider: String?) -> Mention {
        let detail = [project, provider?.capitalized].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        return Mention(kind: .agent, id: topic, name: name, detail: detail)
    }

    public static func task(_ task: PersonalTask) -> Mention {
        Mention(kind: .task, id: task.id, name: task.title, detail: task.project ?? "Personal")
    }

    public func matches(_ term: String) -> Bool {
        mentionMatches(fields: [name, detail], term: term)
    }

    /// The @ word being typed at the end of the text: after a space or at the
    /// start, up to the end, with no space in it yet.
    public static func typing(in text: String) -> String? {
        mentionTyping(text: text)
    }

    /// Replaces the @ word being typed with this mention.
    public func inserted(into text: String) -> String {
        mentionInserted(name: name, text: text)
    }

    /// What a sent message names, once each, for the server's references block.
    public static func references(_ text: String, mentions: [Mention]) -> JSON {
        let named = mentionReferences(
            text: text, mentions: mentions.map { KitMention(kind: $0.kind.rawValue, id: $0.id, name: $0.name) })
        return .array(named.map { mentions[Int($0)] }.map { ["kind": .string($0.kind.rawValue), "id": .string($0.id)] })
    }
}
