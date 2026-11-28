import Foundation

/// What an endpoint switch carries, between a coordinator and one of its workers
/// (docs/app-protocol.md, "Workers"): each endpoint gives the same chat its own id,
/// so the open chats and the drafts move to the chats with the same `fleetKey` once
/// the new endpoint's snapshot is in (the kit's `kit_carry`).
public struct EndpointCarry {
    /// Where the old endpoint's chats are on the new one.
    public struct Moves {
        let before: [KitCarryTopic]
        let after: [KitCarryTopic]

        /// The open chat's counterpart; nil when it has none there, so the list shows instead.
        public func open(_ id: String) -> String? {
            kitCarry(open: id, drafts: [:], before: before, after: after).open
        }

        /// Each draft under its chat's new id.
        public func drafts(_ drafts: [String: String]) -> [String: String] {
            kitCarry(open: nil, drafts: drafts, before: before, after: after).drafts
        }
    }

    /// The chats as the old endpoint named them, while a switch waits for its snapshot.
    private var before: [KitCarryTopic]?

    public init() {}

    public static func topics(_ topics: some Sequence<Topic>) -> [KitCarryTopic] {
        topics.map { KitCarryTopic(id: $0.id, fleetKey: $0.fleetKey) }
    }

    /// The endpoint changed: the chats as they were, unless an earlier switch still waits.
    public mutating func switched(from topics: [KitCarryTopic]) {
        before = before ?? topics
    }

    /// The new endpoint's snapshot is in: the moves, or nil when no switch waited.
    public mutating func landed(on topics: [KitCarryTopic]) -> Moves? {
        defer { before = nil }
        return before.map { Moves(before: $0, after: topics) }
    }
}
