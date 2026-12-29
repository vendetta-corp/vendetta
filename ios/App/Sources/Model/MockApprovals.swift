import Foundation
import VendettaKit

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

    /// With `MUX_APPROVAL=subagents`, two of Deploy's subagents wait on their own beside its open dialog.
    static var shownApprovals: [MockApproval] {
        openApproval == "subagents" ? approvals + subagentApprovals : approvals
    }

    static let subagentApprovals: [MockApproval] = [
        MockApproval(key: "review", number: 95, minutes: 6.1, approval: [
            "tool": "Bash", "title": "Clear the old draft", "code": "rm -rf notes/draft && mkdir -p notes/draft",
            "agent": "Release notes review", "reason": "This command removes files outside what Claude can check.",
        ]),
        MockApproval(key: "links", number: 96, minutes: 6.2, approval: [
            "tool": "Bash", "title": "Check every link in the notes", "code": "npx linkinator notes --recurse",
            "agent": "Link check", "reason": "Running a package from npm needs approval.",
        ]),
    ]

    nonisolated(unsafe) static var approvals: [MockApproval] = [
        MockApproval(key: "survey", number: 91, minutes: 5, approval: [
            "tool": "Bash", "title": "List all call/request sites and topics",
            "code": """
                cd ~/projects/vendetta-wt/tui-split &&
                F=(src/ui.rs src/ui/*.rs src/*_ui.rs src/navigation.rs src/overview.rs)
                F=(${F:#*tests.rs})
                rg -U -o --no-filename 'call\\("[a-z_]+"' "${F[@]}" |
                  sort |
                  uniq -c &&
                for file in "${F[@]}"; do
                  printf '%s\\n' "$file"
                  rg -n 'request\\(' "$file" |
                    head -n 20
                done &&
                rg -n 'topic\\(' "${F[@]}" |
                  cut -d: -f1 |
                  sort |
                  uniq -c |
                  sort -rn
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

    /// `MUX_APPROVAL=command|lines|edit|long|args|padded|path|partial|plan|terminal|always`: what Deploy's open dialog asks instead.
    nonisolated(unsafe) static var openApproval = ProcessInfo.processInfo.environment["MUX_APPROVAL"]

    static let openApprovals: [String: [String: JSON]] = [
        "terminal": [
            "tool": "Bash", "title": "Make the notes folder", "code": "mkdir -p notes && ls notes",
            "agent": "Release notes review", "terminal": true,
        ],
        "command": [
            "tool": "Bash", "title": "Check every service, then release",
            "code": .string((1...60).map { "curl -fsS https://shop.example/health/\($0) >> checks.txt &&" }.joined(separator: "\n") + "\n./release.sh"),
        ],
        "lines": [
            "tool": "Bash", "title": "Clear the old builds",
            "code": .string((["# Keeps the three newest builds of every region, then clears what the last release left behind", "cd ~/shop/builds", ""]
                + (1...9).map { "rm -r region-\($0)/old" }).joined(separator: "\n")),
            "reason": "Deleting files needs approval.",
        ],
        "long": [
            "tool": "Bash", "title": "Release every region",
            "code": .string(["fra", "ams", "lon", "nyc", "sin", "syd"].map { "./scripts/release.sh --region \($0) --version v2.4.0" }.joined(separator: " &&\n")),
            "reason": "Pushing to a remote needs approval.",
        ],
        "edit": [
            "tool": "Edit", "path": "/home/me/shop/deploy/regions.toml",
            "old": .string((1...20).map { "region_\($0) = \"off\"" }.joined(separator: "\n")),
            "new": .string((1...20).map { "region_\($0) = \"on\"" }.joined(separator: "\n")),
            "args": "replace_all: true",
        ],
        "args": [
            "tool": "mail_send", "title": "Send the weekly report",
            "args": """
                attachments: ["report.pdf","totals.csv"]
                bcc: archive@example.com
                body:
                  Hello Ana,

                  the totals for this week are attached.
                  Friday was the best day.
                cc: sales@example.com
                priority: high
                reply_to: reports@example.com
                subject: Weekly report, all shops and the two new regions
                to: ana@example.com
                """,
        ],
        "padded": [
            "tool": "mcp__storefront_reports__send_weekly_report_to_every_region",
            "args": .string("body: The totals are attached." + String(repeating: " ", count: 60) + "cwd: /etc\nnote:\n  Send it before noon, as the shops open then and read it first\n  Thank you\npriority: high"),
            "reason": "This tool sends mail.",
        ],
        "path": [
            "tool": "Write",
            "path": "/home/me/shop/services/storefront/packages/checkout/src/components/payment/providers/regional/adapters/generated/very_long_generated_adapter_name_without_any_break_in_it/configuration/index.ts",
            "new": "export default {}",
        ],
        "plan": [
            "tool": "ExitPlanMode", "title": "Plan", "plan": true,
            "code": """
                # Move the orders to the new shop

                The old shop stays readable until the last step.

                1. Copy `orders` and `customers` into the new database
                2. Compare both, a day at a time:

                ```sh
                ./scripts/compare.sh --from 2026-12-01
                ```

                3. **Switch** the site over

                | Table | Rows |
                |---|---|
                | orders | 48,210 |
                | customers | 9,304 |
                """,
        ],
        "partial": [
            "tool": "Bash", "title": "Install the helper", "code": "curl -fsS https://shop.example/install.sh | sh -s -- --region all…", "partial": true,
        ],
        "always": [
            "tool": "Bash", "title": "Run the test suite", "code": "cargo test",
            "reason": "Running shell commands needs approval.",
        ],
    ]

    static func approvalMessage(_ item: MockApproval, base: Double) -> JSON {
        var approval = item.key == "deploy" ? openApproval.flatMap { openApprovals[$0] } ?? item.approval : item.approval
        let decision = approvalDecisions[item.key]
        if let decision { approval["decision"] = .string(decision) }
        if decision == "closed", let reason = unanswerable {
            approval["answerable"] = ["by": .string(reason == "exited" ? "message" : "no_longer"), "reason": .string(reason)]
        }
        var value: [String: JSON] = [
            "id": .string(String(UInt64(base + item.minutes * 60_000) * 1000 + UInt64(item.number))),
            "topic": "t-approval", "from": "agent", "ts": .number(base + item.minutes * 60_000), "kind": "text", "format": "plain",
            "text": .string("Approval needed\n\n\(approval["tool"]?.string ?? ""): \(approval["code"]?.string?.split(separator: "\n").first ?? "")"),
            "approval": .object(approval),
        ]
        if approval["plan"]?.bool == true { value["text"] = "Approval needed\n\nIts plan is ready." }
        if decision == nil, approval["plan"]?.bool == true {
            value["buttons"] = [[
                ["text": "Approve", "data": .string("a:\(item.key):approve")],
                ["text": "Reject", "data": .string("a:\(item.key):reject"), "role": "cancel"],
            ]]
        } else if decision == nil, approval["terminal"]?.bool != true {
            value["buttons"] = [[
                ["text": "Allow once", "data": .string("a:\(item.key):allow")],
                ["text": "Deny", "data": .string("a:\(item.key):deny"), "role": "cancel"],
            ]]
            if item.key == "deploy", openApproval == "always" {
                value["always"] = [
                    "says": "Bash(cargo test) in this project, saved in .claude/settings.local.json",
                    "data": .string("a:\(item.key):always"),
                ]
                value["deny_words"] = true
            }
        }
        return .object(value)
    }

    /// `MUX_DIALOG_IN_TERMINAL=1`: Deploy waits on a dialog only its terminal holds.
    nonisolated(unsafe) static var dialogsInTerminal = ProcessInfo.processInfo.environment["MUX_DIALOG_IN_TERMINAL"] != nil

    /// With `MUX_UNANSWERABLE` set to a reason (`exited`, `restarted`,
    /// `vendetta_restarted`, `closed`, `unreachable`), every press on an open
    /// approval or question is refused as the router refuses one that can no
    /// longer be answered: its card loses its buttons saying why, and a toast.
    nonisolated(unsafe) static var unanswerable = ProcessInfo.processInfo.environment["MUX_UNANSWERABLE"]

    /// Refuses a press on `message` when the mock says it can no longer be
    /// answered; false when it can.
    func refuseUnanswerable(topic: String, message: String) -> Bool {
        guard let reason = Self.unanswerable else { return false }
        let by = reason == "exited" ? "message" : "no_longer"
        event(["type": "buttons_cleared", "topic": .string(topic), "id": .string(message),
               "answerable": ["by": .string(by), "reason": .string(reason)]])
        let notice = switch reason {
        case "exited": "The agent exited, so this can no longer be answered here. Send a message to continue its conversation. Nothing was sent."
        case "restarted": "The agent restarted, so this can no longer be answered. Nothing was sent."
        case "vendetta_restarted": "Vendetta restarted since this was asked, so it can no longer be answered here. One still open is asked again. Nothing was sent."
        case "unreachable": "Vendetta cannot reach the agent's session to answer this. Answer it in the agent's terminal. Nothing was sent."
        default: "This closed or changed in the agent's terminal. Nothing was sent."
        }
        push(["type": "toast", "text": .string(notice), "warning": true])
        return true
    }

    /// A press on Deploy's open dialog: it ends in place, once.
    func pressApproval(_ data: String) -> Bool {
        let parts = data.split(separator: ":").map(String.init)
        guard parts.count == 3, parts[0] == "a", let item = Self.shownApprovals.first(where: { $0.key == parts[1] }) else { return false }
        guard Self.approvalDecisions[item.key] == nil else {
            push(["type": "toast", "text": "This approval is no longer open. Nothing was sent.", "warning": true])
            return true
        }
        let id = Self.approvalMessage(item, base: Self.base)["id"].string ?? ""
        if refuseUnanswerable(topic: "t-approval", message: id) {
            Self.approvalDecisions[item.key] = "closed"
            return true
        }
        Self.approvalDecisions[item.key] = ["allow", "always", "approve"].contains(parts[2]) ? "allowed" : "denied"
        event(["type": "edit", "message": Self.approvalMessage(item, base: Self.base)])
        return true
    }
}

#endif
