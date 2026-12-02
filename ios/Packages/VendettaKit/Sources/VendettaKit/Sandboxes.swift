import Foundation

/// How clients show the sandbox an agent runs in (docs/sandboxes.md).
extension WireAgentSandbox {
    /// A sandbox that is not running: its agents are shown dimmed, with the state.
    public var dimmed: Bool { state != .running }

    /// The sandbox's state in a word, only when it is not running.
    public var stateLabel: String? {
        switch state {
        case .running: nil
        case .stopped: "stopped"
        case .unreachable: "unreachable"
        case .unavailable: "unavailable"
        case .updating: "updating"
        }
    }

    /// What VoiceOver reads for the badge, such as "In the groceries sandbox, stopped".
    public var accessibilityLabel: String {
        "In the \(name) sandbox" + (stateLabel.map { ", \($0)" } ?? "")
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
