import Foundation

/// When a send checks the link before it goes, and how long it waits.
public enum LinkHealth {
    /// A link silent this long may be dead without knowing it: a send pings first.
    public static let checkAfter: TimeInterval = 15
    /// How long a send waits for the server to answer that ping.
    public static let pingWait: TimeInterval = 3
    /// How long a send waits for a fresh connection before it fails as not sent.
    public static let reconnectWait: TimeInterval = 8
    /// How long a connection may take to be welcomed before it counts as failed.
    public static let connectTimeout: TimeInterval = 15

    /// Whether a send must check the link: nothing came from the server for `checkAfter`.
    public static func needsCheck(lastFrame: Date, now: Date = Date(), after: TimeInterval = checkAfter) -> Bool {
        now.timeIntervalSince(lastFrame) > after
    }
}

/// The device's network as the system reports it: usable or not, and over which interfaces.
public struct NetworkPath: Equatable, Sendable {
    public var satisfied: Bool
    /// The interfaces in use, by name, in a stable order.
    public var interfaces: [String]

    public init(satisfied: Bool, interfaces: [String]) {
        self.satisfied = satisfied
        self.interfaces = interfaces.sorted()
    }

    /// Whether moving here from `previous` should replace the connection at
    /// once, its backoff reset: the network came back, or now runs over other
    /// interfaces, where the old link is likely dead. The first report only
    /// says how things are.
    public func reconnects(from previous: NetworkPath?) -> Bool {
        guard satisfied, let previous else { return false }
        return !previous.satisfied || previous.interfaces != interfaces
    }
}

/// What became of one send written through `Session.sendChecked`.
public enum SendDelivery: Equatable, Sendable {
    /// Written to a live connection; Vendetta's answer follows.
    case written
    /// Never left the device: no live connection could be had in time.
    case notSent
    /// The write failed on the link: Vendetta may or may not have it.
    case unconfirmed
}
