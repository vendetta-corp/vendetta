/// The chat a push names. Each endpoint of a coordinator's fleet numbers its chats itself,
/// and the coordinator pushes for the whole fleet, so a push's `topic` may be another
/// endpoint's id: its `fleet_key`, the same on every endpoint, finds the chat first.
public struct PushTarget: Equatable, Sendable {
    /// The sender's id for the chat; nil for the root chat (Notices).
    public var topic: String?
    public var fleetKey: String?
    /// The specific notice message ID to focus when opening Notices.
    public var message: String?

    /// The computer that sent it, whose id `topic` is: the one the app is connected to, the
    /// paired server, or a worker pushing for itself (`worker` in the payload).
    public enum Sender: Equatable, Sendable { case here, paired, worker(String) }
    public var sender: Sender

    public init(topic: String?, fleetKey: String?, message: String? = nil, sender: Sender = .here) {
        self.topic = topic
        self.fleetKey = fleetKey
        self.message = message
        self.sender = sender
    }

    /// From a push's payload, as `plugins/app/src/apns.rs` sends it.
    public init(_ info: [AnyHashable: Any]) {
        self.init(
            topic: info["topic"] as? String, fleetKey: info["fleet_key"] as? String,
            message: info["message"] as? String,
            sender: (info["worker"] as? String).map(Sender.worker) ?? .paired)
    }

    public enum Resolution: Equatable, Sendable {
        /// Open this chat; nil is the root chat.
        case open(String?)
        /// The chat is not listed here yet.
        case wait
    }

    /// Where the push leads among the chats listed here (`crates/kit/src/push.rs`).
    public func resolve(in state: ChatState) -> Resolution {
        switch state.engine.engine.pushOpen(topic: topic, fleetKey: fleetKey) {
        case .open(let topic): .open(topic)
        case .wait: .wait
        }
    }
}
