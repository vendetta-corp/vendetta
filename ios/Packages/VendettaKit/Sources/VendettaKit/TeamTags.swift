import Foundation

/// Which tags an agent's name carries: `Manager` on every agent that manages
/// a team, wherever its name shows, and its managers' names on a member: all
/// of them where it is drawn beneath none, the others where it is drawn
/// beneath one. A manager in another's team has both.
public enum TeamTag: Equatable, Sendable {
    case manager
    /// The managers' names, as their chats show them, oldest first; `also`
    /// where the member is drawn beneath another of its managers.
    case member([String], also: Bool = false)

    /// How long a manager's name may be in a member's tag.
    public static let limit = 24

    /// The tags of `topic` among `topics`, `Manager` first. `under` is the
    /// manager a row is drawn directly beneath, which says whose it is
    /// already. Managers not among `topics` are left out: never guessed.
    public static func tags(of topic: Topic, in topics: [String: Topic], under: String? = nil) -> [TeamTag] {
        if topic.master { return [] }
        var tags: [TeamTag] = topic.manager ? [.manager] : []
        let names = others(of: topic, in: topics, under: under).map { $0.title.trimmingCharacters(in: .whitespacesAndNewlines) }
        if !names.isEmpty { tags.append(.member(names, also: under.map(topic.managers.contains) ?? false)) }
        return tags
    }

    /// The managers a member's tag names, oldest first: each of its managers
    /// among `topics` but `under`, the Master, and itself.
    public static func others(of topic: Topic, in topics: [String: Topic], under: String? = nil) -> [Topic] {
        var seen: Set<String> = []
        return topic.managers.compactMap { id in
            guard id != topic.id, id != under, seen.insert(id).inserted, let manager = topics[id], !manager.master,
                !manager.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            else { return nil }
            return manager
        }
    }

    /// The first of `topic`'s tags, or nil.
    public static func of(_ topic: Topic, in topics: [String: Topic], under: String? = nil) -> TeamTag? {
        tags(of: topic, in: topics, under: under).first
    }

    /// The tag of the chat `id`, for views that know only its id.
    public static func of(id: String?, in topics: [String: Topic], under: String? = nil) -> TeamTag? {
        id.flatMap { topics[$0] }.flatMap { of($0, in: topics, under: under) }
    }

    /// `name` cut to `limit` characters, the last of them an ellipsis, as the kit words it.
    public static func shortened(_ name: String, limit: Int = TeamTag.limit) -> String {
        teamShortened(name: name, limit: UInt32(max(0, limit)))
    }

    /// What the tag reads after its glyph: `Manager`, or `also` beneath
    /// another manager and the first managers' names, then how many more.
    public func names(limit: Int = TeamTag.limit) -> String {
        switch self {
        case .manager: "Manager"
        case .member(let names, let also): teamMemberNames(names: names, also: also, limit: UInt32(max(0, limit)))
        }
    }

    /// What the tag reads: `Manager`, or `↳` and the managers' names.
    public var text: String {
        switch self {
        case .manager: "Manager"
        case .member: "↳ " + names()
        }
    }

    /// What VoiceOver reads, the managers' names in full.
    public var spoken: String {
        switch self {
        case .manager: "Manager"
        case .member(let names, let also): teamMemberSpoken(names: names, also: also)
        }
    }
}
