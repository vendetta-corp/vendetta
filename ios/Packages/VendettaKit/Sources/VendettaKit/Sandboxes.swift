import Foundation

/// How clients show the sandbox an agent runs in (docs/sandboxes.md).
extension WireAgentSandbox {
    /// It will run without anyone's help: starting, or being updated.
    public var onItsWay: Bool { state != .running && sandboxOnItsWay(state: state.rawValue) }

    /// A sandbox that is not running, nor on its way: its agents are shown dimmed, with the state.
    public var dimmed: Bool { state != .running && !onItsWay }

    /// The sandbox's state in a word, only when it is not running.
    public var stateLabel: String? { state == .running ? nil : sandboxWord(state: state.rawValue) }

    /// Whether it keeps a chat read-only: an ended one's message starts a stopped sandbox again, and what
    /// is written to a new agent waits for one on its way.
    public func holds(exited: Bool, new: Bool) -> Bool {
        state != .running && sandboxHolds(state: state.rawValue, exited: exited, fresh: new)
    }
}

extension WireRefusal {
    /// The refusal a reply carries as its `reason`, if any: nothing reached
    /// the sandbox, so such a reply is never uncertain.
    public init?(frame: JSON) {
        guard let reason = frame["reason"].string, let refusal = WireRefusal(rawValue: reason) else { return nil }
        self = refusal
    }
}
