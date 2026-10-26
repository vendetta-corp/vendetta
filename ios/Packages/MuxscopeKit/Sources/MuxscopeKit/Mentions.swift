import Foundation

/// An agent or task the owner can name with @ in a message. The message keeps
/// the readable `@Name`; sending adds a references block with what an agent
/// needs to find the resource through Muxscope's tools.
public struct Mention: Equatable, Sendable, Identifiable {
    public enum Kind: String, Sendable { case agent, task }

    public var kind: Kind
    /// The chat topic or task ID.
    public var id: String
    public var name: String
    /// A short qualifier for the picker: project and provider, or due date.
    public var detail: String
    /// What the references block says about it.
    public var reference: String

    public init(kind: Kind, id: String, name: String, detail: String, reference: String) {
        self.kind = kind
        self.id = id
        self.name = name
        self.detail = detail
        self.reference = reference
    }

    /// An agent's chat; its conversation key lets agents find it with
    /// Muxscope's `list_agents`.
    public static func agent(topic: String, name: String, project: String?, provider: String?, conversationKey: String?) -> Mention {
        let detail = [project, provider?.capitalized].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        var reference = "Muxscope agent"
        if let project, !project.isEmpty { reference += " in project \(project)" }
        if let provider, !provider.isEmpty { reference += " (\(provider))" }
        if let conversationKey, !conversationKey.isEmpty { reference += ", conversation_key \(conversationKey)" }
        return Mention(kind: .agent, id: topic, name: name, detail: detail, reference: reference)
    }

    public static func task(_ task: PersonalTask) -> Mention {
        var reference = "personal hub task \(task.id)"
        if !task.projectIds.isEmpty { reference += " in project \(task.projectIds.joined(separator: ", "))" }
        return Mention(kind: .task, id: task.id, name: task.title, detail: task.project ?? "Personal", reference: reference)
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

    /// The message as sent: the text, then a references block for the
    /// mentions it still names.
    public static func expand(_ text: String, mentions: [Mention]) -> String {
        var seen = Set<String>()
        let named = mentions.filter { text.contains("@\($0.name)") && seen.insert("\($0.kind)\($0.id)").inserted }
        guard !named.isEmpty else { return text }
        let lines = named.map { "- @\($0.name): \($0.reference)" }
        return text + "\n\nMuxscope references:\n" + lines.joined(separator: "\n")
    }
}
