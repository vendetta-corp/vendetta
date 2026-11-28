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
        /// The old endpoint's chats the new one names by no `fleetKey` yet, by their old id.
        let waiting: Set<String>

        /// The open chat's counterpart; nil when it has none there, so the list shows instead.
        public func open(_ id: String) -> String? {
            kitCarry(open: id, drafts: [:], before: before, after: after).open
        }

        /// Whether `id` waits for its counterpart: the new endpoint names its `fleetKey`
        /// later, as a coordinator does once its worker lists the chat again.
        public func waits(_ id: String) -> Bool { waiting.contains(id) }

        /// Each draft under its chat's new id; a waiting chat's keeps its id until it moves.
        public func drafts(_ drafts: [String: String]) -> [String: String] {
            let held = drafts.filter { waiting.contains($0.key) }
            let moved = kitCarry(open: nil, drafts: drafts.filter { !waiting.contains($0.key) }, before: before, after: after).drafts
            return moved.merging(held) { _, kept in kept }
        }
    }

    /// The chats as the old endpoint named them, while a switch waits for its snapshot.
    private var before: [KitCarryTopic]?
    /// The chats the new endpoint did not name yet when its snapshot landed.
    private var waiting: [KitCarryTopic] = []

    public init() {}

    public static func topics(_ topics: some Sequence<Topic>) -> [KitCarryTopic] {
        topics.map { KitCarryTopic(id: $0.id, fleetKey: $0.fleetKey) }
    }

    /// Whether some chat still waits for its counterpart.
    public var isWaiting: Bool { !waiting.isEmpty }

    /// The endpoint changed: the chats as they were, unless an earlier switch still waits;
    /// chats still waiting from the last switch wait on the next endpoint instead.
    public mutating func switched(from topics: [KitCarryTopic]) {
        let held = waiting.filter { old in !topics.contains { $0.id == old.id } }
        before = (before ?? topics) + held
        waiting = []
    }

    /// The new endpoint's snapshot is in: the moves, or nil when no switch waited. A chat
    /// whose `fleetKey` the new endpoint names on none, while some of its chats name none,
    /// waits for it (`named(on:)`).
    public mutating func landed(on topics: [KitCarryTopic]) -> Moves? {
        defer { before = nil }
        guard let before else { return nil }
        let keys = Set(topics.compactMap(\.fleetKey))
        let unnamed = topics.contains { $0.fleetKey == nil }
        waiting = unnamed ? before.filter { $0.fleetKey.map { !keys.contains($0) } ?? false } : []
        return Moves(before: before, after: topics, waiting: Set(waiting.map(\.id)))
    }

    /// The new endpoint named some waiting chats' `fleetKey`s since, or now names every chat's,
    /// so the rest have no counterpart: the moves of the chats that stopped waiting, or nil.
    public mutating func named(on topics: [KitCarryTopic]) -> Moves? {
        guard !waiting.isEmpty else { return nil }
        let keys = Set(topics.compactMap(\.fleetKey))
        let previously = waiting
        waiting =
            topics.contains { $0.fleetKey == nil }
            ? previously.filter { $0.fleetKey.map { !keys.contains($0) } ?? false } : []
        guard waiting.count != previously.count else { return nil }
        let still = Set(waiting.map(\.id))
        return Moves(before: previously.filter { !still.contains($0.id) }, after: topics, waiting: still)
    }

    /// Stops waiting: what still waits has no counterpart, by its old ids.
    public mutating func giveUp() -> Set<String> {
        defer { waiting = [] }
        return Set(waiting.map(\.id))
    }
}
