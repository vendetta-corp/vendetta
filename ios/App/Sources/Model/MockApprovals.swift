import Foundation
import MuxscopeKit

#if DEBUG

// MARK: Permission dialogs, as approval cards

/// Deploy's permission dialogs in a row: two allowed, an edit denied, and one
/// open, which Allow once or Deny answers in place.
extension MockSocket {
    /// How each answered dialog ended, by its key.
    nonisolated(unsafe) static var approvalDecisions: [String: String] = [
        "survey": "allowed", "methods": "allowed", "config": "denied",
    ]

    struct MockApproval {
        let key: String
        let number: Int
        let minutes: Double
        let approval: [String: JSON]
    }

    static let approvals: [MockApproval] = [
        MockApproval(key: "survey", number: 91, minutes: 5, approval: [
            "tool": "Bash", "title": "List all call/request sites and topics",
            "code": """
                cd ~/projects/muxscope-wt/tui-split &&
                F=(src/ui.rs src/ui/*.rs src/*_ui.rs src/navigation.rs src/overview.rs)
                F=(${F:#*tests.rs})
                rg -U -o --no-filename 'call\\("[a-z_]+"' "${F[@]}" |
                  sort |
                  uniq -c
                """,
            "reason": "This command could not be checked for dangerous rm operations: the shell may read it differently than it was parsed.",
        ]),
        MockApproval(key: "methods", number: 92, minutes: 5.1, approval: [
            "tool": "Bash", "title": "List worker methods and direct fs/process use",
            "code": "rg -n 'std::(fs|process)::' src/ui.rs src/screen.rs src/dialog.rs",
            "reason": "This command could not be checked for dangerous rm operations: the shell may read it differently than it was parsed.",
        ]),
        MockApproval(key: "config", number: 93, minutes: 5.2, approval: [
            "tool": "Edit", "path": "/home/me/shop/deploy/config.toml",
            "old": "[release]\nchannel = \"beta\"\nnotify = true", "new": "[release]\nchannel = \"stable\"\nnotify = true",
            "reason": "Edits outside the project need approval.",
        ]),
        MockApproval(key: "deploy", number: 94, minutes: 6, approval: [
            "tool": "Bash", "title": "Push the release and its tag",
            "code": "git push origin main &&\ngit tag -a v2.4.0 -m 'Release 2.4.0' &&\ngit push origin v2.4.0 &&\ngh release create v2.4.0 --notes-file CHANGELOG.md &&\n./scripts/notify.sh release",
            "reason": "Pushing to a remote needs approval.",
        ]),
    ]

    static func approvalMessage(_ item: MockApproval, base: Double) -> JSON {
        var approval = item.approval
        let decision = approvalDecisions[item.key]
        if let decision { approval["decision"] = .string(decision) }
        var value: [String: JSON] = [
            "id": .string(String(UInt64(base + item.minutes * 60_000) * 1000 + UInt64(item.number))),
            "topic": "t-approval", "from": "agent", "ts": .number(base + item.minutes * 60_000), "kind": "text", "format": "plain",
            "text": .string("Approval needed\n\n\(approval["tool"]?.string ?? ""): \(approval["code"]?.string?.split(separator: "\n").first ?? "")"),
            "approval": .object(approval),
        ]
        if decision == nil {
            value["buttons"] = [[
                ["text": "Allow once", "data": .string("a:\(item.key):allow")],
                ["text": "Deny", "data": .string("a:\(item.key):deny"), "role": "cancel"],
            ]]
        }
        return .object(value)
    }

    /// A press on Deploy's open dialog: it ends in place, once.
    func pressApproval(_ data: String) -> Bool {
        let parts = data.split(separator: ":").map(String.init)
        guard parts.count == 3, parts[0] == "a", let item = Self.approvals.first(where: { $0.key == parts[1] }) else { return false }
        guard Self.approvalDecisions[item.key] == nil else {
            push(["type": "toast", "text": "This approval is no longer open. Nothing was sent."])
            return true
        }
        Self.approvalDecisions[item.key] = parts[2] == "allow" ? "allowed" : "denied"
        event(["type": "edit", "message": Self.approvalMessage(item, base: Self.base)])
        return true
    }
}

#endif
