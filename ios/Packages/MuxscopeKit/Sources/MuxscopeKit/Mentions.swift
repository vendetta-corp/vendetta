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
        term.isEmpty || name.localizedCaseInsensitiveContains(term) || detail.localizedCaseInsensitiveContains(term)
    }

    /// The @ word being typed at the end of the text: after a space or at the
    /// start, up to the end, with no space in it yet.
    public static func typing(in text: String) -> String? {
        guard let at = text.lastIndex(of: "@") else { return nil }
        if at != text.startIndex, !text[text.index(before: at)].isWhitespace { return nil }
        let term = text[text.index(after: at)...]
        guard term.count <= 40, !term.contains(where: \.isWhitespace) else { return nil }
        return String(term)
    }

    /// Replaces the @ word being typed with this mention.
    public func inserted(into text: String) -> String {
        guard Mention.typing(in: text) != nil, let at = text.lastIndex(of: "@") else { return text + "@\(name) " }
        return String(text[..<at]) + "@\(name) "
    }

    /// What a sent message names, once each, for the server's references block.
    public static func references(_ text: String, mentions: [Mention]) -> JSON {
        var seen = Set<String>()
        let named = mentions.filter { text.contains("@\($0.name)") && seen.insert("\($0.kind)\($0.id)").inserted }
        return .array(named.map { ["kind": .string($0.kind.rawValue), "id": .string($0.id)] })
    }
}
