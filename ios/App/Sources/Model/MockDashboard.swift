import Foundation
import MuxscopeKit

#if DEBUG

// MARK: Many agents, for the dashboard

/// `MUX_AGENTS=120` (or `extraAgents` in tests) adds that many agents across
/// eight projects: some ask one question or wait on a permission dialog the
/// dashboard answers in place, most work or wait, and some ended today.
extension MockSocket {
    nonisolated(unsafe) static var extraAgents = Int(ProcessInfo.processInfo.environment["MUX_AGENTS"] ?? "") ?? 0
    /// Each extra agent's state once the owner answered it.
    nonisolated(unsafe) static var extraStates: [String: String] = [:]

    struct Extra {
        var index: Int
        var id: String { "t-x\(index)" }
        var project: String { MockSocket.extraProjects[index % MockSocket.extraProjects.count] }
        var provider: String { ["claude", "codex", "omp"][index % 3] }
        var title: String {
            let verbs = MockSocket.extraVerbs
            let things = MockSocket.extraThings
            return "\(verbs[index % verbs.count]) \(things[(index / verbs.count + index) % things.count])"
        }
        /// Asking, waiting on a dialog, working, ready, or ended, in that measure.
        var baseState: String {
            switch index % 12 {
            case 0: return "question"
            case 1: return "approval"
            case 2...6: return "running"
            case 7...9: return "idle"
            default: return "exited"
            }
        }
    }

    static let extraProjects = ["atlas-api", "atlas-web", "infra", "billing", "mobile", "docs-site", "data-pipeline", "search"]
    static let extraVerbs = ["Fix", "Refactor", "Review", "Migrate", "Profile", "Document", "Upgrade", "Trace", "Test", "Split"]
    static let extraThings = [
        "the login flow", "rate limiting", "flaky checkout tests", "the search index", "invoice exports", "push tokens",
        "the build cache", "the onboarding copy", "slow dashboard queries", "the retry queue", "image uploads",
    ]

    static func extra(_ id: String) -> Extra? {
        guard id.hasPrefix("t-x"), let index = Int(id.dropFirst(3)), index < extraAgents else { return nil }
        return Extra(index: index)
    }

    static func extraState(_ extra: Extra) -> String { extraStates[extra.id] ?? extra.baseState }

    static func extraGroups() -> [JSON] {
        guard extraAgents > 0 else { return [] }
        return extraProjects.map { ["id": .string("g-x-\($0)"), "name": .string($0)] }
    }

    static func extraTopics() -> [JSON] {
        guard extraAgents > 0 else { return [] }
        // A team: the third agent manages the next three.
        if extraAgents > 5, teams["t-x2"] == nil { teams["t-x2"] = ["t-x3", "t-x4", "t-x5"] }
        return (0..<extraAgents).map { index in
            let extra = Extra(index: index)
            return topic(extra.id, extra.title, extraState(extra), group: "g-x-\(extra.project)")
        }
    }

    /// The open question or permission dialog of each extra agent that has one.
    static func extraMessages() -> [JSON] {
        (0..<extraAgents).compactMap { index -> JSON? in
            let extra = Extra(index: index)
            let id = String(UInt64(base + 7 * 60_000) * 1000 + 500 + UInt64(index))
            var value: [String: JSON] = [
                "id": .string(id), "topic": .string(extra.id), "from": "agent", "ts": .number(base + 7 * 60_000 + Double(index)),
                "kind": "text", "format": "plain",
            ]
            switch extraState(extra) {
            case "question":
                let labels = ["Keep the current behaviour", "Change it now", "Leave a note for later"]
                let prompt = "\(extra.title)\nHow should I go on?"
                value["format"] = "question"
                value["text"] = .string("Question\n\(prompt)\n" + labels.enumerated().map { "\($0 + 1). \($1)" }.joined(separator: "\n"))
                value["question"] = [
                    "step": 1, "steps": 1, "review": false, "prompt": .string(prompt), "multi": false, "freeform": false,
                    "options": .array(labels.enumerated().map { option, label in
                        ["number": .number(Double(option + 1)), "label": .string(label), "recommended": .bool(option == 1),
                         "selected": false, "data": .string("x:\(extra.id):pick:\(option)")]
                    }),
                    "actions": [], "extras": [], "submits_on_pick": true,
                ]
                value["buttons"] = .array(labels.indices.map { [["text": .string("\($0 + 1)"), "data": .string("x:\(extra.id):pick:\($0)")]] })
            case "approval":
                value["text"] = .string("Approval needed\nBash(git push origin \(extra.project)-release)")
                value["buttons"] = [[["text": "Allow", "data": .string("a:\(extra.id):allow")], ["text": "Deny", "data": .string("a:\(extra.id):deny")]]]
            default:
                return nil
            }
            return .object(value)
        }
    }

    static func extraDetail(_ extra: Extra, state: String) -> String {
        switch state {
        case "question": return "How should I go on?"
        case "approval": return "git push origin \(extra.project)-release"
        case "running":
            let calls = ["Bash(cargo test -p \(extra.project))", "Edit(src/\(extra.project)/lib.rs)", "Thinking",
                         "Read(docs/\(extra.project).md)", "Grep(TODO in \(extra.project))"]
            return calls[extra.index % calls.count]
        default: return ""
        }
    }

    static func extraPeek(_ extra: Extra, state: String, now: Double) -> [JSON] {
        guard state == "idle" else { return [] }
        return [
            ["owner": true, "response": false, "text": .string("\(extra.title), please."), "ts_ms": .number(now - 900_000)],
            ["owner": false, "response": false, "text": .string("Done: \(extra.title.lowercased()) is finished and the tests pass."),
             "ts_ms": .number(now - 600_000)],
        ]
    }

    /// A press on an extra agent's question or dialog, as the router takes it:
    /// it answers once, its buttons go, and the agent goes on (or stops, denied).
    func pressExtra(_ data: String, on message: String) -> Bool {
        let parts = data.split(separator: ":").map(String.init)
        guard parts.count >= 3, ["x", "a"].contains(parts[0]), let extra = Self.extra(parts[1]) else { return false }
        let state = Self.extraState(extra)
        guard (parts[0] == "x" && state == "question") || (parts[0] == "a" && state == "approval") else {
            push(["type": "toast", "text": "This was already answered."])
            return true
        }
        Self.extraStates[extra.id] = parts.last == "deny" ? "idle" : "running"
        event(["type": "buttons_cleared", "topic": .string(extra.id), "id": .string(message)])
        event(["type": "topic", "topic": Self.topic(extra.id, extra.title, Self.extraState(extra), group: "g-x-\(extra.project)")])
        return true
    }
}

#endif
