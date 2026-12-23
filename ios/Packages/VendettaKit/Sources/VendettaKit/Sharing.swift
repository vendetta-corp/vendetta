import Foundation

// Chats of a project another person shares (docs/app-protocol.md, "Shares").

// MARK: Access

/// What this person may do in a chat: their own, or one of a project another
/// person shares, in full but for what stays the sharer's.
public struct ChatAccess: Equatable, Sendable {
    /// Who shares it; nil for this person's own chat.
    public var shared: WireSharedFrom?

    public init(_ shared: WireSharedFrom?) {
        self.shared = shared
    }

    public var own: Bool { shared == nil }
    /// The sharer's Vendetta answers; a shared chat it does not takes no input.
    public var reachable: Bool { shared.map { $0.state == .linked } ?? true }

    /// Prompts, images, page sends, answers, interrupts, slash commands, `/photo`,
    /// and resuming the conversation: anyone's while the sharer answers.
    public var drives: Bool { allows("send") }
    /// Stop, delete, rename, keep, a picture, teams, and approvals: the sharer's.
    public var manages: Bool { allows("stop") }

    /// Whether this person may do `action` here, as the kit decides it
    /// (`sharing::allows`): asked once for each share state and action, as
    /// rows read it as they draw.
    public func allows(_ action: String) -> Bool {
        let linked = shared.map { $0.state == .linked }
        let key = "\(linked.map { $0 ? "linked" : "down" } ?? "own") \(action)"
        Self.lock.lock()
        defer { Self.lock.unlock() }
        if let known = Self.known[key] { return known }
        let allowed = sharingAllows(shared: linked, action: action)
        Self.known[key] = allowed
        return allowed
    }

    nonisolated(unsafe) private static var known: [String: Bool] = [:]
    private static let lock = NSLock()

    /// Why there is no composer, in place of it; nil when there is one.
    public var composerNote: String? {
        shared.flatMap { sharingComposerNote(by: $0.by, linked: $0.state == .linked) }
    }
}

extension WireSharedFrom {
    /// "Shared by Georgi".
    public var label: String { "Shared by \(by)" }
    /// Who shares it, while they are out of reach: a row names them where it names a host that is away.
    public var awaySharer: String? { state == .linked ? nil : by }
    /// "Georgi's Vendetta is not reachable", while it is not.
    public var stateNote: String? { sharingStateNote(by: by, linked: state == .linked) }
    public var accessibilityLabel: String { sharingAccessibility(by: by, linked: state == .linked) }
}

/// "Shared with Ana", "Shared with Ana and Ben", "Shared with Ana, Ben, and 2 others".
public func sharedWith(_ shares: [WireShareTo]) -> String? {
    shares.isEmpty ? nil : nameSharedWith(names: shares.map(\.name))
}

extension Topic {
    public var access: ChatAccess { ChatAccess(shared) }
}

extension Sequence where Element == Topic {
    /// Whether every one of them takes `action`: one that another person shares may leave it to them.
    public func allow(_ action: String) -> Bool { allSatisfy { $0.access.allows(action) } }
}
