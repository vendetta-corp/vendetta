import Foundation

/// Which tag an agent's name carries: `Manager` on every agent that manages
/// a team, wherever its name shows, and its manager's name on a member drawn
/// anywhere but beneath that manager.
public enum TeamTag: Equatable, Sendable {
    case manager
    /// The manager's name, as its own chat shows it.
    case member(String)

    /// How long a manager's name may be in a member's tag.
    public static let limit = 24

    /// The tag of `topic` among `topics`, or nil. `nested` is a member drawn
    /// directly beneath its manager, which says whose it is already. A member
    /// whose manager is not among `topics` carries none: it is never guessed.
    public static func of(_ topic: Topic, in topics: [String: Topic], nested: Bool = false) -> TeamTag? {
        if topic.master { return nil }
        if topic.manager { return .manager }
        guard !nested, let id = topic.managedBy, id != topic.id, let manager = topics[id], !manager.master else { return nil }
        let name = manager.title.trimmingCharacters(in: .whitespacesAndNewlines)
        return name.isEmpty ? nil : .member(name)
    }

    /// The tag of the chat `id`, for views that know only its id.
    public static func of(id: String?, in topics: [String: Topic], nested: Bool = false) -> TeamTag? {
        id.flatMap { topics[$0] }.flatMap { of($0, in: topics, nested: nested) }
    }

    /// `name` cut to `limit` characters, the last of them an ellipsis.
    public static func shortened(_ name: String, limit: Int = TeamTag.limit) -> String {
        guard name.count > limit, limit > 0 else { return name }
        return name.prefix(limit - 1).trimmingCharacters(in: .whitespaces) + "…"
    }

    /// What the tag reads: `Manager`, or `↳` and the manager's name shortened.
    public var text: String {
        switch self {
        case .manager: "Manager"
        case .member(let name): "↳ " + Self.shortened(name)
        }
    }

    /// What VoiceOver reads, the manager's name in full.
    public var spoken: String {
        switch self {
        case .manager: "Manager"
        case .member(let name): "Managed by \(name)"
        }
    }
}
