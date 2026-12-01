/// The chat a push names. Each endpoint of a coordinator's fleet numbers its chats itself,
/// and the coordinator pushes for the whole fleet, so a push's `topic` may be another
/// endpoint's id: its `fleet_key`, the same on every endpoint, finds the chat first.
public struct PushTarget: Equatable, Sendable {
    /// The sender's id for the chat; nil for the root chat.
    public var topic: String?
    public var fleetKey: String?

    public init(topic: String?, fleetKey: String?) {
        self.topic = topic
        self.fleetKey = fleetKey
    }

    /// From a push's payload, as `plugins/app/src/apns.rs` sends it.
    public init(_ info: [AnyHashable: Any]) {
        self.init(topic: info["topic"] as? String, fleetKey: info["fleet_key"] as? String)
    }

    public enum Resolution: Equatable, Sendable {
        /// Open this chat; nil is the root chat.
        case open(String?)
        /// The chat is not listed here yet.
        case wait
    }

    /// Where the push leads among the chats listed here.
    public func resolve<S: Sequence>(_ topics: S) -> Resolution where S.Element == Topic {
        guard topic != nil || fleetKey != nil else { return .open(nil) }
        var byId: Topic?
        for candidate in topics {
            if let fleetKey, candidate.fleetKey == fleetKey { return .open(candidate.id) }
            if candidate.id == topic { byId = candidate }
        }
        // The same id names another conversation when its key differs.
        guard let byId, fleetKey == nil || byId.fleetKey == nil else { return .wait }
        return .open(byId.id)
    }
}
